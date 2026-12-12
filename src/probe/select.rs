//! 从粗筛结果里挑出进入精测的候选。
//!
//! 这里有个**实测踩到的坑**：开着代理时，所有 IP 的 TCP 建连都是 1–5 ms
//! （本地 TUN 立刻接受），排序退化成"输入顺序"，于是前 40 个全部来自列表最前面的
//! 一两个网段，机房覆盖极差（实测 40 个只拿到 15 个 colo，且全在同一个机房）。
//!
//! 对策：当 TCP 延迟差异小到没有区分度时，改成**跨网段均匀抽样**。

/// TCP 延迟差异小于这个值（毫秒）时，认为粗筛"没有区分度"。
pub const DEGENERATE_SPREAD_MS: u32 = 8;

/// 选精测候选。
///
/// - `alive`：粗筛通过的 `(ip, tcp_ms)`，顺序不限
/// - `k`：要挑多少个
///
/// 有区分度 → 取最快的 k 个；
/// 无区分度（例如经过代理）→ 在按延迟排序后的列表里**等距抽样**，
/// 保证覆盖到各个网段。
pub fn select_fine_candidates<T: Clone>(alive: &[(T, u32)], k: usize) -> Vec<(T, u32)> {
    if alive.is_empty() || k == 0 {
        return Vec::new();
    }
    let mut sorted: Vec<(T, u32)> = alive.to_vec();
    sorted.sort_by_key(|(_, ms)| *ms);

    if sorted.len() <= k {
        return sorted;
    }

    // 用 p10..p90 的跨度判「有没有区分度」：单个离群高延迟（或极低）会把
    // max-min 拉大、骗过退化判定，让代理场景误走「取最快」分支丢了覆盖面。
    let n = sorted.len();
    let lo = sorted[n / 10].1;
    let hi = sorted[(n * 9) / 10].1;
    let spread = hi.saturating_sub(lo);

    if spread >= DEGENERATE_SPREAD_MS {
        // 有区分度：直接取最快的 k 个
        sorted.truncate(k);
        return sorted;
    }

    // 无区分度：等距抽样，覆盖整个列表（也就是覆盖所有网段）
    (0..k)
        .map(|i| {
            // i * n / k，保证不重复且覆盖两端
            let idx = (i * n) / k;
            sorted[idx.min(n - 1)].clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_zero() {
        let empty: Vec<(String, u32)> = Vec::new();
        assert!(select_fine_candidates(&empty, 10).is_empty());
        let one: Vec<(String, u32)> = vec![("a".to_string(), 5)];
        assert!(select_fine_candidates(&one, 0).is_empty());
    }

    #[test]
    fn fewer_than_k_returns_all() {
        let alive: Vec<(String, u32)> = vec![
            ("a".to_string(), 30),
            ("b".to_string(), 10),
            ("c".to_string(), 20),
        ];
        let out = select_fine_candidates(&alive, 10);
        assert_eq!(out.len(), 3);
        // 仍按延迟排序
        assert_eq!(out[0].0, "b");
        assert_eq!(out[2].0, "a");
    }

    #[test]
    fn picks_fastest_when_spread_is_meaningful() {
        let alive: Vec<(u32, u32)> = vec![(1, 10), (2, 90), (3, 40), (4, 300), (5, 20)];
        let out = select_fine_candidates(&alive, 2);
        assert_eq!(out, vec![(1, 10), (5, 20)]);
    }

    #[test]
    fn spreads_when_tcp_is_degenerate() {
        // 全部 4 ms（代理场景），取 4 个应覆盖整个列表而不是前 4 个
        let alive: Vec<(u32, u32)> = (0..100).map(|i| (i, 4)).collect();
        let out = select_fine_candidates(&alive, 4);
        assert_eq!(out.len(), 4);
        let picked: Vec<u32> = out.iter().map(|(i, _)| *i).collect();
        // 等距：0, 25, 50, 75
        assert_eq!(picked, vec![0, 25, 50, 75]);
    }

    #[test]
    fn spread_covers_both_ends() {
        let alive: Vec<(u32, u32)> = (0..50).map(|i| (i, 3)).collect();
        let out = select_fine_candidates(&alive, 5);
        let picked: Vec<u32> = out.iter().map(|(i, _)| *i).collect();
        assert_eq!(picked.first(), Some(&0));
        assert_eq!(picked.last(), Some(&40)); // (4*50)/5 = 40，不越界
    }

    #[test]
    fn boundary_spread_is_treated_as_degenerate() {
        // 恰好 8 ms 差异 → 有区分度（>=）
        let alive = vec![(1u32, 4u32), (2, 12)];
        let out = select_fine_candidates(&alive, 1);
        assert_eq!(out[0].0, 1);
    }
}
