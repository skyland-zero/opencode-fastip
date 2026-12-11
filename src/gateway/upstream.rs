//! 上游客户端：直连与走代理两个 reqwest client，以及请求转发。
//!
//! TLS 与项目其余部分一致：rustls + ring + webpki-roots（不引 aws-lc-rs）。

use std::sync::OnceLock;
use std::time::Duration;

use reqwest::Client;
use serde_json::Value;

use crate::gateway::catalog::{protocol_path, Catalog, ModelEntry};
use crate::gateway::config::ProxyConfig;

/// 上游错误。
#[derive(Debug)]
pub enum UpstreamError {
    /// 网络/HTTP 层错误。
    Http(reqwest::Error),
    /// 上游返回了错误状态，带已读到的正文（截断）。
    Status(u16, String),
    /// 没有配置上游 key。
    NoKey,
}

impl std::fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(e) => write!(f, "上游请求失败: {e}"),
            Self::Status(code, body) => write!(f, "上游返回 {code}: {body}"),
            Self::NoKey => f.write_str("未配置 upstream_key（gateway.json）"),
        }
    }
}

impl std::error::Error for UpstreamError {}

impl From<reqwest::Error> for UpstreamError {
    fn from(e: reqwest::Error) -> Self {
        Self::Http(e)
    }
}

/// 一个上游入口（OpenCode Go）。
#[derive(Clone)]
pub struct Upstream {
    /// OpenAI 兼容入口，如 `https://opencode.ai/inference/go/v1`。
    pub base: String,
    /// 订阅 key。
    pub key: String,
    /// 直连。
    pub direct: Client,
    /// 走代理（没配代理时为 `None`）。
    pub proxied: Option<Client>,
}

impl Upstream {
    pub fn new(
        base: &str,
        key: &str,
        proxy: &ProxyConfig,
        timeout: Duration,
    ) -> Result<Self, UpstreamError> {
        let tls = tls_config();
        let make = |proxy: Option<&ProxyConfig>| -> Result<Client, reqwest::Error> {
            let mut b = Client::builder()
                .user_agent(concat!("opencode-fastip-gateway/", env!("CARGO_PKG_VERSION")))
                .timeout(timeout)
                .connect_timeout(Duration::from_secs(15))
                .use_preconfigured_tls(tls.clone());
            if let Some(p) = proxy.filter(|p| p.available()) {
                let mut pr = reqwest::Proxy::all(p.url.trim())?;
                if !p.username.is_empty() {
                    // 标准代理写 Proxy-Authorization；SOCKS5 用同一组凭据认证。
                    pr = pr.basic_auth(p.username.as_str(), p.password.as_str());
                }
                b = b.proxy(pr);
            }
            b.build()
        };
        let direct = make(None)?;
        let proxied = proxy.available().then(|| make(Some(proxy))).transpose()?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            key: key.trim().to_string(),
            direct,
            proxied,
        })
    }

    fn client(&self, proxy: bool) -> &Client {
        if proxy {
            self.proxied.as_ref().unwrap_or(&self.direct)
        } else {
            &self.direct
        }
    }

    pub(super) fn authed(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        rb.bearer_auth(&self.key)
    }

    /// 拉取模型目录（直连；模型列表只来自 opencode.ai 本身）。
    pub async fn fetch_catalog(&self) -> Result<Catalog, UpstreamError> {
        if self.key.is_empty() {
            return Err(UpstreamError::NoKey);
        }
        let url = format!("{}/models", self.base);
        let resp = self.authed(self.direct.get(&url)).send().await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(UpstreamError::Status(
                status.as_u16(),
                truncate(&body, 400),
            ));
        }
        let body: Value = resp.json().await?;
        Ok(Catalog::parse(&body))
    }

    /// 转发一次请求。
    ///
    /// `entry` 是目录里的信息（可能没有），`protocol` 是选定的协议
    /// （`chat-completions` / `responses` / `messages`），决定上游 base_url 与路径。
    /// `session` 会作为 `x-opencode-session` 带上（上游要求）。
    /// 返回上游的原始响应（含流式正文）。
    pub async fn chat(
        &self,
        body: &Value,
        entry: Option<&ModelEntry>,
        protocol: &str,
        proxy: bool,
        session: &str,
    ) -> Result<reqwest::Response, UpstreamError> {
        if self.key.is_empty() {
            return Err(UpstreamError::NoKey);
        }
        let base = entry
            .map(|e| e.api_base(protocol, &self.base))
            .unwrap_or_else(|| self.base.clone());
        let url = format!(
            "{}/{}",
            base.trim_end_matches('/'),
            protocol_path(protocol)
        );
        let resp = self
            .authed(self.client(proxy).post(&url))
            .header("x-opencode-session", session)
            .header("accept-encoding", "identity")
            .json(body)
            .send()
            .await?;
        Ok(resp)
    }
}

/// rustls 配置：与项目其余部分一致（ring + webpki 根证书）。
///
/// 额度刷新每 60 秒会重建一次 `Upstream`，配置热更新也会；根证书只解析一次，
/// 取用时 `clone` 是浅拷贝（内部多为 Arc），成本很低。
static TLS_CONFIG: OnceLock<rustls::ClientConfig> = OnceLock::new();

fn tls_config() -> rustls::ClientConfig {
    TLS_CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth()
        })
        .clone()
}

/// 正文截断（日志与错误信息用）。
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// 这个状态码要不要换下一个成员再试。
pub fn retryable(status: u16) -> bool {
    status == 429 || status == 403 || (500..=599).contains(&status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_covers_rate_limit_region_and_server_errors() {
        assert!(retryable(429));
        assert!(retryable(403));
        assert!(retryable(500));
        assert!(retryable(529));
        assert!(!retryable(400));
        assert!(!retryable(401));
        assert!(!retryable(200));
    }

    #[test]
    fn truncate_is_char_safe() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("中文模型名字", 3), "中文模…");
    }

    #[test]
    fn upstream_needs_no_proxy_by_default() {
        let u = Upstream::new(
            "http://x/v1",
            "k",
            &ProxyConfig::default(),
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(u.proxied.is_none());
    }

    #[test]
    fn upstream_builds_a_proxy_client_when_given_one() {
        let u = Upstream::new(
            "http://x/v1",
            "k",
            &ProxyConfig {
                url: "http://127.0.0.1:7890".into(),
                ..Default::default()
            },
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(u.proxied.is_some());
    }

    #[test]
    fn upstream_builds_socks_clients_with_credentials() {
        for scheme in ["socks5", "socks5h"] {
            let u = Upstream::new(
                "http://x/v1",
                "k",
                &ProxyConfig {
                    url: format!("{scheme}://127.0.0.1:1080"),
                    username: "user".into(),
                    password: "secret".into(),
                    ..Default::default()
                },
                Duration::from_secs(1),
            )
            .unwrap();
            assert!(u.proxied.is_some(), "{scheme} 应能建客户端");
        }
    }

    #[test]
    fn bad_proxy_url_is_an_error() {
        assert!(
            Upstream::new(
                "http://x/v1",
                "k",
                &ProxyConfig {
                    url: "not a url".into(),
                    ..Default::default()
                },
                Duration::from_secs(1),
            )
            .is_err()
        );
    }
}
