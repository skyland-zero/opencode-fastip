//! 路由组：成员解析（含模式）与选路排序。
//!
//! 成员可以是：
//! - 模型 id：`deepseek-v4.1-flash`
//! - glob：`*deepseek*`（`*` 匹配任意字符，大小写不敏感）
//! - 免费规则：`free:*`（先按后面的模式匹配，再要求目录标记免费）
//!
//! 模式保留在配置里，每次解析都按当前目录展开，所以上游新增的模型会自动进来。

use crate::gateway::catalog::{Catalog, ModelEntry};
use crate::gateway::config::{GroupConfig, Routing};

/// 免费规则的前缀（与 Magpie 一致）。
pub const FREE_PREFIX: &str = "free:";

/// 是不是模式（而不是一个模型 id）。
pub fn is_pattern(s: &str) -> bool {
    let s = s.trim();
    s.starts_with(FREE_PREFIX) || s.starts_with("re:") || s.contains('*')
}

/// 大小写不敏感的 glob（只认 `*`）。
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    // dp[j]：模式前缀能匹配 text 的前 j 个字符
    let mut dp = vec![false; t.len() + 1];
    dp[0] = true;
    for &pc in &p {
        let mut next = vec![false; t.len() + 1];
        if pc == '*' {
            // 星号可以吞掉任意长度（含 0）
            let mut ok = false;
            for j in 0..=t.len() {
                ok = ok || dp[j];
                next[j] = ok;
            }
        } else {
            for j in 1..=t.len() {
                next[j] = dp[j - 1] && t[j - 1] == pc;
            }
        }
        dp = next;
    }
    dp[t.len()]
}

/// 一个模式是否匹配这个模型。
pub fn pattern_matches(pattern: &str, entry: &ModelEntry) -> bool {
    let pattern = pattern.trim();
    if let Some(scope) = pattern.strip_prefix(FREE_PREFIX) {
        let scope = scope.trim();
        return entry.is_free() && (scope.is_empty() || glob_match(scope, &entry.id));
    }
    if pattern.starts_with("re:") {
        // MVP 不引正则引擎：`re:` 模式匹配不到任何模型，并在解析时被跳过。
        return false;
    }
    glob_match(pattern, &entry.id)
}

/// 把组的成员展开成具体模型 id：先写死的（按配置顺序），再模式匹配的
/// （按目录顺序），去重。
pub fn resolve(g: &GroupConfig, catalog: &Catalog) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in &g.members {
        let m = m.trim();
        if m.is_empty() || is_pattern(m) || !g.member_enabled(m) {
            continue;
        }
        if !out.iter().any(|x| x == m) {
            out.push(m.to_string());
        }
    }
    for m in &g.members {
        let m = m.trim();
        if !is_pattern(m) || !g.member_enabled(m) {
            continue;
        }
        for e in &catalog.models {
            if pattern_matches(m, e) && !out.iter().any(|x| x == &e.id) {
                out.push(e.id.clone());
            }
        }
    }
    out
}

/// 把 `free:*` 展开成目录里的全部免费模型 id：已有的具体成员保持原顺序
/// （顺序就是优先级），目录里的免费模型只补缺。返回是否有改动。
pub fn expand_free(g: &mut GroupConfig, catalog: &Catalog) -> bool {
    let all_free = |m: &str| matches!(m.trim(), "free:*" | "free:");
    if !g.members
        .iter()
        .any(|m| all_free(m) && g.member_enabled(m))
    {
        return false;
    }
    let free: Vec<String> = catalog
        .models
        .iter()
        .filter(|m| m.is_free())
        .map(|m| m.id.clone())
        .collect();
    if free.is_empty() {
        return false;
    }
    let mut members: Vec<String> = Vec::new();
    for m in &g.members {
        let m = m.trim();
        if m.is_empty() || (all_free(m) && g.member_enabled(m)) {
            continue;
        }
        if !members.iter().any(|x| x == m) {
            members.push(m.to_string());
        }
    }
    for f in free {
        if !members.iter().any(|x| x == &f) {
            members.push(f);
        }
    }
    if members == g.members {
        return false;
    }
    g.members = members;
    true
}

