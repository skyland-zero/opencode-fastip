//! 决策器：从候选池里决定"要不要换 IP、换成哪个"。

pub mod rules;

use crate::config::Config;
use crate::probe::Sample;

/// 决策结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// 应该应用这个样本。
    Apply {
        sample: Sample,
        /// 为什么换（写日志用）。
        reason: Reason,
    },
    /// 保持现状。
    Keep(KeepReason),
}

impl Decision {
    pub fn is_apply(&self) -> bool {
        matches!(self, Self::Apply { .. })
    }

    /// 给日志页用的一句话。
    pub fn summary(&self) -> String {
        match self {
            Self::Apply { sample, reason } => {
                format!("切换到 {} ({}) — {}", sample.ip, sample.colo, reason.text())
            }
            Self::Keep(r) => format!("保持现状 — {}", r.text()),
        }
    }
}

/// 换的理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// 当前没有生效的绑定。
    NoCurrent,
    /// 当前机房已不在允许集合里。
    ColoNotAllowed,
    /// 明显更优（比例与绝对毫秒都过门槛）。
    SignificantlyBetter,
    /// 当前值劣化到阈值以上。
    Degraded,
}

impl Reason {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoCurrent => "还没有生效的绑定",
            Self::ColoNotAllowed => "当前机房不在允许列表",
            Self::SignificantlyBetter => "明显更优",
            Self::Degraded => "当前劣化",
        }
    }
}

/// 不换的理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    /// 没有任何合格候选。
    NoCandidate,
    /// 最好的候选优势不够明显。
    NotSignificant,
    /// 距离上次写入太近，节流中。
    Throttled,
    /// 当前生效的 IP 已经就是最优。
    AlreadyBest,
}

impl KeepReason {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoCandidate => "没有合格候选",
            Self::NotSignificant => "优势不够明显",
            Self::Throttled => "距上次切换太近",
            Self::AlreadyBest => "当前已是最优",
        }
    }
}

/// 当前生效的绑定（决策的输入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    pub ip: String,
    pub colo: String,
    pub tls_ms: u32,
    /// 距离上次实际写入过了多久。
    pub since_last_apply: std::time::Duration,
    /// 连续判定劣化的次数。
    pub consecutive_bad: u32,
}

