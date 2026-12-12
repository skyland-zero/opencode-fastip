//! 网关 HTTP 服务：对客户端暴露 OpenAI 兼容接口，对上游转发到 OpenCode Go。
//!
//! 端点：
//! - `GET  /health`
//! - `GET  /v1/models`           目录 + 路由组（`group/<id>`）
//! - `POST /v1/chat/completions` Chat Completions 入口 → 上游同协议
//! - `POST /v1/responses`        Responses 入口 → 上游同协议
//! - `POST /v1/messages`         Anthropic Messages 入口 → 上游同协议
//!
//! 调用方选入口协议：模型原生支持就直通转发，不支持但可转换时经网关翻译
//! （chat 与 responses/messages 直译，responses 与 messages 经 chat 两跳，见 translate 模块）。

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{Value, json};

use crate::gateway::agent;
use crate::gateway::catalog::Catalog;
use crate::gateway::config::{GatewayConfig, Stays};
use crate::gateway::group;
use crate::gateway::translate;
use crate::gateway::upstream::{Upstream, retryable, truncate};

/// 对外入口：调用方选的协议决定上游路径，原样转发。
const ENTRYPOINTS: [(&str, &str); 3] = [
    ("chat-completions", "/v1/chat/completions"),
    ("responses", "/v1/responses"),
    ("messages", "/v1/messages"),
];

/// 一次路由尝试（含失败后转移的中间节点）。
#[derive(Clone, Debug, PartialEq)]
pub struct RouteTry {
    pub member: String,
    pub status: u16,
    pub ms: u64,
    pub error: String,
}

/// 最近一次路由结果，供概览页展示。
#[derive(Clone, Debug, PartialEq)]
pub struct RouteEvent {
    pub seq: u64,
    pub ts_ms: u64,
    pub agent: String,
    pub agent_name: String,
    pub session: String,
    pub asked: String,
    pub group: Option<String>,
    /// 组的选路策略（中文标签）；直连模型为 None。
    pub routing: Option<String>,
    /// 按选路顺序排好的候选（本次实际会尝试的）。
    pub members: Vec<String>,
    pub tries: Vec<RouteTry>,
    /// 最终响应的模型；全部失败时是最后一个尝试的模型。
    pub final_model: String,
    pub status: u16,
    pub ms: u64,
}

const RECENT_MAX: usize = 64;

/// 共享状态。
pub struct GatewayState {
    pub config: RwLock<Arc<GatewayConfig>>,
    pub catalog: RwLock<Arc<Catalog>>,
    /// 上游客户端；代理/地址/key/超时变了会整体换掉（见 [`Self::update_config`]）。
    pub upstream: RwLock<Upstream>,
    /// 每个组的轮换计数（rotate / weight）。
    rounds: Mutex<BTreeMap<String, u64>>,
    /// 会话粘性：session id →（上次服务的成员, 最后使用时间 ms）。
    sessions: Mutex<BTreeMap<String, (String, u64)>>,
    /// 最近路由事件（尾部最新）。
    recent: Mutex<VecDeque<RouteEvent>>,
    /// 近 72 小时 token/TPS 记录。
    metrics: Mutex<VecDeque<crate::gateway::metrics::UsageRecord>>,
    /// metrics 写入次数；UI 用它跳过没有新写入的全量快照克隆。
    metrics_version: std::sync::atomic::AtomicU64,
    metrics_writes: std::sync::atomic::AtomicU64,
    seq: std::sync::atomic::AtomicU64,
    /// 串行化热更新（两个保存并发时会把 config/upstream 交叉写坏）。
    update_lock: Mutex<()>,
    /// 上游 base/key 变过、目录还没按新上游刷新过。
    catalog_stale: std::sync::atomic::AtomicBool,
    /// 用量文件 append/compact 的串行锁（防快照与 append 交错丢记录）。
    metrics_io: Arc<Mutex<()>>,
}

/// 锁中毒时取回内部值继续用：单次 panic 不该把整个网关钉死。
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn read_lock<T>(m: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    m.read().unwrap_or_else(|e| e.into_inner())
}
fn write_lock<T>(m: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    m.write().unwrap_or_else(|e| e.into_inner())
}

impl GatewayState {
    fn next_round(&self, group: &str) -> u64 {
        let mut m = self.rounds.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.entry(group.to_string()).or_insert(0);
        let v = *n;
        *n = n.wrapping_add(1);
        v
    }

    fn remembered(&self, session: &str, members: &[String]) -> Option<String> {
        let mut m = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let hit = m
            .get(session)
            .filter(|(prev, _)| members.iter().any(|x| x == prev))
            .map(|(prev, _)| prev.clone());
        if hit.is_some()
            && let Some(v) = m.get_mut(session)
        {
            v.1 = crate::log::now_ms();
        }
        hit
    }

    fn remember(&self, session: &str, member: &str) {
        let mut m = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let now = crate::log::now_ms();
        // 到上限时淘汰最旧的 1/4，而不是全清：全清会让所有会话的粘性同时丢失。
        if m.len() >= 4096 && !m.contains_key(session) {
            let mut oldest: Vec<(String, u64)> = m
                .iter()
                .map(|(k, (_, t))| (k.clone(), *t))
                .collect();
            oldest.sort_by_key(|(_, t)| *t);
            let drop_n = (oldest.len() / 4).max(1);
            for (k, _) in oldest.into_iter().take(drop_n) {
                m.remove(&k);
            }
        }
        m.insert(session.to_string(), (member.to_string(), now));
    }

    /// 记录一条路由事件（最近 N 条，尾部最新）。
    fn record(&self, ev: RouteEvent) {
        let mut q = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() >= RECENT_MAX {
            q.pop_front();
        }
        q.push_back(ev);
    }

    /// 读取最近路由事件（按时间正序）。
    pub fn recent_routes(&self) -> Vec<RouteEvent> {
        self.recent.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }

    /// 记录一条用量指标（内存 + JSONL 持久化，保留 72 小时）。
    ///
    /// 文件 IO 在 `metrics_io` 锁内串行：append 与每 200 次的 compact 不会交错
    /// （否则 compact 的快照会把快照之后 append 的记录从文件里冲掉）。
    /// compact 本身挪到单独线程，避免在流的 poll/drop 路径上同步写盘。
    fn record_metric(self: &Arc<Self>, rec: crate::gateway::metrics::UsageRecord) {
        let due_compact = {
            let _io = lock(&self.metrics_io);
            {
                let mut q = lock(&self.metrics);
                q.push_back(rec.clone());
                let now = crate::log::now_ms();
                crate::gateway::metrics::prune_records(&mut q, now);
            }
            self.metrics_version
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if let Err(e) = crate::gateway::metrics::append_record(&rec) {
                log::warn!("写入 gateway-usage.jsonl 失败: {e}");
            }
            let n = self
                .metrics_writes
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                + 1;
            n % 200 == 0
        };
        if due_compact {
            let st = self.clone();
            std::thread::spawn(move || {
                let _io = lock(&st.metrics_io);
                let snap: Vec<crate::gateway::metrics::UsageRecord> =
                    lock(&st.metrics).iter().cloned().collect();
                if let Err(e) = crate::gateway::metrics::compact_file(&snap) {
                    log::warn!("压缩 gateway-usage.jsonl 失败: {e}");
                }
            });
        }
    }

