//! 网关 HTTP 服务：对客户端暴露 OpenAI 兼容接口，对上游转发到 OpenCode Go。
//!
//! 端点：
//! - `GET  /health`
//! - `GET  /v1/models`           目录 + 路由组（`group/<id>`）
//! - `POST /v1/chat/completions` 选模型（组 → 成员）→ 上游 → 流式透传

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use serde_json::{Value, json};

use crate::gateway::catalog::Catalog;
use crate::gateway::config::{GatewayConfig, Stays};
use crate::gateway::group;
use crate::gateway::upstream::{Upstream, retryable, truncate};

/// 共享状态。
pub struct GatewayState {
    pub config: RwLock<GatewayConfig>,
    pub catalog: RwLock<Catalog>,
    pub upstream: Upstream,
    /// 每个组的轮换计数（rotate / weight）。
    rounds: Mutex<BTreeMap<String, u64>>,
    /// 会话粘性：session id → 上次服务的成员。
    sessions: Mutex<BTreeMap<String, String>>,
}

impl GatewayState {
    fn next_round(&self, group: &str) -> u64 {
        let mut m = self.rounds.lock().unwrap();
        let n = m.entry(group.to_string()).or_insert(0);
        let v = *n;
        *n = n.wrapping_add(1);
        v
    }

    fn remembered(&self, session: &str, members: &[String]) -> Option<String> {
        let m = self.sessions.lock().unwrap();
        m.get(session)
            .filter(|prev| members.iter().any(|x| x == *prev))
            .cloned()
    }

    fn remember(&self, session: &str, member: &str) {
        let mut m = self.sessions.lock().unwrap();
        // 简单上限，防长跑进程无限增长
        if m.len() > 4096 {
            m.clear();
        }
        m.insert(session.to_string(), member.to_string());
    }
}

/// 建路由。
pub fn router(st: Arc<GatewayState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat_completions))
        .fallback(not_found)
        .with_state(st)
}

/// 启动并阻塞。
pub async fn serve(mut cfg: GatewayConfig) -> std::io::Result<()> {
    let fixed = cfg.sanitize();
    if !fixed.is_empty() {
        log::warn!("gateway.json 修正了字段: {}", fixed.join(", "));
    }
    let catalog = Catalog::load_cached().unwrap_or_default();
    let proxy = cfg.proxy.available().then(|| cfg.proxy.url.clone());
    let upstream = Upstream::new(
        &cfg.upstream_base,
        &cfg.upstream_key,
        proxy.as_deref(),
        Duration::from_secs(cfg.request_timeout_seconds),
    )
    .map_err(|e| std::io::Error::other(e.to_string()))?;

    let st = Arc::new(GatewayState {
        config: RwLock::new(cfg.clone()),
        catalog: RwLock::new(catalog),
        upstream,
        rounds: Mutex::new(BTreeMap::new()),
        sessions: Mutex::new(BTreeMap::new()),
    });

    // 启动时拉一次目录；之后按间隔刷新。
    refresh_catalog(&st).await;
    {
        let st = st.clone();
        tokio::spawn(async move {
            let mins = st
                .config
                .read()
                .unwrap()
                .catalog_refresh_minutes
                .clamp(1, 24 * 60) as u64;
            loop {
                tokio::time::sleep(Duration::from_secs(mins * 60)).await;
                refresh_catalog(&st).await;
            }
        });
    }

    let listener = tokio::net::TcpListener::bind(&cfg.listen).await?;
    log::info!("网关已启动: http://{}/v1", cfg.listen);
    axum::serve(listener, router(st)).await
}

async fn refresh_catalog(st: &GatewayState) {
    match st.upstream.fetch_catalog().await {
        Ok(cat) => {
            if let Err(e) = cat.save_cached() {
                log::warn!("目录缓存写入失败: {e}");
            }
            log::info!("模型目录已更新: {} 个模型", cat.models.len());
            *st.catalog.write().unwrap() = cat;
        }
        Err(e) => {
            let n = st.catalog.read().unwrap().models.len();
            log::warn!("模型目录拉取失败（沿用 {n} 个缓存模型）: {e}");
        }
    }
}

// ------------------------------------------------------------ 处理器

async fn health() -> impl IntoResponse {
    Json(json!({"ok": true}))
}

async fn not_found() -> Response {
    error_response(
        StatusCode::NOT_FOUND,
        "not_found",
        "只提供 /v1/models 与 /v1/chat/completions",
    )
}

