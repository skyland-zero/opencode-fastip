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
    /// TLS 握手耗时（毫秒，多轮中位数；展示用）。
    pub tls_ms: u32,
    /// HTTP 首字节耗时（从 TCP 开始计时，多轮中位数）。
    pub ttfb_ms: u32,
    /// 多轮 TTFB 的极差，越大说明线路越抖。
    pub jitter_ms: u32,
    /// 多轮 TTFB 的 EMA 平滑值。
    pub ema_ms: u32,
    /// Cloudflare 看到的客户端国家码（用来识别代理出口）。
    pub loc: Option<String>,
    /// Cloudflare 看到的客户端 IP（用来识别代理出口）。
    pub exit_ip: Option<String>,
    /// 参与聚合的有效样本数。
    pub samples: u8,
    /// 前 5 名 `/inference/go/v1/models` 的 TTFB 中位数（未测为 None）。
    pub api_ms: Option<u32>,
    /// 前 5 名免费模型 chat 的首字节（未测为 None）。
    pub chat_ms: Option<u32>,
}

impl Sample {
    /// 决策用的综合分数：平滑延迟 + 抖动惩罚。
    ///
    /// 只看均值会被「一半 60ms、一半 600ms」的线路骗到；把抖动折半计入，
    /// 稳定线路更容易胜出，也符合社区优选工具从 TCP 转向 HTTP TTFB + 抖动的结论。
    pub fn score_ms(&self) -> u32 {
        self.ema_ms.saturating_add(self.jitter_ms / 2)
    }

    /// 统一排序分：网络 / 上游 API / 模型端到端三层合一。
    ///
    /// - 网络层用 `score_ms`：EMA(TTFB) 已含 TCP+TLS+HTTP，抖动折半计入。
    /// - 上游层用 `/models`，模型层用免费模型 chat，都取 403 也照记的 TTFB。
    /// - 未进入前 5 名的候选没有后两层数据，用网络层同值填补，不额外惩罚。
    ///
    /// 权重：网络 30% / 上游 30% / 模型 40%（模型最接近用户体感）。
    pub fn rank_ms(&self) -> u32 {
        let net = self.score_ms();
        let api = self.api_ms.unwrap_or(net);
        let chat = self.chat_ms.unwrap_or(api);
        (net * 3 + api * 3 + chat * 4 + 5) / 10
    }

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

/// 多轮 TTFB 的极差（最大 - 最小），作为抖动指标。
pub fn jitter(values: &[u32]) -> u32 {
    let mut it = values.iter().copied();
    let Some(first) = it.next() else { return 0 };
    let (mut lo, mut hi) = (first, first);
    for v in it {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    hi - lo
}

/// 按时间顺序做 EMA 平滑；新样本权重 `alpha`，旧值权重 `1-alpha`。
///
/// 与中位数互补：中位数抗单点毛刺，EMA 让连续变慢也能被看见。
pub fn ema(values: &[u32], alpha: f64) -> u32 {
    let a = alpha.clamp(0.05, 0.95);
    let mut it = values.iter().copied();
    let Some(first) = it.next() else { return 0 };
    let mut e = first as f64;
    for v in it {
        e = a * v as f64 + (1.0 - a) * e;
    }
    e.round() as u32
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
            ttfb_ms: 243,
            jitter_ms: 24,
            ema_ms: 238,
            loc: loc.map(str::to_string),
            exit_ip: Some("219.159.159.146".into()),
            samples: 2,
            api_ms: None,
            chat_ms: None,
        }
    }

    #[test]
    fn rank_blends_network_api_and_chat() {
        let base = s(Some("CN"));
        assert_eq!(base.rank_ms(), base.score_ms());

        let mut with_api = base.clone();
        with_api.api_ms = Some(500);
        assert_eq!(with_api.rank_ms(), (base.score_ms() * 3 + 500 * 3 + 500 * 4 + 5) / 10);

        let mut with_chat = with_api.clone();
        with_chat.chat_ms = Some(800);
        assert_eq!(
            with_chat.rank_ms(),
            (base.score_ms() * 3 + 500 * 3 + 800 * 4 + 5) / 10
        );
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
    fn jitter_and_ema_summary() {
        // 一轮 1454ms 的毛刺被中位数挡住，但极差会暴露它。
        let values = [65, 66, 68, 70, 1454];
        assert_eq!(jitter(&values), 1389);
        assert_eq!(median(&values), Some(68));
        assert_eq!(ema(&values[..4], 0.4), 68);
        assert!(ema(&values, 0.4) > 200, "连续毛刺应拉高 EMA");
        assert_eq!(ema(&[], 0.4), 0);
    }

    #[test]
    fn score_penalizes_jitter() {
        let mut s = s(Some("CN"));
        assert_eq!(s.score_ms(), 250); // 238 + 24/2
        s.jitter_ms = 400;
        assert_eq!(s.score_ms(), 438);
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