    /// 获取 72 小时内的用量记录（按时间正序）。
    pub fn recent_metrics(&self) -> Arc<Vec<crate::gateway::metrics::UsageRecord>> {
        Arc::new(self.metrics.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect())
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    }

    /// metrics 写入版本：没变说明 UI 手里的快照仍然有效。
    pub fn metrics_version(&self) -> u64 {
        self.metrics_version
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 已分配的最大路由事件 seq：没变说明没有新事件需要同步。
    pub fn route_seq(&self) -> u64 {
        self.seq.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 热更新运行中的配置：组、成员顺序、路由、白名单、代理与上游客户端立即生效。
    ///
    /// `listen` 和总开关 `enabled` 只在启动时使用，改动以提示形式返回，运行时保持原值，
    /// 直到重启应用。返回的 `Ok` 是这些提示（也可能包含被修正的字段）。
    pub fn update_config(&self, mut cfg: GatewayConfig) -> Result<Vec<String>, String> {
        // 串行化：两个保存并发时不至于 config 与 upstream 交叉写坏。
        let _update_guard = lock(&self.update_lock);
        let fixed = cfg.sanitize();
        let old = read_lock(&self.config).clone();
        let mut notes = Vec::new();
        if !fixed.is_empty() {
            notes.push(format!("已修正网关字段: {}", fixed.join(", ")));
        }
        if cfg.listen != old.listen {
            notes.push(format!("监听地址改为 {}，需重启应用生效", cfg.listen));
            cfg.listen = old.listen.clone();
        }
        if cfg.enabled != old.enabled {
            notes.push(format!(
                "网关{}，需重启应用生效",
                if cfg.enabled { "启用" } else { "停用" }
            ));
            cfg.enabled = old.enabled;
        }

        // base / key / 代理地址与凭据 / 超时是上游 client 的构建参数，变了就重建。
        // 代理范围与按模型覆盖不需要重建：每个请求都会重新读取当前配置。
        let upstream_changed =
            cfg.upstream_base != old.upstream_base || cfg.upstream_key != old.upstream_key;
        let rebuild = upstream_changed
            || cfg.proxy.client_params() != old.proxy.client_params()
            || cfg.request_timeout_seconds != old.request_timeout_seconds;
        let upstream = if rebuild {
            Some(
                Upstream::new(
                    &cfg.upstream_base,
                    &cfg.upstream_key,
                    &cfg.proxy,
                    Duration::from_secs(cfg.request_timeout_seconds),
                )
                .map_err(|e| format!("重建上游客户端失败: {e}"))?,
            )
        } else {
            None
        };

        // 先换配置再换 client，与请求处理里「先读配置、再读 upstream」的顺序对齐，
        // 并发窗口里最差是新配置配旧 client，不会出现旧规则配新 client 的反向错位。
        *write_lock(&self.config) = Arc::new(cfg);
        if let Some(upstream) = upstream {
            *write_lock(&self.upstream) = upstream;
        }
        if upstream_changed {
            // 目录是旧上游的：标记过期，刷新循环下一 tick 立刻按新上游重拉。
            self.catalog_stale
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(notes)
    }
}

/// 建路由。
pub fn router(st: Arc<GatewayState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/responses", post(responses))
        .route("/v1/messages", post(messages))
        .fallback(not_found)
        // axum 的 Bytes extractor 默认只吃 2MB：长上下文和多模态请求合法地超过它。
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(st)
}

/// 启动并阻塞。
/// listen 是否指向非本机地址（解析失败时按本机对待，bind 自会报错）。
fn listen_is_non_loopback(listen: &str) -> bool {
    use std::net::ToSocketAddrs;
    match listen.to_socket_addrs() {
        Ok(mut iter) => iter.any(|a| !a.ip().is_loopback()),
        Err(_) => false,
    }
}

pub async fn serve(mut cfg: GatewayConfig) -> std::io::Result<()> {
    let fixed = cfg.sanitize();
    if !fixed.is_empty() {
        log::warn!("gateway.json 修正了字段: {}", fixed.join(", "));
    }
    // 非本机监听又没设客户端 key：等于把上游 key 开放给整个局域网，先拒绝启动。
    if cfg.api_key.trim().is_empty() && listen_is_non_loopback(&cfg.listen) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "网关监听 {} 不是本机地址，但没有设置 api_key，拒绝启动（把 gateway.json 的 listen 改回 127.0.0.1 或设一个 api_key）",
                cfg.listen
            ),
        ));
    }
    let catalog = Catalog::load_cached().unwrap_or_default();
    let upstream = Upstream::new(
        &cfg.upstream_base,
        &cfg.upstream_key,
        &cfg.proxy,
        Duration::from_secs(cfg.request_timeout_seconds),
    )
    .map_err(|e| std::io::Error::other(e.to_string()))?;

    // 有历史记录时版本从 1 起，让 UI 首帧能拉到全量（0 = 空快照）。
    let loaded_metrics = crate::gateway::metrics::load_recent(crate::log::now_ms());
    let initial_metrics_version = u64::from(!loaded_metrics.is_empty());
    let st = Arc::new(GatewayState {
        config: RwLock::new(Arc::new(cfg.clone())),
        catalog: RwLock::new(Arc::new(catalog)),
        upstream: RwLock::new(upstream),
        rounds: Mutex::new(BTreeMap::new()),
        sessions: Mutex::new(BTreeMap::new()),
        recent: Mutex::new(VecDeque::new()),
        metrics: Mutex::new(loaded_metrics),
        metrics_version: std::sync::atomic::AtomicU64::new(initial_metrics_version),
        metrics_writes: std::sync::atomic::AtomicU64::new(0),
        seq: std::sync::atomic::AtomicU64::new(0),
        update_lock: Mutex::new(()),
        catalog_stale: std::sync::atomic::AtomicBool::new(false),
        metrics_io: Arc::new(Mutex::new(())),
    });
    crate::gateway::publish_state(st.clone());

    // 先绑端口再拉目录：上游卡住时网关至少先活着（用缓存目录先服务）。
    let listener = tokio::net::TcpListener::bind(&cfg.listen).await?;
    log::info!("网关已启动: http://{}/v1", cfg.listen);

    // 目录刷新：启动先拉一次，之后按间隔；热更新换了上游 (catalog_stale) 时下一 tick 立刻重拉。
    {
        let st = st.clone();
        tokio::spawn(async move {
            refresh_catalog(&st).await;
            let mut waited: u64 = 0;
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                waited += 60;
                if st.catalog_stale.load(std::sync::atomic::Ordering::Relaxed) {
                    waited = 0;
                    refresh_catalog(&st).await;
                    continue;
                }
                let mins = read_lock(&st.config)
                    .catalog_refresh_minutes
                    .clamp(1, 24 * 60) as u64;
                if waited >= mins * 60 {
                    waited = 0;
                    refresh_catalog(&st).await;
                }
            }
        });
    }

    axum::serve(listener, router(st)).await
}