async fn models(State(st): State<Arc<GatewayState>>, headers: HeaderMap) -> Response {
    if let Err(r) = authorize(&st, &headers) {
        return r;
    }
    let cat = st.catalog.read().unwrap().clone();
    let cfg = st.config.read().unwrap().clone();

    let mut data: Vec<Value> = Vec::new();
    for g in &cfg.groups {
        let members = group::resolve(g, &cat);
        let context = members
            .iter()
            .filter_map(|m| cat.get(m))
            .map(|e| e.context)
            .max()
            .unwrap_or(0);
        let input: Vec<String> = members
            .iter()
            .filter_map(|m| cat.get(m))
            .flat_map(|e| e.input_modalities.clone())
            .collect();
        data.push(json!({
            "id": format!("group/{}", g.id),
            "object": "model",
            "owned_by": "gateway",
            "name": g.name,
            "created": 0,
            "context_length": context,
            "modalities": {"input": input, "output": ["text"]},
            "routing": g.routing.label(),
            "members": members,
        }));
    }
    for e in &cat.models {
        data.push(json!({
            "id": e.id,
            "object": "model",
            "owned_by": "opencode-go",
            "name": e.name,
            "created": 0,
            "context_length": e.context,
            "max_output_tokens": e.max_output,
            "limited_regions": e.limited_regions,
            "modalities": {"input": e.input_modalities, "output": e.output_modalities},
            "pricing": {
                "prompt": e.input_price,
                "completion": e.output_price,
                "input_cache_read": e.cache_read_price,
            },
        }));
    }
    Json(json!({"object": "list", "data": data})).into_response()
}

async fn chat_completions(
    State(st): State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authorize(&st, &headers) {
        return r;
    }
    let v: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &format!("请求体不是 JSON: {e}"),
            );
        }
    };
    let asked = v
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    if asked.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "缺少 model 字段",
        );
    }

    let cfg = st.config.read().unwrap().clone();
    let cat = st.catalog.read().unwrap().clone();
    let session = session_id(&headers, &v);

    // 组：解析成员并按策略排序；普通模型：就它一个。
    let (group_id, members) = match asked.strip_prefix("group/") {
        Some(gid) => {
            let Some(g) = cfg.groups.iter().find(|g| g.id == gid) else {
                return error_response(
                    StatusCode::NOT_FOUND,
                    "model_not_found",
                    &format!("没有路由组 {gid}"),
                );
            };
            let resolved = group::resolve(g, &cat);
            if resolved.is_empty() {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &format!("路由组 {gid} 里没有可用模型（成员都没匹配上）"),
                );
            }
            let tick = st.next_round(&g.id);
            let mut ordered = group::order(g, resolved, &cat, tick);
            // 会话粘性：同一会话还在组里，就把它放回最前。
            if matches!(g.stays, Stays::Auto | Stays::Session)
                && let Some(prev) = st.remembered(&session, &ordered)
            {
                ordered.retain(|m| m != &prev);
                ordered.insert(0, prev);
            }
            (Some(g.id.clone()), ordered)
        }
        None => (None, vec![asked.clone()]),
    };

    let mut last: Option<(u16, String, String)> = None; // 状态 / 正文 / 模型
    for (i, member) in members.iter().enumerate() {
        let entry = cat.get(member);
        let limited = entry.map(|e| e.limited_regions).unwrap_or(false);
        let proxy = cfg.proxy.use_proxy(member, group_id.as_deref(), limited);
        let mut b = v.clone();
        b["model"] = json!(member);

        match st
            .upstream
            .chat(&b, entry, proxy, &session)
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                let last_one = i + 1 == members.len();
                if status.is_success() {
                    if group_id.is_some() {
                        st.remember(&session, member);
                    }
                    return forward(resp).await;
                }
                let code = status.as_u16();
                let text = truncate(&resp.text().await.unwrap_or_default(), 400);
                if !retryable(code) || last_one {
                    return error_response(
                        StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY),
                        "upstream_error",
                        &format!("{member}: {text}"),
                    );
                }
                log::warn!("{member} 返回 {code}，试下一个: {}", truncate(&text, 120));
                last = Some((code, text, member.clone()));
            }
            Err(e) => {
                let msg = e.to_string();
                if i + 1 == members.len() {
                    return error_response(StatusCode::BAD_GATEWAY, "upstream_unreachable", &msg);
                }
                log::warn!("{member} 请求失败，试下一个: {msg}");
                last = Some((0, msg, member.clone()));
            }
        }
    }
    let (code, text, member) = last.unwrap_or((502, "没有可用的成员".into(), String::new()));
    error_response(
        StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY),
        "upstream_error",
        &format!("{member}: {text}"),
    )
}