/// 决策入口。
///
/// `pool` 是本轮合格候选（已按任意顺序传入，这里会重新排序）。
pub fn decide(current: Option<&Current>, pool: &[Sample], cfg: &Config) -> Decision {
    // ① 过滤：机房允许 + 延迟上限
    let allowed: Vec<&Sample> = pool
        .iter()
        .filter(|s| rules::colo_allowed(&s.colo, &cfg.colos))
        .filter(|s| s.tls_ms <= cfg.max_tls_ms)
        .collect();

    if allowed.is_empty() {
        return Decision::Keep(KeepReason::NoCandidate);
    }

    // ② 排序：机房优先级 → TLS 延迟
    let best = allowed
        .iter()
        .min_by_key(|s| (rules::colo_rank(&s.colo, &cfg.colos), s.tls_ms))
        .copied()
        .cloned()
        .expect("allowed 非空");

    let Some(cur) = current else {
        return Decision::Apply {
            sample: best,
            reason: Reason::NoCurrent,
        };
    };

    // ③ 节流：刚写过就别再写
    if cur.since_last_apply < cfg.min_switch_interval() {
        // 但"当前机房不被允许"是配置变更，应当立刻生效
        if rules::colo_allowed(&cur.colo, &cfg.colos) {
            return Decision::Keep(KeepReason::Throttled);
        }
    }

    // ③b 当前绑定的机房/延迟未知（刚启动，hosts 里只有 IP）：
    // 没有可比对象，直接对齐到最优；已经是最优就别白写一次。
    if cur.colo.is_empty() || cur.tls_ms == 0 {
        if cur.ip == best.ip {
            return Decision::Keep(KeepReason::AlreadyBest);
        }
        return Decision::Apply {
            sample: best,
            reason: Reason::NoCurrent,
        };
    }

    // ③c 已经是最优的那个 IP
    if cur.ip == best.ip {
        return Decision::Keep(KeepReason::AlreadyBest);
    }

    // ④ 当前机房不在允许集合 → 直接换
    if !rules::colo_allowed(&cur.colo, &cfg.colos) {
        return Decision::Apply {
            sample: best,
            reason: Reason::ColoNotAllowed,
        };
    }

    // ⑤ 明显更优才换
    if rules::is_significantly_better(cur.tls_ms, best.tls_ms, cfg.switch_ratio, cfg.switch_min_ms)
    {
        return Decision::Apply {
            sample: best,
            reason: Reason::SignificantlyBetter,
        };
    }

    // ⑥ 当前劣化到阈值以上，且连续多次
    if cur.tls_ms > cfg.degrade_ms && cur.consecutive_bad >= cfg.consecutive_bad {
        return Decision::Apply {
            sample: best,
            reason: Reason::Degraded,
        };
    }

    Decision::Keep(KeepReason::NotSignificant)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn sample(ip: &str, colo: &str, tls: u32) -> Sample {
        Sample {
            ip: ip.into(),
            colo: colo.into(),
            tcp_ms: tls / 2,
            tls_ms: tls,
            loc: Some("CN".into()),
            exit_ip: None,
            samples: 2,
        }
    }

    fn current(ip: &str, colo: &str, tls: u32) -> Current {
        Current {
            ip: ip.into(),
            colo: colo.into(),
            tls_ms: tls,
            since_last_apply: Duration::from_secs(3600),
            consecutive_bad: 0,
        }
    }

    fn cfg() -> Config {
        Config::default()
    }

    #[test]
    fn no_current_applies_best() {
        let pool = vec![sample("a", "SIN", 200), sample("b", "SIN", 150)];
        let d = decide(None, &pool, &cfg());
        assert!(d.is_apply());
        match d {
            Decision::Apply { sample, reason } => {
                assert_eq!(sample.ip, "b");
                assert_eq!(reason, Reason::NoCurrent);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn empty_pool_keeps() {
        let d = decide(Some(&current("a", "SIN", 150)), &[], &cfg());
        assert_eq!(d, Decision::Keep(KeepReason::NoCandidate));
    }

    #[test]
    fn respects_colo_priority_over_latency() {
        // NRT 延迟更低，但 SIN 优先级更高
        let pool = vec![sample("nrt", "NRT", 80), sample("sin", "SIN", 200)];
        let d = decide(None, &pool, &cfg());
        match d {
            Decision::Apply { sample, .. } => assert_eq!(sample.colo, "SIN"),
            _ => panic!("应选择 SIN"),
        }
    }

    #[test]
    fn ignores_disallowed_colos() {
        let pool = vec![sample("lax", "LAX", 50)];
        let d = decide(None, &pool, &cfg());
        assert_eq!(d, Decision::Keep(KeepReason::NoCandidate));
    }

    #[test]
    fn ignores_slow_candidates() {
        let pool = vec![sample("sin", "SIN", 900)]; // 超过 max_tls_ms 400
        let d = decide(None, &pool, &cfg());
        assert_eq!(d, Decision::Keep(KeepReason::NoCandidate));
    }

    #[test]
    fn switches_when_significantly_better() {
        // 当前 200 → 最好 150：差 25%，且 ≥12ms
        let pool = vec![sample("b", "SIN", 150)];
        let d = decide(Some(&current("a", "SIN", 200)), &pool, &cfg());
        assert!(d.is_apply());
        match d {
            Decision::Apply { reason, .. } => assert_eq!(reason, Reason::SignificantlyBetter),
            _ => unreachable!(),
        }
    }

    #[test]
    fn does_not_switch_on_marginal_gain() {
        // 200 → 190：差 5%，不够
        let pool = vec![sample("b", "SIN", 190)];
        let d = decide(Some(&current("a", "SIN", 200)), &pool, &cfg());
        assert_eq!(d, Decision::Keep(KeepReason::NotSignificant));
    }

    #[test]
    fn requires_absolute_margin_too() {
        // 20 → 17：比例 15% 够了，但只差 3ms，不到 12ms
        let pool = vec![sample("b", "SIN", 17)];
        let d = decide(Some(&current("a", "SIN", 20)), &pool, &cfg());
        assert_eq!(d, Decision::Keep(KeepReason::NotSignificant));
    }

    #[test]
    fn throttles_right_after_apply() {
        let mut cur = current("a", "SIN", 200);
        cur.since_last_apply = Duration::from_secs(60); // 1 分钟前刚写过
        let pool = vec![sample("b", "SIN", 100)];
        let d = decide(Some(&cur), &pool, &cfg());
        assert_eq!(d, Decision::Keep(KeepReason::Throttled));
    }

    #[test]
    fn throttle_does_not_block_colo_change() {
        // 用户把 SIN 从允许列表删掉了，即使刚写过也要立刻生效
        let mut c = cfg();
        c.colos = vec!["NRT".into()];
        let mut cur = current("a", "SIN", 200);
        cur.since_last_apply = Duration::from_secs(10);
        let pool = vec![sample("b", "NRT", 300)];
        let d = decide(Some(&cur), &pool, &c);
        match d {
            Decision::Apply { sample, reason } => {
                assert_eq!(sample.colo, "NRT");
                assert_eq!(reason, Reason::ColoNotAllowed);
            }
            _ => panic!("应立刻切换"),
        }
    }

    /// 劣化分支的现实场景：所有候选都慢（超过默认 max_tls_ms），
    /// 当前更慢，而且两者差距不够“显著”。需要放宽 max_tls_ms 才能构造。
    fn slow_cfg() -> Config {
        let mut c = Config::default();
        c.max_tls_ms = 2000;
        c.degrade_ms = 800;
        c
    }

    #[test]
    fn switches_on_sustained_degradation() {
        let mut cur = current("a", "SIN", 900); // 超过 degrade_ms
        cur.consecutive_bad = 2;
        let pool = vec![sample("b", "SIN", 880)]; // 优势不明显
        let d = decide(Some(&cur), &pool, &slow_cfg());
        match d {
            Decision::Apply { reason, .. } => assert_eq!(reason, Reason::Degraded),
            other => panic!("劣化应触发切换，得到 {other:?}"),
        }
    }

    #[test]
    fn degradation_needs_consecutive_count() {
        let mut cur = current("a", "SIN", 900);
        cur.consecutive_bad = 1; // 只有一次
        let pool = vec![sample("b", "SIN", 880)];
        let d = decide(Some(&cur), &pool, &slow_cfg());
        assert_eq!(d, Decision::Keep(KeepReason::NotSignificant));
    }

    #[test]
    fn slow_candidates_are_filtered_by_default_config() {
        // 默认 max_tls_ms=400：候选 880 被过滤，当前 900 也不动
        let cur = current("a", "SIN", 900);
        let pool = vec![sample("b", "SIN", 880)];
        let d = decide(Some(&cur), &pool, &cfg());
        assert_eq!(d, Decision::Keep(KeepReason::NoCandidate));
    }

    #[test]
    fn summary_is_human_readable() {
        let pool = vec![sample("b", "SIN", 150)];
        let d = decide(Some(&current("a", "SIN", 300)), &pool, &cfg());
        assert!(d.summary().contains("切换到 b"));
        assert!(d.summary().contains("明显更优"));
    }
}