async fn refresh_catalog(st: &GatewayState) {
    // 没有上游 key 就拉不了目录，也不该写变化标记。
    if st.config.read().unwrap_or_else(|e| e.into_inner()).upstream_key.trim().is_empty() {
        log::info!("没有上游 key，跳过模型目录刷新");
        return;
    }
    let upstream = st.upstream.read().unwrap_or_else(|e| e.into_inner()).clone();
    match upstream.fetch_catalog().await {
        Ok(cat) => {
            // 空目录多半是上游抽风（200 + 空 data）：不能冲掉好缓存。
            let existing_nonempty =
                !read_lock(&st.catalog).models.is_empty();
            if cat.models.is_empty() && existing_nonempty {
                log::warn!("上游返回空目录，保留现有 {} 个模型不覆盖", read_lock(&st.catalog).models.len());
                return;
            }
            st.catalog_stale
                .store(false, std::sync::atomic::Ordering::Relaxed);
            if let Err(e) = cat.save_cached() {
                log::warn!("目录缓存写入失败: {e}");
            }
            // 免费模型变了就留个标记，UI 心跳会重新展开分组并同步客户端配置。
            let change = crate::gateway::sync::diff(&st.catalog.read().unwrap_or_else(|e| e.into_inner()), &cat);
            if !change.is_empty() {
                match crate::gateway::sync::SyncMarker::real().write(&change) {
                    Ok(()) => log::info!("{}，等待客户端同步", change.summary()),
                    Err(e) => log::warn!("写目录变化标记失败: {e}"),
                }
            }
            log::info!("模型目录已更新: {} 个模型", cat.models.len());
            *st.catalog.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(cat);
        }
        Err(e) => {
            let n = st.catalog.read().unwrap_or_else(|e| e.into_inner()).models.len();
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
    let cat = st.catalog.read().unwrap_or_else(|e| e.into_inner()).clone();
    let cfg = st.config.read().unwrap_or_else(|e| e.into_inner()).clone();

    let mut data: Vec<Value> = Vec::new();
    for g in cfg.groups.iter().filter(|g| g.enabled) {
        let members = group::resolve(g, &cat);
        // 解析为空的组先不挂出来（目录还没拉到时一闪而过好过挂个用不了的模型）。
        if members.is_empty() {
            continue;
        }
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
        let native = group_endpoints(&members, &cat);
        let compatible = compatible_group_endpoints(&members, &cat, &cfg);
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
            "native_endpoints": native,
            "endpoints": compatible,
        }));
    }
    for e in &cat.models {
        if !cfg.model_enabled(&e.id) {
            continue;
        }
        let ids = [e.id.clone()];
        let native = native_endpoints(&ids, &cat);
        let compatible = compatible_native_endpoints(&ids, &cat, &cfg);
        data.push(json!({
            "id": e.id,
            "object": "model",
            "owned_by": "opencode-go",
            "name": e.name,
            "created": 0,
            "context_length": e.context,
            "max_output_tokens": e.max_output,
            "limited_regions": e.limited_regions,
            "api": e.best_api(&cfg.protocol_priority),
            "native_endpoints": native,
            "endpoints": compatible,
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

async fn completion(
    State(st): State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Bytes,
    protocol: &'static str,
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

    let cfg = st.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let cat = st.catalog.read().unwrap_or_else(|e| e.into_inner()).clone();
    let upstream = st.upstream.read().unwrap_or_else(|e| e.into_inner()).clone();
    let session = session_id(&headers, &v);
    let client = agent::identify(&headers);
    let started = Instant::now();
    let seq = st.next_seq();

    // 组：解析成员并按策略排序；普通模型：就它一个。
    let (group_id, members, routing, stays) = match asked.strip_prefix("group/") {
        Some(gid_raw) => {
            // sanitize 把组 id 统一成小写；查找时也归一化，不让 `group/Free` 404。
            let gid = gid_raw.to_ascii_lowercase();
            let Some(g) = cfg.groups.iter().find(|g| g.id == gid) else {
                return error_response(
                    StatusCode::NOT_FOUND,
                    "model_not_found",
                    &format!("没有路由组 {gid}"),
                );
            };
            if !g.enabled {
                return error_response(
                    StatusCode::NOT_FOUND,
                    "model_not_found",
                    &format!("路由组 {gid} 已停用"),
                );
            }
            let resolved = group::resolve(g, &cat);
            if resolved.is_empty() {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &format!("路由组 {gid} 里没有可用模型（成员都没匹配上）"),
                );
            }
            let available_native = group_endpoints(&resolved, &cat);
            let available_compat = compatible_group_endpoints(&resolved, &cat, &cfg);
            // 目录里完全没有的成员不进可用性计数；只剩未知成员时别在这里短路，
            // 交给后面的尝试拿上游明确报错。
            let has_unknown = resolved.iter().any(|m| cat.get(m).is_none());
            if available_compat.is_empty() && !has_unknown {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &format!(
                        "路由组 {gid} 没有成员可用于 {protocol} 入口（含协议转换）；原生可用: {}；网关可用: {}",
                        endpoint_list(&available_native),
                        endpoint_list(&available_compat)
                    ),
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
            // 分区：目录已知且能（直通或转换）到该入口的成员在前并保持选路顺序；
            // 目录未知的成员垫底——已知成员都失败时才当最后一次尝试拿上游报错，
            // 不再像以前那样排在最前、一个坏成员就毒化整组。已知但不兼容的剔除。
            let mut known: Vec<String> = Vec::new();
            let mut unknown: Vec<String> = Vec::new();
            for m in ordered {
                match cat.get(&m) {
                    Some(e) if pick_upstream(protocol, e, &cfg).is_some() => known.push(m),
                    Some(_) => {}
                    None => unknown.push(m),
                }
            }
            let mut members = known;
            members.extend(unknown);
            if members.is_empty() {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &format!(
                        "路由组 {gid} 没有成员可用于 {protocol} 入口（含协议转换）；原生可用: {}；网关可用: {}",
                        endpoint_list(&available_native),
                        endpoint_list(&available_compat)
                    ),
                );
            }
            (Some(g.id.clone()), members, Some(g.routing.label().to_string()), Some(g.stays))
        }
        None => {
            if !cfg.model_enabled(&asked) {
                return error_response(
                    StatusCode::NOT_FOUND,
                    "model_not_found",
                    &format!("模型 {asked} 未启用（gateway.json 的 enabled_models）"),
                );
            }
            let Some(entry) = cat.get(&asked) else {
                return error_response(
                    StatusCode::NOT_FOUND,
                    "model_not_found",
                    &format!("目录里没有模型 {asked}"),
                );
            };
            if pick_upstream(protocol, entry, &cfg).is_none() {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_request_error",
                    &format!(
                        "模型 {asked} 不支持 {protocol} 入口（含协议转换）；可用: {}",
                        endpoint_list(&native_endpoints(&[asked.clone()], &cat))
                    ),
                );
            }
            (None, vec![asked.clone()], None, None)
        }
    };

    // 流式 chat-completions 自动补 include_usage，确保能拿到 token 用量。
    let mut v = v;
    if protocol == "chat-completions" && v.get("stream").and_then(|s| s.as_bool()).unwrap_or(false) {
        let has = v
            .get("stream_options")
            .and_then(|o| o.get("include_usage"))
            .and_then(|u| u.as_bool())
            .is_some();
        if !has {
            if let Some(obj) = v.as_object_mut() {
                let so = obj.entry("stream_options").or_insert_with(|| json!({}));
                if let Some(so) = so.as_object_mut() {
                    so.entry("include_usage").or_insert(json!(true));
                }
            }
        }
    }

    let mut tries: Vec<RouteTry> = Vec::new();
    let mut last: Option<(u16, String, String)> = None; // 状态 / 正文 / 模型
    let downstream_stream = v.get("stream").and_then(|s| s.as_bool()).unwrap_or(false);
    for (i, member) in members.iter().enumerate() {
        let entry = cat.get(member);
        let limited = entry.map(|e| e.limited_regions).unwrap_or(false);
        let proxy = cfg.proxy.use_proxy(member, group_id.as_deref(), limited);
        let upstream_protocol = entry
            .and_then(|e| pick_upstream(protocol, e, &cfg))
            .unwrap_or_else(|| protocol.to_string());
        let mut b = v.clone();
        b["model"] = json!(member);
        if upstream_protocol != protocol {
            b = match translate::translate_request(protocol, &upstream_protocol, &b) {
                Ok(v) => v,
                Err(e) => {
                    let msg = format!("协议转换失败({protocol}->{upstream_protocol}): {e}");
                    tries.push(RouteTry {
                        member: member.clone(),
                        status: 400,
                        ms: 0,
                        error: truncate(&msg, 200),
                    });
                    let last_one = i + 1 == members.len();
                    if last_one {
                        st.record(RouteEvent {
                            seq,
                            ts_ms: crate::log::now_ms(),
                            agent: client.id.clone(),
                            agent_name: client.name.to_string(),
                            session: session.clone(),
                            asked: asked.clone(),
                            group: group_id.clone(),
                            routing: routing.clone(),
                            members: members.clone(),
                            tries,
                            final_model: member.clone(),
                            status: 400,
                            ms: started.elapsed().as_millis() as u64,
                        });
                        return error_response(StatusCode::BAD_REQUEST, "invalid_request_error", &msg);
                    }
                    last = Some((400, msg, member.clone()));
                    continue;
                }
            };
            b["model"] = json!(member);
        }
        // chat 下游直通时补 include_usage；转换后的目标协议按需处理
        if upstream_protocol == "chat-completions" && downstream_stream {
            let has = b
                .get("stream_options")
                .and_then(|o| o.get("include_usage"))
                .and_then(|u| u.as_bool())
                .is_some();
            if !has {
                if let Some(obj) = b.as_object_mut() {
                    let so = obj.entry("stream_options").or_insert_with(|| json!({}));
                    if let Some(so) = so.as_object_mut() {
                        so.entry("include_usage").or_insert(json!(true));
                    }
                }
            }
        }
        let t0 = Instant::now();

        match upstream.chat(&b, entry, &upstream_protocol, proxy, &session).await {
            Ok(resp) => {
                let status = resp.status();
                let last_one = i + 1 == members.len();
                if status.is_success() {
                    // 粘性写入与读取端用同一道门：stays=off/turn 的组不记，
                    // 省得键越攒越多、之后热改成 session 时突然吃到陈旧映射。
                    if group_id.is_some()
                        && matches!(stays, Some(Stays::Auto | Stays::Session))
                    {
                        st.remember(&session, member);
                    }
                    tries.push(RouteTry {
                        member: member.clone(),
                        status: status.as_u16(),
                        ms: t0.elapsed().as_millis() as u64,
                        error: String::new(),
                    });
                    st.record(RouteEvent {
                        seq,
                        ts_ms: crate::log::now_ms(),
                        agent: client.id.clone(),
                        agent_name: client.name.to_string(),
                        session: session.clone(),
                        asked: asked.clone(),
                        group: group_id.clone(),
                        routing: routing.clone(),
                        members: members.clone(),
                        tries,
                        final_model: member.clone(),
                        status: status.as_u16(),
                        ms: started.elapsed().as_millis() as u64,
                    });
                    let rec = crate::gateway::metrics::UsageRecord {
                        ts_ms: crate::log::now_ms(),
                        asked_model: asked.clone(),
                        model: member.clone(),
                        group: group_id.clone(),
                        agent: client.id.clone(),
                        agent_name: client.name.to_string(),
                        protocol: if upstream_protocol == protocol { protocol.to_string() } else { format!("{protocol}->{upstream_protocol}") },
                        status: status.as_u16(),
                        stream: downstream_stream,
                        total_ms: started.elapsed().as_millis() as u64,
                        ttft_ms: None,
                        prompt_tokens: None,
                        completion_tokens: None,
                        total_tokens: None,
                        tps: None,
                    };
                    return forward(resp, st.clone(), rec, started, protocol, &upstream_protocol, downstream_stream).await;
                }
                let code = status.as_u16();
                // 先留下要透传的头，再限长读正文（别为错误响应把整份 body 吃进内存）。
                let retry_after = resp.headers().get(header::RETRY_AFTER).cloned();
                let req_id = resp
                    .headers()
                    .get("x-request-id")
                    .or_else(|| resp.headers().get("openai-request-id"))
                    .cloned();
                let content_type = resp.headers().get(header::CONTENT_TYPE).cloned();
                let err_bytes = crate::gateway::upstream::read_capped(resp, 64 * 1024)
                    .await
                    .unwrap_or_default();
                let text = truncate(&String::from_utf8_lossy(&err_bytes), 400);
                tries.push(RouteTry {
                    member: member.clone(),
                    status: code,
                    ms: t0.elapsed().as_millis() as u64,
                    error: text.clone(),
                });
                // 换成员的条件：可重试类状态码；目录未知的成员 404（多半是已下线）也换；
                // 403 若是鉴权/订阅问题，组里每个成员用的是同一把 key，换了也白换。
                let member_unknown = entry.is_none();
                let should_retry = retryable(code) && !looks_like_auth_error(&text)
                    || (code == 404 && member_unknown);
                if !should_retry || last_one {
                    st.record(RouteEvent {
                        seq,
                        ts_ms: crate::log::now_ms(),
                        agent: client.id.clone(),
                        agent_name: client.name.to_string(),
                        session: session.clone(),
                        asked: asked.clone(),
                        group: group_id.clone(),
                        routing: routing.clone(),
                        members: members.clone(),
                        tries,
                        final_model: member.clone(),
                        status: code,
                        ms: started.elapsed().as_millis() as u64,
                    });
                    return upstream_error_response(
                        code,
                        err_bytes,
                        content_type,
                        retry_after,
                        req_id,
                    );
                }
                log::warn!("{member} 返回 {code}，试下一个: {}", truncate(&text, 120));
                last = Some((code, text, member.clone()));
            }
            Err(e) => {
                let msg = e.to_string();
                tries.push(RouteTry {
                    member: member.clone(),
                    status: 502,
                    ms: t0.elapsed().as_millis() as u64,
                    error: truncate(&msg, 200),
                });
                let last_one = i + 1 == members.len();
                if last_one {
                    st.record(RouteEvent {
                        seq,
                        ts_ms: crate::log::now_ms(),
                        agent: client.id.clone(),
                        agent_name: client.name.to_string(),
                        session: session.clone(),
                        asked: asked.clone(),
                        group: group_id.clone(),
                        routing: routing.clone(),
                        members: members.clone(),
                        tries,
                        final_model: member.clone(),
                        status: 502,
                        ms: started.elapsed().as_millis() as u64,
                    });
                    return error_response(StatusCode::BAD_GATEWAY, "upstream_unreachable", &msg);
                }
                log::warn!("{member} 连接失败，试下一个: {}", truncate(&msg, 120));
                last = Some((502, msg, member.clone()));
            }
        }
    }

    let (code, text, member) = last.unwrap_or((502, "没有可用成员".into(), asked.clone()));
    error_response(
        StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY),
        "upstream_error",
        &format!("{member}: {text}"),
    )
}

/// 三个入口只决定上游协议；请求体原样透传。
async fn chat_completions(
    st: State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    completion(st, headers, body, "chat-completions").await
}

async fn responses(
    st: State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    completion(st, headers, body, "responses").await
}

async fn messages(
    st: State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    completion(st, headers, body, "messages").await
}

/// 把上游响应交给客户端；同协议直通，跨协议时做 JSON/SSE 转换。
async fn forward(
    resp: reqwest::Response,
    st: Arc<GatewayState>,
    rec: crate::gateway::metrics::UsageRecord,
    started: Instant,
    downstream_protocol: &str,
    upstream_protocol: &str,
    downstream_stream: bool,
) -> Response {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = resp.headers().get(header::CONTENT_TYPE).cloned();
    let request_id = resp
        .headers()
        .get("x-request-id")
        .or_else(|| resp.headers().get("openai-request-id"))
        .cloned();
    let is_sse = content_type
        .as_ref()
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(downstream_stream);

    let needs_translate = downstream_protocol != upstream_protocol;

    // 非直通 + 非 SSE：限长缓冲 JSON 后转换（16MB 足够覆盖正常补全响应）。
    if needs_translate && !is_sse {
        let bytes = match crate::gateway::upstream::read_capped(resp, 16 * 1024 * 1024).await {
            Ok(b) => b,
            Err(e) => return error_response(StatusCode::BAD_GATEWAY, "upstream_error", &format!("读取上游响应失败: {e}")),
        };
        let mut rec2 = rec;
        rec2.ttft_ms = Some(started.elapsed().as_millis() as u64);
        rec2.total_ms = rec2.ttft_ms.unwrap_or(0);
        let (p,c,t) = crate::gateway::metrics::parse_usage_from_json_bytes(&bytes);
        rec2.prompt_tokens = p;
        rec2.completion_tokens = c;
        rec2.total_tokens = t.or_else(|| match (p,c) { (Some(p),Some(c)) => Some(p.saturating_add(c)), _ => None });
        rec2.tps = crate::gateway::metrics::UsageRecord::calc_tps(rec2.completion_tokens, rec2.total_ms, rec2.ttft_ms);
        st.record_metric(rec2);
        let parsed: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                // can't parse, pass through
                let mut out = Response::new(Body::from(bytes));
                *out.status_mut() = status;
                if let Some(ct) = content_type { out.headers_mut().insert(header::CONTENT_TYPE, ct); }
                return out;
            }
        };
        let converted = match translate::translate_response_json(upstream_protocol, downstream_protocol, &parsed) {
            Ok(v) => v,
            Err(e) => return error_response(StatusCode::BAD_GATEWAY, "translate_error", &format!("响应协议转换失败: {e}")),
        };
        let mut out = Json(converted).into_response();
        *out.status_mut() = status;
        if let Some(id) = request_id { out.headers_mut().insert("x-request-id", id); }
        return out;
    }

    let tap = Arc::new(Mutex::new(TapState::default()));
    let guard = Arc::new(Mutex::new(Some(TapGuard {
        st: st.clone(),
        rec,
        started,
        is_sse,
        tap: tap.clone(),
    })));

    let upstream_stream = resp.bytes_stream();
    let tap2 = tap.clone();
    let stream = upstream_stream.map(move |chunk| {
        if let Ok(bytes) = &chunk {
            let mut t = tap2.lock().unwrap_or_else(|e| e.into_inner());
            if t.first_byte_ms.is_none() && !bytes.is_empty() {
                t.first_byte_ms = Some(started.elapsed().as_millis() as u64);
            }
            // usage 只出现在响应尾部（SSE 最后一个 data 事件 / JSON 的 usage 字段），
            // 8 KB 足够覆盖；每个并发请求少占 56 KB。
            const MAX: usize = 8 * 1024;
            t.tail.extend_from_slice(bytes);
            if t.tail.len() > MAX {
                let drop_n = t.tail.len() - MAX;
                t.tail.drain(0..drop_n);
            }
        }
        chunk
    });

    let body = if needs_translate && is_sse {
        let from = upstream_protocol.to_string();
        let to = downstream_protocol.to_string();
        let conv_state = Arc::new(Mutex::new(translate::SseState::default()));
        // unfold 而不是 map：流结束后还要把残余的半截事件与终态合成事件吐出去。
        let converted = futures_util::stream::unfold(
            (stream, conv_state, from.clone(), to.clone(), false),
            |(mut s, conv_state, from, to, flushed)| async move {
                if flushed {
                    return None;
                }
                match s.next().await {
                    Some(Ok(bytes)) => {
                        let out = {
                            let mut stt = lock(&conv_state);
                            translate::translate_sse_chunk(&from, &to, &mut stt, &bytes)
                        };
                        Some((
                            Ok::<bytes::Bytes, reqwest::Error>(bytes::Bytes::from(out)),
                            (s, conv_state, from, to, false),
                        ))
                    }
                    Some(Err(e)) => Some((Err(e), (s, conv_state, from, to, false))),
                    None => {
                        let out = {
                            let mut stt = lock(&conv_state);
                            translate::finish_sse(&from, &to, &mut stt)
                        };
                        if out.is_empty() {
                            None
                        } else {
                            Some((
                                Ok::<bytes::Bytes, reqwest::Error>(bytes::Bytes::from(out)),
                                (s, conv_state, from, to, true),
                            ))
                        }
                    }
                }
            },
        );
        let boxed: std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send>> = Box::pin(converted);
        Body::from_stream(GuardedStream { inner: boxed, _guard: guard })
    } else {
        let boxed: std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send>> = Box::pin(stream);
        Body::from_stream(GuardedStream { inner: boxed, _guard: guard })
    };

    let mut out = Response::new(body);
    *out.status_mut() = status;
    if needs_translate && is_sse {
        out.headers_mut().insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static("text/event-stream; charset=utf-8"));
    } else if let Some(ct) = content_type {
        out.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Some(id) = request_id {
        out.headers_mut().insert("x-request-id", id);
    }
    out
}

