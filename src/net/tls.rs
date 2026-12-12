//! TLS 握手计时 + 最小 HTTP/1.1 请求。
//!
//! 这是精测阶段的核心：**socket 连的是钉住的 IP，SNI 与 Host 用的是真实域名**，
//! 等价于 `curl --resolve domain:443:ip`。这样既能指定落地节点，
//! 又能拿到证书校验通过的正常响应。

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use super::trace::{Trace, split_http_response};

/// 一次精测的结果（只带 trace 的专用形态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsProbe {
    /// TCP 建连耗时（毫秒）。
    pub connect_ms: u32,
    /// TLS 握手耗时（毫秒），从 TCP 建好开始算。
    pub tls_ms: u32,
    /// HTTP 首字节耗时（毫秒，从 TCP 开始计时）。
    pub ttfb_ms: u32,
    /// 整个请求耗时（毫秒）。
    pub total_ms: u32,
    /// HTTP 状态码。
    pub status: u16,
    /// 解析出的 trace。
    pub trace: Trace,
}

/// 一次通用 HTTP 精测的结果。
///
/// 与 [`TlsProbe`] 的区别是不要求响应里有 colo，API 探测只需要状态码和耗时。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpProbe {
    pub connect_ms: u32,
    pub tls_ms: u32,
    pub ttfb_ms: u32,
    pub total_ms: u32,
    pub status: u16,
    pub body: String,
}

