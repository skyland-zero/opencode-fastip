//! TLS 握手计时 + 最小 HTTP/1.1 请求。
//!
//! 这是精测阶段的核心：**socket 连的是钉住的 IP，SNI 与 Host 用的是真实域名**，
//! 等价于 `curl --resolve domain:443:ip`。这样既能指定落地节点，
//! 又能拿到证书校验通过的正常响应。

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use super::trace::{Trace, split_http_response};

/// 一次精测的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsProbe {
    /// TCP 建连耗时（毫秒）。
    pub connect_ms: u32,
    /// TLS 握手耗时（毫秒），从 TCP 建好开始算。
    pub tls_ms: u32,
    /// 整个请求耗时（毫秒）。
    pub total_ms: u32,
    /// HTTP 状态码。
    pub status: u16,
    /// 解析出的 trace。
    pub trace: Trace,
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

/// 共享的 TLS 配置（根证书只建一次）。
pub fn client_config() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(cfg)
}

/// 连 `ip:443`，用 `sni` 做 SNI/Host，请求 `/cdn-cgi/trace`。
pub fn probe(
    ip: Ipv4Addr,
    sni: &str,
    path: &str,
    cfg: &Arc<ClientConfig>,
    timeout: Duration,
) -> Result<TlsProbe, ProbeError> {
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
        conn.complete_io(&mut sock)
            .map_err(|e| ProbeError::Io(format!("握手: {e}")))?;
    }
    let tls_ms = t_tls.elapsed().as_millis() as u32;

    // ④ HTTP
    let mut stream = StreamOwned::new(conn, sock);
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {sni}\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| ProbeError::Io(format!("写请求: {e}")))?;
    stream
        .flush()
        .map_err(|e| ProbeError::Io(format!("flush: {e}")))?;

    let mut raw = Vec::with_capacity(1024);
    let mut buf = [0u8; 1024];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                // trace 很小，够用就停，避免等 close
                if raw.len() >= 4096 {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ProbeError::Io(format!("读响应: {e}"))),
        }
    }

    let total_ms = t_start.elapsed().as_millis() as u32;
    let text = String::from_utf8_lossy(&raw);
    let (status, body) = split_http_response(&text).ok_or(ProbeError::BadResponse)?;
    let trace = Trace::parse(body);
    if !trace.is_valid() {
        return Err(ProbeError::NoColo);
    }

    Ok(TlsProbe {
        connect_ms,
        tls_ms,
        total_ms,
        status,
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