#[derive(Default)]
struct TapState {
    tail: Vec<u8>,
    first_byte_ms: Option<u64>,
}

struct TapGuard {
    st: Arc<GatewayState>,
    rec: crate::gateway::metrics::UsageRecord,
    started: Instant,
    is_sse: bool,
    tap: Arc<Mutex<TapState>>,
}

impl Drop for TapGuard {
    fn drop(&mut self) {
        let (tail, first_byte_ms) = {
            let t = self.tap.lock().unwrap_or_else(|e| e.into_inner());
            (t.tail.clone(), t.first_byte_ms)
        };
        let mut rec = self.rec.clone();
        rec.total_ms = self.started.elapsed().as_millis() as u64;
        rec.ttft_ms = first_byte_ms;
        rec.stream = self.is_sse;
        let (p, c, total) = if self.is_sse {
            crate::gateway::metrics::parse_usage_from_sse_bytes(&tail)
        } else {
            // tail 只剩最后 8KB，不是完整 JSON：直接抠最后一个 usage 对象。
            crate::gateway::metrics::parse_usage_from_json_tail(&tail)
        };
        rec.prompt_tokens = p;
        rec.completion_tokens = c;
        rec.total_tokens = total.or_else(|| match (p, c) { (Some(p), Some(c)) => Some(p.saturating_add(c)), _ => None });
        rec.tps = crate::gateway::metrics::UsageRecord::calc_tps(rec.completion_tokens, rec.total_ms, rec.ttft_ms);
        self.st.record_metric(rec);
    }
}