/// 最小 HTTP/1.1 请求描述（GET trace 与带 key 的 POST 都走它）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpRequest {
    /// 最简单的 GET 请求。
    pub fn get(path: impl Into<String>) -> Self {
        Self {
            method: "GET".into(),
            path: path.into(),
            ..Default::default()
        }
    }

    /// 渲染成裸 HTTP/1.1 请求；有 body 时自动补 `Content-Length`。
    pub fn rendered(&self, host: &str) -> String {
        let mut s = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nAccept: */*\r\nConnection: close\r\n",
            self.method, self.path, host
        );
        for (k, v) in &self.headers {
            s.push_str(&format!("{k}: {v}\r\n"));
        }
        if !self.body.is_empty() {
            s.push_str(&format!("Content-Length: {}\r\n", self.body.as_bytes().len()));
        }
        s.push_str("\r\n");
        s.push_str(&self.body);
        s
    }
}

/// 精测失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    /// TCP 建连失败。
    Connect(String),
    /// 证书/域名配置问题（一般是代码 bug）。
    Tls(String),
    /// 握手或读写失败。
    Io(String),
    /// 响应不是合法 HTTP。
    BadResponse,
    /// 响应里没有 colo。
    NoColo,
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(e) => write!(f, "TCP 失败: {e}"),
            Self::Tls(e) => write!(f, "TLS 配置失败: {e}"),
            Self::Io(e) => write!(f, "IO 失败: {e}"),
            Self::BadResponse => write!(f, "响应不是合法 HTTP"),
            Self::NoColo => write!(f, "响应里没有 colo"),
        }
    }
}

impl std::error::Error for ProbeError {}

/// 共享的 TLS 配置（根证书只解析一次）。
///
/// 以前每次精测/API 探测都重建一次 `RootCertStore`（要解析 140 多张 webpki
/// 根证书），既费 CPU 又留下瞬时分配。配置本身是只读且线程安全的，
/// 全局缓存一份、按需 `Arc::clone` 即可。
static CLIENT_CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();

pub fn client_config() -> Arc<ClientConfig> {
    CLIENT_CONFIG
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            Arc::new(
                ClientConfig::builder()
                    .with_root_certificates(roots)
                    .with_no_client_auth(),
            )
        })
        .clone()
}

/// 连 `ip:443`，用 `sni` 做 SNI/Host/证书校验，发一条通用 HTTP 请求。
///
/// 等价于 `curl --resolve sni:443:ip`，但每个阶段单独计时。
pub fn request(
    ip: Ipv4Addr,
    sni: &str,
    req: &HttpRequest,
    cfg: &Arc<ClientConfig>,
    timeout: Duration,
) -> Result<HttpProbe, ProbeError> {
    let t_start = Instant::now();

    // ① 先校验 SNI（早失败，不必先建 TCP）
    let server_name =
        ServerName::try_from(sni.to_string()).map_err(|e| ProbeError::Tls(e.to_string()))?;

    // ② TCP
    let addr = SocketAddr::from((ip, 443));
    let sock = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| ProbeError::Connect(e.to_string()))?;
    let connect_ms = t_start.elapsed().as_millis() as u32;
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));

    // ③ TLS 握手（自己驱动，才能单独计时）
    let mut conn = ClientConnection::new(cfg.clone(), server_name)
        .map_err(|e| ProbeError::Tls(e.to_string()))?;
    let mut sock = sock;
    let t_tls = Instant::now();
    while conn.is_handshaking() {
        // 总预算：单次读写超时管不住「细水长流」式的慢速拖延，整轮探测要能收尾。
        if t_start.elapsed() > timeout {
            return Err(ProbeError::Io(format!("握手超时（>{}ms）", timeout.as_millis())));
        }
        conn.complete_io(&mut sock)
            .map_err(|e| ProbeError::Io(format!("握手: {e}")))?;
    }
    let tls_ms = t_tls.elapsed().as_millis() as u32;

    // ④ HTTP
    let mut stream = StreamOwned::new(conn, sock);
    stream
        .write_all(req.rendered(sni).as_bytes())
        .map_err(|e| ProbeError::Io(format!("写请求: {e}")))?;
    stream
        .flush()
        .map_err(|e| ProbeError::Io(format!("flush: {e}")))?;

    let mut raw = Vec::with_capacity(1024);
    let mut buf = [0u8; 1024];
    // 用 Option 而不是 0 哨兵：本地代理下首字节可能落在同一毫秒，0 会被误当未开始。
    let mut ttfb_ms: Option<u32> = None;
    loop {
        if t_start.elapsed() > timeout {
            return Err(ProbeError::Io(format!(
                "响应超时（>{}ms，未开始计 TTFB/读到一半）",
                timeout.as_millis()
            )));
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if ttfb_ms.is_none() && n > 0 {
                    ttfb_ms = Some(t_start.elapsed().as_millis() as u32);
                }
                raw.extend_from_slice(&buf[..n]);
                // trace 很小，够用就停；API 响应拿到首块也能读状态码
                if raw.len() >= 4096 {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ProbeError::Io(format!("读响应: {e}"))),
        }
    }
    let ttfb_ms = ttfb_ms.unwrap_or(0);

    let total_ms = t_start.elapsed().as_millis() as u32;
    let text = String::from_utf8_lossy(&raw);
    let (status, body) = split_http_response(&text).ok_or(ProbeError::BadResponse)?;

    Ok(HttpProbe {
        connect_ms,
        tls_ms,
        ttfb_ms,
        total_ms,
        status,
        body: body.to_string(),
    })
}

/// 连 `ip:443` 请求 `/cdn-cgi/trace`，并解析出 colo。
pub fn probe(
    ip: Ipv4Addr,
    sni: &str,
    path: &str,
    cfg: &Arc<ClientConfig>,
    timeout: Duration,
) -> Result<TlsProbe, ProbeError> {
    let r = request(ip, sni, &HttpRequest::get(path), cfg, timeout)?;
    let trace = Trace::parse(&r.body);
    if !trace.is_valid() {
        return Err(ProbeError::NoColo);
    }

    Ok(TlsProbe {
        connect_ms: r.connect_ms,
        tls_ms: r.tls_ms,
        ttfb_ms: r.ttfb_ms,
        total_ms: r.total_ms,
        status: r.status,
        trace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_config_builds() {
        // 能建起来就说明根证书与加密后端都就位
        let cfg = client_config();
        assert!(cfg.alpn_protocols.is_empty());
    }

    #[test]
    fn post_request_adds_auth_and_content_length() {
        let req = HttpRequest {
            method: "POST".into(),
            path: "/inference/go/openai/v1/chat/completions".into(),
            headers: vec![
                ("Authorization".into(), "Bearer k".into()),
                ("x-opencode-session".into(), "ses_1".into()),
            ],
            body: "{\"a\":1}".into(),
        };
        let raw = req.rendered("opencode.ai");
        assert!(raw.starts_with(
            "POST /inference/go/openai/v1/chat/completions HTTP/1.1\r\nHost: opencode.ai\r\n"
        ));
        assert!(raw.contains("Authorization: Bearer k\r\n"));
        assert!(raw.contains("x-opencode-session: ses_1\r\n"));
        assert!(raw.contains("Content-Length: 7\r\n\r\n{\"a\":1}"));
    }

    #[test]
    fn rejects_invalid_sni() {
        let cfg = client_config();
        let r = probe(
            Ipv4Addr::LOCALHOST,
            "not a domain",
            "/cdn-cgi/trace",
            &cfg,
            Duration::from_millis(100),
        );
        assert!(matches!(r, Err(ProbeError::Tls(_))), "得到 {r:?}");
    }

    #[test]
    fn connect_failure_is_reported() {
        let cfg = client_config();
        // 1 端口，本机几乎肯定没有监听
        let r = probe(
            Ipv4Addr::LOCALHOST,
            "opencode.ai",
            "/cdn-cgi/trace",
            &cfg,
            Duration::from_millis(300),
        );
        assert!(matches!(r, Err(ProbeError::Connect(_))), "得到 {r:?}");
    }
}