/// 把上游响应（含流式正文）原样交给客户端。
async fn forward(resp: reqwest::Response) -> Response {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = resp.headers().get(header::CONTENT_TYPE).cloned();
    let request_id = resp
        .headers()
        .get("x-request-id")
        .or_else(|| resp.headers().get("openai-request-id"))
        .cloned();

    let stream = resp.bytes_stream();
    let body = Body::from_stream(stream);
    let mut out = Response::new(body);
    *out.status_mut() = status;
    if let Some(ct) = content_type {
        out.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Some(id) = request_id {
        out.headers_mut().insert("x-request-id", id);
    }
    out
}

// ------------------------------------------------------------ 工具

fn authorize(st: &GatewayState, headers: &HeaderMap) -> Result<(), Response> {
    let key = st.config.read().unwrap().api_key.clone();
    if key.trim().is_empty() {
        return Ok(());
    }
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or("");
    if given == key.trim() {
        Ok(())
    } else {
        Err(error_response(
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "网关 key 不对（Authorization: Bearer …）",
        ))
    }
}

/// 会话 id：客户端给了就用；没有就从请求内容算一个稳定的。
pub fn session_id(headers: &HeaderMap, body: &Value) -> String {
    for name in ["x-opencode-session", "x-session-id", "x-request-id"] {
        if let Some(v) = headers.get(name).and_then(|v| v.to_str().ok())
            && !v.trim().is_empty()
        {
            return v.trim().to_string();
        }
    }
    // 同一个会话的请求体通常只追加消息：对第一条 user 消息取哈希最稳。
    let seed = body
        .get("messages")
        .and_then(|m| m.as_array())
        .and_then(|a| a.iter().find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user")))
        .map(|m| m.to_string())
        .unwrap_or_else(|| body.to_string());
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut h);
    format!("gw-{:016x}", h.finish())
}

fn error_response(status: StatusCode, kind: &str, message: &str) -> Response {
    let body = json!({"error": {"message": message, "type": kind}});
    (status, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderValue, Request};
    use tower::ServiceExt;

    fn state(cfg: GatewayConfig, cat: Catalog) -> Arc<GatewayState> {
        let upstream =
            Upstream::new("http://127.0.0.1:9/v1", "k", None, Duration::from_secs(1)).unwrap();
        Arc::new(GatewayState {
            config: RwLock::new(cfg),
            catalog: RwLock::new(cat),
            upstream,
            rounds: Mutex::new(BTreeMap::new()),
            sessions: Mutex::new(BTreeMap::new()),
        })
    }

    fn cat() -> Catalog {
        serde_json::from_value(serde_json::json!({
            "fetched_at_ms": 0,
            "models": [
                {"id":"deepseek-v4.1-flash","name":"DeepSeek","canonical_id":"","limited_regions":false,"recommended_api":"chat-completions","context":1000000,"max_output":0,"input_modalities":["text"],"output_modalities":["text"],"input_price":0.15,"output_price":0.6,"cache_read_price":0.003,"apis":{}},
                {"id":"muse-ember-1.1-free","name":"Muse Free","canonical_id":"","limited_regions":true,"recommended_api":"responses","context":200000,"max_output":0,"input_modalities":["text"],"output_modalities":["text"],"input_price":0.0,"output_price":0.0,"cache_read_price":0.0,"apis":{}}
            ]
        }))
        .unwrap()
    }

    async fn get_json(st: Arc<GatewayState>, uri: &str, key: Option<&str>) -> (StatusCode, Value) {
        let mut req = Request::builder().uri(uri);
        if let Some(k) = key {
            req = req.header("authorization", format!("Bearer {k}"));
        }
        let res = router(st).oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn models_lists_groups_and_models() {
        let (status, body) = get_json(state(GatewayConfig::default(), cat()), "/v1/models", None).await;
        assert_eq!(status, StatusCode::OK);
        let ids: Vec<&str> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"group/free"));
        assert!(ids.contains(&"group/deepseek"));
        assert!(ids.contains(&"deepseek-v4.1-flash"));

        let deepseek = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "group/deepseek")
            .unwrap();
        assert_eq!(deepseek["members"], json!(["deepseek-v4.1-flash"]));
        let free = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "group/free")
            .unwrap();
        assert_eq!(free["members"], json!(["muse-ember-1.1-free"]));
    }

    #[tokio::test]
    async fn api_key_is_enforced_when_set() {
        let mut cfg = GatewayConfig::default();
        cfg.api_key = "sk-test".into();
        let st = state(cfg, cat());
        let (status, _) = get_json(st.clone(), "/v1/models", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = get_json(st, "/v1/models", Some("sk-test")).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn unknown_group_is_404() {
        let st = state(GatewayConfig::default(), cat());
        let req = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"model":"group/nope","messages":[]}"#))
            .unwrap();
        let res = router(st).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn missing_model_is_400() {
        let st = state(GatewayConfig::default(), cat());
        let req = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"messages":[]}"#))
            .unwrap();
        let res = router(st).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn upstream_down_is_502_with_reason() {
        // 端口 9 不可用：上游必然失败
        let st = state(GatewayConfig::default(), cat());
        let req = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"model":"group/deepseek","messages":[{"role":"user","content":"hi"}]}"#,
            ))
            .unwrap();
        let res = router(st).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn session_id_prefers_headers_then_stays_stable() {
        let mut h = HeaderMap::new();
        h.insert("x-opencode-session", HeaderValue::from_static("ses_1"));
        assert_eq!(session_id(&h, &json!({})), "ses_1");

        let empty = HeaderMap::new();
        let body = json!({"messages":[{"role":"user","content":"hello"}]});
        let a = session_id(&empty, &body);
        let b = session_id(&empty, &body);
        assert_eq!(a, b);
        assert_ne!(a, session_id(&empty, &json!({"messages":[{"role":"user","content":"other"}]})));
    }
}