struct GuardedStream<S> {
    inner: S,
    _guard: Arc<Mutex<Option<TapGuard>>>,
}

impl<S, I, E> futures_util::Stream for GuardedStream<S>
where
    S: futures_util::Stream<Item = Result<I, E>> + Unpin,
{
    type Item = Result<I, E>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let poll = std::pin::Pin::new(&mut self.inner).poll_next(cx);
        if let std::task::Poll::Ready(None) = &poll {
            if let Some(g) = self._guard.lock().unwrap_or_else(|e| e.into_inner()).take() {
                drop(g);
            }
        }
        poll
    }
}

// ------------------------------------------------------------ 工具

/// 为成员选择上游协议：优先原生直通，否则选可转换协议。
fn pick_upstream(downstream: &str, entry: &crate::gateway::catalog::ModelEntry, cfg: &GatewayConfig) -> Option<String> {
    translate::pick_upstream_protocol(|p| entry.supports(p), downstream, &entry.recommended_api, &cfg.protocol_priority)
}

fn endpoints_for(ids: &[String], cat: &Catalog, all: bool) -> Vec<&'static str> {
    ENTRYPOINTS
        .iter()
        .filter(|(p, _)| {
            let hit = |id: &String| cat.get(id).is_some_and(|e| e.supports(p));
            if all {
                ids.iter().all(hit)
            } else {
                ids.iter().any(hit)
            }
        })
        .map(|(_, path)| *path)
        .collect()
}

