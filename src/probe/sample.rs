//! 单个候选的探测样本。

/// 一个候选 IP 的一次测量结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// IP 字面量。
    pub ip: String,
    /// 落地机房（`SIN` / `NRT` / `LAX` …）。
    pub colo: String,
    /// TCP 建连耗时（毫秒）。
    pub tcp_ms: u32,
    /// TLS 握手耗时（毫秒）。**排序主键。**
    pub tls_ms: u32,
    /// Cloudflare 看到的客户端国家码（用来识别代理出口）。
    pub loc: Option<String>,
    /// Cloudflare 看到的客户端 IP（用来识别代理出口）。
    pub exit_ip: Option<String>,
    /// 参与聚合的有效样本数。
    pub samples: u8,
}

impl Sample {
    /// 是否经过代理/VPN（出口不是中国大陆）。
    ///
    /// 这是**提示性**判断：开着代理时 hosts 优选基本没有意义，
    /// 因为流量走的是隧道出口的 PoP。
    pub fn looks_proxied(&self) -> bool {
        self.loc
            .as_deref()
            .is_some_and(|l| !l.eq_ignore_ascii_case("CN"))
    }

    /// 出口 IP 与机房的可读描述。
    pub fn exit_summary(&self) -> String {
        match (&self.exit_ip, &self.loc) {
            (Some(ip), Some(loc)) => format!("{ip} ({loc})"),
            (Some(ip), None) => ip.clone(),
            (None, Some(loc)) => loc.clone(),
            _ => "未知".to_string(),
        }
    }
}

/// 多轮测量的中位数（抗瞬时抖动）。
///
/// 实测见过同一 IP 在 65 ms 与 1454 ms 之间跳（运营商拥塞），
/// 单次结果不能直接参与决策。
pub fn median(values: &[u32]) -> Option<u32> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_unstable();
    let mid = v.len() / 2;
    Some(if v.len() % 2 == 0 {
        (v[mid - 1] + v[mid]) / 2
    } else {
        v[mid]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(loc: Option<&str>) -> Sample {
        Sample {
            ip: "104.18.32.1".into(),
            colo: "SIN".into(),
            tcp_ms: 66,
            tls_ms: 148,
            loc: loc.map(str::to_string),
            exit_ip: Some("219.159.159.146".into()),
            samples: 2,
        }
    }

    #[test]
    fn median_odd_and_even() {
        assert_eq!(median(&[3]), Some(3));
        assert_eq!(median(&[3, 1, 2]), Some(2));
        assert_eq!(median(&[1, 2, 3, 4]), Some(2));
        assert_eq!(median(&[65, 1454]), Some(759));
        assert_eq!(median(&[]), None);
    }

    #[test]
    fn median_resists_outlier() {
        // 5 次里有一次 1454 ms 的毛刺，中位数不受影响
        assert_eq!(median(&[65, 66, 68, 70, 1454]), Some(68));
    }

    #[test]
    fn detects_proxy_by_country() {
        assert!(!s(Some("CN")).looks_proxied());
        assert!(s(Some("JP")).looks_proxied());
        assert!(s(Some("US")).looks_proxied());
        // 没有 loc 时不做判断
        assert!(!s(None).looks_proxied());
    }

    #[test]
    fn exit_summary_formats() {
        assert_eq!(s(Some("CN")).exit_summary(), "219.159.159.146 (CN)");
    }
}
