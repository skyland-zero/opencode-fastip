//! 决策用的纯函数。全部可单测，不碰网络、不碰文件。

/// 该机房是否在允许列表里。空列表表示不限。
pub fn colo_allowed(colo: &str, allowed: &[String]) -> bool {
    allowed.is_empty() || allowed.iter().any(|c| c.eq_ignore_ascii_case(colo))
}

/// 机房的优先级（越小越优先）。不在列表里的排最后。
pub fn colo_rank(colo: &str, priority: &[String]) -> usize {
    priority
        .iter()
        .position(|c| c.eq_ignore_ascii_case(colo))
        .unwrap_or(usize::MAX)
}

/// 新候选是否"显著更优"。
///
/// 两个条件都要满足：
/// - 比例：`(cur - new) / cur >= ratio`
/// - 绝对：`cur - new >= min_ms`
///
/// 双门槛的理由：低延迟区间（20ms → 17ms）比例够但收益微乎其微，
/// 不值得为此重写 hosts；高延迟区间（320ms → 300ms）比例才 6%，但省了 20ms 也算数。
pub fn is_significantly_better(cur_ms: u32, new_ms: u32, ratio: f64, min_ms: u32) -> bool {
    // 当前值未知（0）时无法判断"更优"，交给上层按 NoCurrent 处理
    if cur_ms == 0 || new_ms >= cur_ms {
        return false;
    }
    let saved = cur_ms - new_ms;
    if saved < min_ms {
        return false;
    }
    let gain = saved as f64 / cur_ms as f64;
    gain >= ratio
}

/// 降级判定：首选机房不可达时，用允许列表里的下一个。
///
/// 返回 `(实际可用机房, 是否发生了降级)`。
pub fn resolve_colo(preferred: &str, reachable: &[String]) -> Option<(String, bool)> {
    if reachable.iter().any(|c| c.eq_ignore_ascii_case(preferred)) {
        return Some((preferred.to_string(), false));
    }
    reachable.first().map(|c| (c.clone(), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn empty_allow_list_allows_everything() {
        assert!(colo_allowed("LAX", &[]));
        assert!(colo_allowed("SIN", &[]));
    }

    #[test]
    fn allow_list_is_case_insensitive() {
        let allowed = v(&["sin", "NRT"]);
        assert!(colo_allowed("SIN", &allowed));
        assert!(colo_allowed("nrt", &allowed));
        assert!(!colo_allowed("LAX", &allowed));
    }

    #[test]
    fn rank_follows_priority_order() {
        let pri = v(&["SIN", "NRT", "HKG"]);
        assert_eq!(colo_rank("SIN", &pri), 0);
        assert_eq!(colo_rank("NRT", &pri), 1);
        assert_eq!(colo_rank("HKG", &pri), 2);
        assert_eq!(colo_rank("LAX", &pri), usize::MAX);
    }

    #[test]
    fn rank_is_case_insensitive() {
        let pri = v(&["sin"]);
        assert_eq!(colo_rank("SIN", &pri), 0);
    }

    #[test]
    fn significant_needs_both_ratio_and_margin() {
        // 比例够、绝对也够
        assert!(is_significantly_better(200, 150, 0.15, 12));
        // 比例够，绝对不够
        assert!(!is_significantly_better(20, 17, 0.15, 12));
        // 绝对够，比例不够
        assert!(!is_significantly_better(320, 300, 0.15, 12));
        // 新值更慢
        assert!(!is_significantly_better(100, 120, 0.15, 12));
        // 相同
        assert!(!is_significantly_better(100, 100, 0.15, 12));
    }

    #[test]
    fn zero_current_is_not_judged() {
        // 当前值未知时不当作"更优"，由上层走 NoCurrent 分支
        assert!(!is_significantly_better(0, 0, 0.15, 12));
        assert!(!is_significantly_better(0, 5, 0.15, 12));
    }

    #[test]
    fn big_gain_on_high_latency_counts() {
        // 320 → 240：25% 且 80ms
        assert!(is_significantly_better(320, 240, 0.15, 12));
        // 320 → 66：这就是实测里 LAX → SIN 的典型场景
        assert!(is_significantly_better(320, 66, 0.15, 12));
    }

    #[test]
    fn resolve_colo_reports_degradation() {
        let reachable = v(&["SIN", "HKG"]);
        assert_eq!(
            resolve_colo("SIN", &reachable),
            Some(("SIN".to_string(), false))
        );
        // NRT 不可达 → 降级到列表第一个
        assert_eq!(
            resolve_colo("NRT", &reachable),
            Some(("SIN".to_string(), true))
        );
        assert_eq!(resolve_colo("NRT", &[]), None);
    }
}