fn native_endpoints(ids: &[String], cat: &Catalog) -> Vec<&'static str> {
    endpoints_for(ids, cat, true)
}

fn group_endpoints(ids: &[String], cat: &Catalog) -> Vec<&'static str> {
    endpoints_for(ids, cat, false)
}

fn compatible_endpoints_for(ids: &[String], cat: &Catalog, cfg: &GatewayConfig, all: bool) -> Vec<&'static str> {
    ENTRYPOINTS
        .iter()
        .filter(|(p, _)| {
            let hit = |id: &String| cat.get(id).is_some_and(|e| pick_upstream(p, e, cfg).is_some());
            if all {
                ids.iter().all(hit)
            } else {
                ids.iter().any(hit)
            }
        })
        .map(|(_, path)| *path)
        .collect()
}

fn compatible_native_endpoints(ids: &[String], cat: &Catalog, cfg: &GatewayConfig) -> Vec<&'static str> {
    compatible_endpoints_for(ids, cat, cfg, true)
}

fn compatible_group_endpoints(ids: &[String], cat: &Catalog, cfg: &GatewayConfig) -> Vec<&'static str> {
    compatible_endpoints_for(ids, cat, cfg, false)
}

fn endpoint_list(paths: &[&'static str]) -> String {
    if paths.is_empty() {
        "无".to_string()
    } else {
        paths.join(", ")
    }
}

fn authorize(st: &GatewayState, headers: &HeaderMap) -> Result<(), Response> {
    let key = st.config.read().unwrap_or_else(|e| e.into_inner()).api_key.clone();
    if key.trim().is_empty() {
        return Ok(());
    }
    // 两种合规发法都认：`Authorization: Bearer …`（scheme 大小写不敏感）与
    // Anthropic 客户端用的 `x-api-key:`。
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let (scheme, rest) = v.split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then(|| rest.trim())
        });
    let given = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(bearer)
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
    // 注意：不能用 x-request-id——它每请求唯一，用它粘性永远命不中。
    for name in ["x-opencode-session", "x-session-id"] {
        if let Some(v) = headers.get(name).and_then(|v| v.to_str().ok())
            && !v.trim().is_empty()
        {
            return v.trim().to_string();
        }
    }
    // 同一个会话的请求体通常只追加消息：对首条用户内容取哈希最稳（每轮不变）。
    // 三种协议形状都找：chat/messages 的 `messages`、Responses 的 `input`。
    let seed = first_user_text(body).unwrap_or_else(|| body.to_string());
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    seed.hash(&mut h);
    format!("gw-{:016x}", h.finish())
}