/// 按策略排序（第一个是首选，其余是故障转移顺序）。
///
/// `tick` 是每轮递增的计数器，只有 `rotate` / `weight` 用。
pub fn order(
    g: &GroupConfig,
    members: Vec<String>,
    catalog: &Catalog,
    tick: u64,
) -> Vec<String> {
    let price = |id: &str| catalog.get(id).map(ModelEntry::price).unwrap_or(f64::MAX);
    let free = |id: &str| catalog.get(id).map(ModelEntry::is_free).unwrap_or(false);

    let mut v = members;
    match g.routing {
        Routing::Order | Routing::Smart | Routing::Fast => {}
        Routing::Free | Routing::Expiring => {
            v.sort_by_key(|m| !free(m)); // 稳定：免费的先，其余保持原序
        }
        Routing::FreeCheap => {
            v.sort_by(|a, b| {
                (!free(a), price(a))
                    .partial_cmp(&(!free(b), price(b)))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        Routing::Cheap => {
            v.sort_by(|a, b| {
                price(a)
                    .partial_cmp(&price(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        Routing::Rotate => {
            if !v.is_empty() {
                let n = (tick as usize) % v.len();
                v.rotate_left(n);
            }
        }
        Routing::Weight => {
            // 展开成加权环，按 tick 取入口，再按原顺序接上（故障转移）
            let ring: Vec<String> = v
                .iter()
                .flat_map(|m| {
                    let w = g.weight.get(m).copied().unwrap_or(1).clamp(1, 1000) as usize;
                    std::iter::repeat_n(m.clone(), w)
                })
                .collect();
            if !ring.is_empty() {
                let start = ring[(tick as usize) % ring.len()].clone();
                let i = v.iter().position(|m| m == &start).unwrap_or(0);
                v.rotate_left(i);
            }
        }
        Routing::Manual => {
            if !g.pick.is_empty() {
                v.sort_by_key(|m| m != &g.pick);
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::config::Stays;

    fn entry(id: &str, input: f64, output: f64) -> ModelEntry {
        ModelEntry {
            id: id.to_string(),
            name: id.to_string(),
            canonical_id: String::new(),
            limited_regions: false,
            recommended_api: "chat-completions".into(),
            context: 0,
            max_output: 0,
            input_modalities: vec![],
            output_modalities: vec![],
            input_price: input,
            output_price: output,
            cache_read_price: 0.0,
            priced: true,
            reasoning: false,
            apis: Default::default(),
        }
    }

    fn catalog() -> Catalog {
        Catalog {
            fetched_at_ms: 0,
            models: vec![
                entry("deepseek-v4.1-flash", 0.15, 0.6),
                entry("deepseek-v4-pro", 0.3, 1.2),
                entry("glm-5.3", 0.1, 0.4),
                entry("muse-ember-1.1-free", 0.0, 0.0),
                entry("iceman-contributor-free", 0.0, 0.0),
            ],
        }
    }

    fn group(members: &[&str], routing: Routing) -> GroupConfig {
        GroupConfig {
            id: "g".into(),
            name: "G".into(),
            members: members.iter().map(|s| s.to_string()).collect(),
            routing,
            stays: Stays::Session,
            ..Default::default()
        }
    }

    #[test]
    fn glob_star_matches_any_run() {
        assert!(glob_match("*deepseek*", "deepseek-v4.1-flash"));
        assert!(glob_match("deepseek-*", "DeepSeek-V4-Pro"));
        assert!(glob_match("*", "anything"));
        assert!(glob_match("a*b*c", "aXXbYYc"));
        assert!(!glob_match("a*b*c", "aXXbYY"));
        assert!(!glob_match("glm*", "deepseek-v4-pro"));
    }

    #[test]
    fn glob_handles_unicode_case() {
        assert!(glob_match("中文*", "中文模型"));
        assert!(glob_match("*FREE*", "iceman-contributor-free"));
    }

    #[test]
    fn free_prefix_requires_free_flag_and_scope() {
        let c = catalog();
        let free = c.get("muse-ember-1.1-free").unwrap();
        let paid = c.get("glm-5.3").unwrap();
        assert!(pattern_matches("free:*", free));
        assert!(!pattern_matches("free:*", paid));
        assert!(pattern_matches("free:muse-*", free));
        assert!(!pattern_matches("free:nomatch*", free));
    }

    #[test]
    fn named_members_come_first_then_matched_in_catalog_order() {
        let c = catalog();
        let g = group(&["glm-5.3", "*deepseek*"], Routing::Order);
        assert_eq!(
            resolve(&g, &c),
            ["glm-5.3", "deepseek-v4.1-flash", "deepseek-v4-pro"]
        );
    }

    #[test]
    fn patterns_dedup_against_named_members() {
        let c = catalog();
        let g = group(&["deepseek-v4-pro", "*deepseek*"], Routing::Order);
        assert_eq!(
            resolve(&g, &c),
            ["deepseek-v4-pro", "deepseek-v4.1-flash"]
        );
    }

    #[test]
    fn free_rule_resolves_to_every_free_model() {
        let c = catalog();
        let g = group(&["free:*"], Routing::Free);
        assert_eq!(
            resolve(&g, &c),
            ["muse-ember-1.1-free", "iceman-contributor-free"]
        );
    }

    #[test]
    fn expand_free_replaces_pattern_keeping_priority() {
        let c = catalog();
        // 已排在前面的具体成员保持位置，free:* 剩下的成员补在后面
        let mut g = group(&["iceman-contributor-free", "free:*"], Routing::Order);
        assert!(expand_free(&mut g, &c));
        assert_eq!(
            g.members,
            ["iceman-contributor-free", "muse-ember-1.1-free"]
        );
        // 已经展开过就不再动
        assert!(!expand_free(&mut g, &c));
    }

    #[test]
    fn disabled_members_are_skipped_in_both_passes() {
        let c = catalog();
        let mut g = group(&["glm-5.3", "*deepseek*", "free:*"], Routing::Order);
        g.set_member_enabled("glm-5.3", false);
        g.set_member_enabled("*deepseek*", false);
        g.set_member_enabled("free:*", false);
        assert!(resolve(&g, &c).is_empty());
        assert!(!expand_free(&mut g, &c), "停用的 free:* 不展开");
        assert_eq!(g.members.len(), 3, "停用不删除成员");
    }

    #[test]
    fn expand_free_waits_for_a_catalog_with_free_models() {
        let mut g = group(&["free:*"], Routing::Free);
        assert!(!expand_free(&mut g, &Catalog::default()));
        assert_eq!(g.members, ["free:*"]);
    }

    #[test]
    fn unknown_ids_are_kept_for_a_clear_upstream_error() {
        let c = catalog();
        let g = group(&["not-a-model"], Routing::Order);
        assert_eq!(resolve(&g, &c), ["not-a-model"]);
    }

    #[test]
    fn free_routing_puts_free_first() {
        let c = catalog();
        let g = group(&["glm-5.3", "muse-ember-1.1-free"], Routing::Free);
        let m = resolve(&g, &c);
        let out = order(&g, m, &c, 0);
        assert_eq!(out[0], "muse-ember-1.1-free");
    }

    #[test]
    fn cheap_routing_sorts_by_price() {
        let c = catalog();
        let g = group(&["deepseek-v4-pro", "glm-5.3"], Routing::Cheap);
        let m = resolve(&g, &c);
        assert_eq!(order(&g, m, &c, 0), ["glm-5.3", "deepseek-v4-pro"]);
    }

    #[test]
    fn free_cheap_prefers_free_then_price() {
        let c = catalog();
        let g = group(
            &["deepseek-v4-pro", "glm-5.3", "muse-ember-1.1-free"],
            Routing::FreeCheap,
        );
        let m = resolve(&g, &c);
        assert_eq!(
            order(&g, m, &c, 0),
            ["muse-ember-1.1-free", "glm-5.3", "deepseek-v4-pro"]
        );
    }

    #[test]
    fn rotate_moves_the_start_each_tick() {
        let c = catalog();
        let g = group(&["a", "b", "c"], Routing::Rotate);
        let m = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(order(&g, m.clone(), &c, 0)[0], "a");
        assert_eq!(order(&g, m.clone(), &c, 1)[0], "b");
        assert_eq!(order(&g, m.clone(), &c, 5)[0], "c");
    }

    #[test]
    fn weight_takes_its_share() {
        let c = catalog();
        let mut g = group(&["a", "b"], Routing::Weight);
        g.weight.insert("a".into(), 1);
        g.weight.insert("b".into(), 3);
        let m = vec!["a".to_string(), "b".to_string()];
        // 环是 a,b,b,b：tick 0→a，1..3→b，4→a
        assert_eq!(order(&g, m.clone(), &c, 0)[0], "a");
        assert_eq!(order(&g, m.clone(), &c, 1)[0], "b");
        assert_eq!(order(&g, m.clone(), &c, 4)[0], "a");
    }

    #[test]
    fn manual_pins_the_pick() {
        let c = catalog();
        let mut g = group(&["a", "b"], Routing::Manual);
        g.pick = "b".into();
        let m = vec!["a".to_string(), "b".to_string()];
        assert_eq!(order(&g, m, &c, 0), ["b", "a"]);
    }

    #[test]
    fn is_pattern_detects_the_three_forms() {
        assert!(is_pattern("free:*"));
        assert!(is_pattern("*deepseek*"));
        assert!(is_pattern("re:opencode-.*"));
        assert!(!is_pattern("deepseek-v4.1-flash"));
    }
}
