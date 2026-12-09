//! `/cdn-cgi/trace` 的解析。
//!
//! Cloudflare 返回的是 `key=value` 每行一条，例如：
//!
//! ```text
//! fl=965f61
//! h=opencode.ai
//! ip=219.159.159.146
//! ts=1796799636.000
//! visit_scheme=https
//! uag=curl/8.22.0
//! colo=SIN
//! sliver=050-tier1
//! http=http/1.1
//! loc=CN
//! tls=TLSv1.3
//! sni=plaintext
//! warp=off
//! gateway=off
//! rbi=off
//! kex=X25519
//! ```

/// 解析后的 trace。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trace {
    /// 落地机房三字码，如 `SIN`。**这是选机房的关键字段。**
    pub colo: Option<String>,
    /// Cloudflare 看到的客户端 IP。
    pub ip: Option<String>,
    /// 客户端国家码，如 `CN`。
    pub loc: Option<String>,
    /// 请求的 host。
    pub host: Option<String>,
    /// TLS 版本，如 `TLSv1.3`。
    pub tls: Option<String>,
    /// 是否经过 WARP。
    pub warp: Option<String>,
}

impl Trace {
    /// 解析整个响应体。
    pub fn parse(body: &str) -> Self {
        let mut t = Self::default();
        for line in body.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            if v.is_empty() {
                continue;
            }
            match k {
                "colo" => t.colo = Some(v.to_ascii_uppercase()),
                "ip" => t.ip = Some(v.to_string()),
                "loc" => t.loc = Some(v.to_ascii_uppercase()),
                "h" => t.host = Some(v.to_string()),
                "tls" => t.tls = Some(v.to_string()),
                "warp" => t.warp = Some(v.to_string()),
                _ => {}
            }
        }
        t
    }

    /// 是否拿到了机房（判断这次精测有没有意义）。
    pub fn is_valid(&self) -> bool {
        self.colo.as_deref().is_some_and(|c| c.len() == 3)
    }
}

/// 从完整的 HTTP 响应里切出状态码与正文。
///
/// 只处理 `HTTP/1.1 200 OK` 这种单响应；不处理分块编码之外的花样。
pub fn split_http_response(raw: &str) -> Option<(u16, &str)> {
    let (head, body) = raw.split_once("\r\n\r\n")?;
    let status_line = head.lines().next()?;
    let mut it = status_line.split_whitespace();
    let _version = it.next()?;
    let code: u16 = it.next()?.parse().ok()?;
    Some((code, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "fl=965f61\n\
h=opencode.ai\n\
ip=219.159.159.146\n\
ts=1796799636.000\n\
visit_scheme=https\n\
uag=curl/8.22.0\n\
colo=SIN\n\
sliver=050-tier1\n\
http=http/1.1\n\
loc=CN\n\
tls=TLSv1.3\n\
sni=plaintext\n\
warp=off\n\
gateway=off\n\
rbi=off\n\
kex=X25519\n";

    #[test]
    fn parses_real_trace() {
        let t = Trace::parse(SAMPLE);
        assert_eq!(t.colo.as_deref(), Some("SIN"));
        assert_eq!(t.loc.as_deref(), Some("CN"));
        assert_eq!(t.host.as_deref(), Some("opencode.ai"));
        assert_eq!(t.tls.as_deref(), Some("TLSv1.3"));
        assert!(t.is_valid());
    }

    #[test]
    fn parses_lax_colo() {
        let t = Trace::parse("colo=LAX\n");
        assert_eq!(t.colo.as_deref(), Some("LAX"));
    }

    #[test]
    fn uppercases_colo() {
        let t = Trace::parse("colo=sin\n");
        assert_eq!(t.colo.as_deref(), Some("SIN"));
    }

    #[test]
    fn missing_colo_is_invalid() {
        let t = Trace::parse("loc=CN\nip=1.2.3.4\n");
        assert!(!t.is_valid());
        assert_eq!(t.colo, None);
    }

    #[test]
    fn tolerates_crlf_and_noise() {
        let t = Trace::parse("colo=SIN\r\n\r\nsome html noise\r\nloc=CN\r\n");
        assert_eq!(t.colo.as_deref(), Some("SIN"));
        assert_eq!(t.loc.as_deref(), Some("CN"));
    }

    #[test]
    fn splits_http_response() {
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\ncolo=SIN\nloc=CN\n";
        let (code, body) = split_http_response(raw).unwrap();
        assert_eq!(code, 200);
        assert!(body.starts_with("colo=SIN"));
    }

    #[test]
    fn rejects_malformed_response() {
        assert!(split_http_response("garbage").is_none());
        assert!(split_http_response("HTTP/1.1 abc OK\r\n\r\n").is_none());
    }
}