/// 请求体里的第一段用户文本（拼法随协议不同）；找不到返回 None。
fn first_user_text(body: &Value) -> Option<String> {
    fn text_of(content: &Value) -> Option<String> {
        if let Some(s) = content.as_str() {
            return Some(s.to_string());
        }
        let arr = content.as_array()?;
        let mut out = String::new();
        for part in arr {
            for key in ["text", "input_text"] {
                if let Some(t) = part.get(key).and_then(|v| v.as_str()) {
                    out.push_str(t);
                }
            }
        }
        (!out.is_empty()).then_some(out)
    }
    fn first_in(items: &[Value]) -> Option<String> {
        // 先找明确 role=user 的；找不到再退第一条带 content 的。
        items
            .iter()
            .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
            .and_then(|m| m.get("content"))
            .and_then(text_of)
            .or_else(|| {
                items
                    .iter()
                    .find_map(|m| m.get("content"))
                    .and_then(text_of)
            })
    }
    if let Some(msgs) = body.get("messages").and_then(|m| m.as_array())
        && let Some(t) = first_in(msgs)
    {
        return Some(t);
    }
    match body.get("input") {
        Some(Value::String(s)) => return Some(s.clone()),
        Some(Value::Array(items)) => {
            if let Some(t) = first_in(items) {
                return Some(t);
            }
        }
        _ => {}
    }
    body.get("prompt")
        .and_then(|p| p.as_str())
        .map(str::to_string)
}

/// 403 的正文若明显是鉴权/订阅类问题（如 key 失效），同组每个成员用的都是
/// 同一把上游 key，逐个重试没有意义；区域限制类 403 不在此列，照常转移。
fn looks_like_auth_error(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    [
        "invalid api key",
        "invalid_api_key",
        "incorrect api key",
        "unauthorized",
        "authentication",
        "no subscription",
        "subscription required",
        "insufficient_quota",
        "api key not valid",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// 上游错误的最终响应：状态码原样、正文限长透传（能解析成 JSON 就保持 JSON），
/// 并保留 Retry-After / request-id——下游 SDK 的错误解析和重试退避都靠这些。
fn upstream_error_response(
    code: u16,
    bytes: Vec<u8>,
    content_type: Option<axum::http::HeaderValue>,
    retry_after: Option<axum::http::HeaderValue>,
    req_id: Option<axum::http::HeaderValue>,
) -> Response {
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut out = if serde_json::from_slice::<Value>(&bytes).is_ok() {
        let mut r = Response::new(Body::from(bytes));
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        r
    } else {
        let mut r = error_response(
            status,
            "upstream_error",
            &truncate(&String::from_utf8_lossy(&bytes), 400),
        );
        if let Some(ct) = content_type {
            r.headers_mut().insert(header::CONTENT_TYPE, ct);
        }
        r
    };
    *out.status_mut() = status;
    if let Some(v) = retry_after {
        out.headers_mut().insert(header::RETRY_AFTER, v);
    }
    if let Some(v) = req_id {
        out.headers_mut().insert("x-request-id", v);
    }
    out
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
        let upstream = Upstream::new(
            "http://127.0.0.1:9/v1",
            "k",
            &cfg.proxy,
            Duration::from_secs(1),
        )
        .unwrap();
        Arc::new(GatewayState {
            config: RwLock::new(Arc::new(cfg)),
            catalog: RwLock::new(Arc::new(cat)),
            upstream: RwLock::new(upstream),
            rounds: Mutex::new(BTreeMap::new()),
            sessions: Mutex::new(BTreeMap::new()),
            recent: Mutex::new(VecDeque::new()),
            metrics: Mutex::new(VecDeque::new()),
            metrics_version: std::sync::atomic::AtomicU64::new(0),
            metrics_writes: std::sync::atomic::AtomicU64::new(0),
            seq: std::sync::atomic::AtomicU64::new(0),
            update_lock: Mutex::new(()),
            catalog_stale: std::sync::atomic::AtomicBool::new(false),
            metrics_io: Arc::new(Mutex::new(())),
        })
    }

    fn cat() -> Catalog {
        serde_json::from_value(serde_json::json!({
            "fetched_at_ms": 0,
            "models": [
                {"id":"deepseek-v4.1-flash","name":"DeepSeek","canonical_id":"","limited_regions":false,"recommended_api":"chat-completions","context":1000000,"max_output":0,"input_modalities":["text"],"output_modalities":["text"],"input_price":0.15,"output_price":0.6,"cache_read_price":0.003,"apis":{}},
                {"id":"muse-ember-1.1-free","name":"Muse Free","canonical_id":"","limited_regions":true,"recommended_api":"responses","context":200000,"max_output":0,"input_modalities":["text"],"output_modalities":["text"],"input_price":0.0,"output_price":0.0,"cache_read_price":0.0,"apis":{"responses":"http://127.0.0.1:9/v1"}}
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

    async fn post_json_to(st: Arc<GatewayState>, uri: &str, body: &str) -> (StatusCode, Value) {
        let req = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = router(st).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn post_json(st: Arc<GatewayState>, body: &str) -> (StatusCode, Value) {
        post_json_to(st, "/v1/chat/completions", body).await
    }

    #[tokio::test]
    async fn models_lists_enabled_groups_and_models() {
        let mut cfg = GatewayConfig::default();
        cfg.enabled_models.push("deepseek-v4.1-flash".into());
        let (status, body) = get_json(state(cfg, cat()), "/v1/models", None).await;
        assert_eq!(status, StatusCode::OK);
        let ids: Vec<&str> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"group/free"));
        assert!(ids.contains(&"group/deepseek-flash"));
        assert!(ids.contains(&"deepseek-v4.1-flash"));
        // 没启用的直连模型不列
        assert!(!ids.contains(&"muse-ember-1.1-free"));

        let deepseek = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "group/deepseek-flash")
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
    async fn disabled_group_is_hidden_and_rejected() {
        let mut cfg = GatewayConfig::default();
        cfg.groups[0].enabled = false; // free
        let st = state(cfg, cat());
        let (_, body) = get_json(st.clone(), "/v1/models", None).await;
        let ids: Vec<&str> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(!ids.contains(&"group/free"));
        assert!(ids.contains(&"group/deepseek-flash"));

        let (status, body) =
            post_json(st, r#"{"model":"group/free","messages":[]}"#).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body["error"]["message"].as_str().unwrap().contains("停用"));
    }

    #[tokio::test]
    async fn config_hot_update_applies_immediately() {
        let st = state(GatewayConfig::default(), cat());
        let mut cfg = st.config.read().unwrap_or_else(|e| e.into_inner()).as_ref().clone();
        let g = cfg
            .groups
            .iter_mut()
            .find(|g| g.id == "deepseek-flash")
            .unwrap();
        g.members = vec!["muse-ember-1.1-free".into(), "deepseek-v4.1-flash".into()];
        cfg.enabled_models.push("muse-ember-1.1-free".into());
        assert!(st.update_config(cfg).unwrap().is_empty());

        let (status, body) = get_json(st, "/v1/models", None).await;
        assert_eq!(status, StatusCode::OK);
        let data = body["data"].as_array().unwrap();
        let group = data
            .iter()
            .find(|m| m["id"] == "group/deepseek-flash")
            .unwrap();
        assert_eq!(
            group["members"],
            json!(["muse-ember-1.1-free", "deepseek-v4.1-flash"])
        );
        assert!(data.iter().any(|m| m["id"] == "muse-ember-1.1-free"));
    }

    #[test]
    fn config_hot_update_keeps_restart_only_fields() {
        let cfg = GatewayConfig::default();
        let listen = cfg.listen.clone();
        let st = state(cfg, cat());
        let mut next = st.config.read().unwrap_or_else(|e| e.into_inner()).as_ref().clone();
        next.listen = "127.0.0.1:9999".into();
        next.enabled = false;

        let notes = st.update_config(next).unwrap();
        assert!(notes.iter().any(|n| n.contains("监听地址")));
        assert!(notes.iter().any(|n| n.contains("停用")));
        let runtime = st.config.read().unwrap_or_else(|e| e.into_inner());
        assert!(runtime.enabled);
        assert_eq!(runtime.listen, listen);
    }

    #[tokio::test]
    async fn unlisted_model_is_404_but_enabled_models_pass_the_gate() {
        let st = state(GatewayConfig::default(), cat());
        let body = r#"{"model":"deepseek-v4.1-flash","messages":[{"role":"user","content":"hi"}]}"#;
        let (status, out) = post_json(st.clone(), body).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(out["error"]["message"].as_str().unwrap().contains("未启用"));

        // 启用后能过门槛（上游不可达 → 502，而不是 404）
        let mut cfg = GatewayConfig::default();
        cfg.enabled_models.push("deepseek-v4.1-flash".into());
        let (status, _) = post_json(state(cfg, cat()), body).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn a_request_is_recorded_with_its_agent_and_final_model() {
        let mut cfg = GatewayConfig::default();
        cfg.enabled_models.push("deepseek-v4.1-flash".into());
        let st = state(cfg, cat());
        let req = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("content-type", "application/json")
            .header("user-agent", "pi/0.4.0")
            .header("x-opencode-session", "ses_a")
            .body(Body::from(
                r#"{"model":"deepseek-v4.1-flash","messages":[]}"#,
            ))
            .unwrap();
        let res = router(st.clone()).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::BAD_GATEWAY);

        let events = st.recent_routes();
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.agent, "pi");
        assert_eq!(e.agent_name, "Pi");
        assert_eq!(e.session, "ses_a");
        assert!(e.group.is_none());
        assert_eq!(e.final_model, "deepseek-v4.1-flash");
        assert_eq!(e.members, ["deepseek-v4.1-flash"]);
        assert_eq!(e.tries.len(), 1);
        assert_eq!(e.tries[0].member, "deepseek-v4.1-flash");
    }

    #[tokio::test]
    async fn models_expose_native_endpoints() {
        let mut cfg = GatewayConfig::default();
        cfg.enabled_models.push("deepseek-v4.1-flash".into());
        let st = state(cfg, cat());
        let (_, body) = get_json(st, "/v1/models", None).await;
        let find = |id: &str| {
            body["data"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(find("group/free")["native_endpoints"], json!(["/v1/responses"]));
        assert_eq!(
            find("deepseek-v4.1-flash")["native_endpoints"],
            json!(["/v1/chat/completions"])
        );
    }

    #[tokio::test]
    async fn endpoint_decides_which_group_members_are_eligible() {
        let st = state(GatewayConfig::default(), cat());
        // 免费组只有 muse 原生支持 responses；chat 入口下可经网关转换后命中 muse
        let (status, _body) =
            post_json_to(st.clone(), "/v1/chat/completions", r#"{"model":"group/free","messages":[{"role":"user","content":"hi"}]}"#)
                .await;
        // 不是 400（说明没被协议过滤掉）；上游 mock 不可达，所以是 502
        assert_eq!(status, StatusCode::BAD_GATEWAY);

        // 换到 responses 入口：muse 原生直通，上游不可达所以也是 502
        let (status, _) = post_json_to(st, "/v1/responses", r#"{"model":"group/free","input":"hi"}"#).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn direct_model_rejects_endpoint_it_does_not_speak() {
        let mut cfg = GatewayConfig::default();
        cfg.enabled_models.push("deepseek-v4.1-flash".into());
        let st = state(cfg, cat());
        let (status, _body) = post_json_to(
            st,
            "/v1/responses",
            r#"{"model":"deepseek-v4.1-flash","input":"hi"}"#,
        )
        .await;
        // deepseek 只有 chat 原生，但网关可把 responses 请求转换为 chat-completions
        assert_eq!(status, StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn responses_only_model_is_reachable_from_messages_via_hub() {
        // muse 只有 responses 原生：从 messages 入口进来要经 chat 中转两跳，
        // 不再是「入口不兼容」的 400；上游不可达所以是 502。
        let mut cfg = GatewayConfig::default();
        cfg.enabled_models.push("muse-ember-1.1-free".into());
        let st = state(cfg, cat());
        let (status, _) = post_json_to(
            st,
            "/v1/messages",
            r#"{"model":"muse-ember-1.1-free","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);

        // 组里同理：free 组只有 muse，从 messages 入口按组请求也应命中并走到上游。
        let st = state(GatewayConfig::default(), cat());
        let (status, _) = post_json_to(
            st,
            "/v1/messages",
            r#"{"model":"group/free","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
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
                r#"{"model":"group/deepseek-flash","messages":[{"role":"user","content":"hi"}]}"#,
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
