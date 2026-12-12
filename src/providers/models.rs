//! 网关模型表：把路由组与上游目录合成客户端要写的一份清单。
//!
//! 组只写一条 `group/<id>`，成员由网关在请求时展开，所以成员变化不用重写客户端配置。

use serde::{Deserialize, Serialize};

use crate::gateway::catalog::{Catalog, ModelEntry};
use crate::gateway::config::{GatewayConfig, GroupConfig};
use crate::gateway::group;

/// 一条模型的来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelKind {
    /// 路由组，`members` 是本次解析出的成员。
    Group { members: Vec<String> },
    /// 上游的一个具体模型。
    Upstream,
}

/// 客户端可写的一条模型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatewayModel {
    pub id: String,
    pub name: String,
    pub context: u64,
    pub max_output: u64,
    pub input: Vec<String>,
    pub output: Vec<String>,
    pub input_price: f64,
    pub output_price: f64,
    pub cache_read_price: f64,
    pub reasoning: bool,
    pub kind: ModelKind,
}

impl GatewayModel {
    pub fn is_group(&self) -> bool {
        matches!(self.kind, ModelKind::Group { .. })
    }

    pub fn members(&self) -> &[String] {
        match &self.kind {
            ModelKind::Group { members } => members,
            ModelKind::Upstream => &[],
        }
    }

    /// 列表里的一行说明：组显示成员数，单模型显示上下文。
    pub fn summary(&self) -> String {
        if self.is_group() {
            format!("{} 个成员", self.members().len())
        } else if self.context > 0 {
            format!("上下文 {}", short_tokens(self.context))
        } else {
            String::new()
        }
    }
}

/// `262144` → `262k`；`1048576` → `1.0M`。
pub fn short_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.0}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// 接入页的一个可选项：模型本身 + 网关是否已对它启用。
///
/// 目录里的模型不一定都能直接请求：只有 `enabled_models` 里的直连模型与
/// `groups[].enabled` 的组才在下游可见。接入页把两者都列出来，勾选时
/// 顺便把未启用的条目加进网关，避免客户端写进一个会 404 的模型。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelOption {
    pub model: GatewayModel,
    pub enabled: bool,
}

impl ModelOption {
    pub fn id(&self) -> &str {
        &self.model.id
    }
}

/// 路由组 → 一条聚合模型（上下文/输出取最小、价格取最大、模态取交集）。
fn group_model(g: &GroupConfig, catalog: &Catalog) -> GatewayModel {
    let members = group::resolve(g, catalog);
    let entries: Vec<&ModelEntry> = members.iter().filter_map(|m| catalog.get(m)).collect();
    GatewayModel {
        id: format!("group/{}", g.id),
        name: g.name.clone(),
        context: entries
            .iter()
            .filter(|e| e.context > 0)
            .map(|e| e.context)
            .min()
            .unwrap_or(0),
        max_output: entries
            .iter()
            .filter(|e| e.max_output > 0)
            .map(|e| e.max_output)
            .min()
            .unwrap_or(0),
        input: intersect(entries.iter().map(|e| e.input_modalities.as_slice())),
        output: intersect(entries.iter().map(|e| e.output_modalities.as_slice())),
        input_price: entries.iter().map(|e| e.input_price).fold(0.0, f64::max),
        output_price: entries.iter().map(|e| e.output_price).fold(0.0, f64::max),
        cache_read_price: entries
            .iter()
            .map(|e| e.cache_read_price)
            .fold(0.0, f64::max),
        reasoning: !entries.is_empty() && entries.iter().all(|e| e.reasoning),
        kind: ModelKind::Group { members },
    }
}

/// 上游条目 → 一条直连模型。
fn upstream_model(e: &ModelEntry) -> GatewayModel {
    GatewayModel {
        id: e.id.clone(),
        name: e.name.clone(),
        context: e.context,
        max_output: e.max_output,
        input: e.input_modalities.clone(),
        output: e.output_modalities.clone(),
        input_price: e.input_price,
        output_price: e.output_price,
        cache_read_price: e.cache_read_price,
        reasoning: e.reasoning,
        kind: ModelKind::Upstream,
    }
}

/// 网关当前能提供的模型：先启用的路由组，后启用的直连模型（去重）。
pub fn gateway_models(cfg: &GatewayConfig, catalog: &Catalog) -> Vec<GatewayModel> {
    let mut out: Vec<GatewayModel> = Vec::new();

    for g in cfg.groups.iter().filter(|g| g.enabled) {
        // 同一供应商名下重复组 id 只写一份。
        if out.iter().any(|m| m.id == format!("group/{}", g.id)) {
            continue;
        }
        // 目录里一个成员都没有的组别写进客户端（会变成能选但一调就报错的模型，
        // 甚至被设成默认模型）；接入页的选项列表（model_options）仍会列出它。
        let resolved = group::resolve(g, catalog);
        if resolved.iter().all(|id| catalog.get(id).is_none()) {
            continue;
        }
        out.push(group_model(g, catalog));
    }

    for e in &catalog.models {
        if !cfg.model_enabled(&e.id) {
            continue;
        }
        if out.iter().any(|m| m.id == e.id) {
            continue;
        }
        out.push(upstream_model(e));
    }

    out
}

/// 接入页展示的全部可选项：先所有路由组（含停用的），后目录里的所有模型。
///
/// 与 [`gateway_models`] 的区别：这里不做启用过滤，`enabled` 记录网关
/// 当前是否启用。勾选未启用的条目时由 UI 负责把它加进网关。
pub fn model_options(cfg: &GatewayConfig, catalog: &Catalog) -> Vec<ModelOption> {
    let mut out: Vec<ModelOption> = Vec::new();

    for g in &cfg.groups {
        out.push(ModelOption {
            model: group_model(g, catalog),
            enabled: g.enabled,
        });
    }

    for e in &catalog.models {
        if out.iter().any(|o| o.model.id == e.id) {
            continue;
        }
        out.push(ModelOption {
            model: upstream_model(e),
            enabled: cfg.model_enabled(&e.id),
        });
    }

    out
}

/// 按勾选取子集；`None` = 全部（网关启用的组与模型）。
pub fn selected(all: &[GatewayModel], chosen: Option<&[String]>) -> Vec<GatewayModel> {
    match chosen {
        None => all.to_vec(),
        Some(list) => all
            .iter()
            .filter(|m| list.iter().any(|x| x == &m.id))
            .cloned()
            .collect(),
    }
}

/// 多个模态列表的交集；没有成员时为空。
fn intersect<'a>(mut sets: impl Iterator<Item = &'a [String]>) -> Vec<String> {
    let Some(first) = sets.next() else {
        return Vec::new();
    };
    let mut out = first.to_vec();
    for s in sets {
        out.retain(|x| s.iter().any(|y| y == x));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::config::{GroupConfig, Stays};

    fn entry(id: &str, context: u64, max_output: u64, input: &[&str], price: f64) -> ModelEntry {
        ModelEntry {
            id: id.into(),
            name: id.into(),
            canonical_id: String::new(),
            limited_regions: false,
            recommended_api: "chat-completions".into(),
            context,
            max_output,
            input_modalities: input.iter().map(|s| s.to_string()).collect(),
            output_modalities: vec!["text".into()],
            input_price: price,
            output_price: price * 2.0,
            cache_read_price: price / 10.0,
            priced: true,
            reasoning: true,
            apis: Default::default(),
        }
    }

    fn catalog() -> Catalog {
        Catalog {
            fetched_at_ms: 0,
            models: vec![
                entry("a", 100_000, 8_000, &["text", "image"], 1.0),
                entry("b", 200_000, 16_000, &["text"], 2.0),
            ],
        }
    }

    fn group(id: &str, members: &[&str]) -> GroupConfig {
        GroupConfig {
            id: id.into(),
            name: id.into(),
            members: members.iter().map(|s| s.to_string()).collect(),
            stays: Stays::Session,
            ..Default::default()
        }
    }

    #[test]
    fn groups_aggregate_conservatively() {
        let cfg = GatewayConfig {
            groups: vec![group("mix", &["a", "b"])],
            ..Default::default()
        };
        let all = gateway_models(&cfg, &catalog());
        let g = all.iter().find(|m| m.id == "group/mix").unwrap();
        assert_eq!(g.context, 100_000, "上下文取最小");
        assert_eq!(g.max_output, 8_000, "输出取最小");
        assert_eq!(g.input, ["text"], "模态取交集");
        assert_eq!(g.input_price, 2.0, "价格取最大");
        assert_eq!(g.output_price, 4.0);
        assert!(g.reasoning);
        assert_eq!(g.members(), ["a", "b"]);
        assert_eq!(g.summary(), "2 个成员");
    }

    #[test]
    fn empty_group_hidden_from_gateway_but_listed_in_options() {
        let cfg = GatewayConfig {
            groups: vec![group("empty", &["missing*"])],
            ..Default::default()
        };
        // 写进客户端的清单里没有它（一调就报错），但接入页选项里仍在、可勾选启用。
        let all = gateway_models(&cfg, &catalog());
        assert!(all.iter().all(|m| m.id != "group/empty"));
        let opts = model_options(&cfg, &catalog());
        let g = opts.iter().find(|o| o.id() == "group/empty").unwrap();
        assert_eq!(g.model.context, 0);
        assert!(!g.model.reasoning);
        assert!(g.model.members().is_empty());
    }

    #[test]
    fn disabled_groups_and_unenabled_models_are_hidden() {
        let mut g = group("g", &["a"]);
        g.enabled = false;
        let cfg = GatewayConfig {
            groups: vec![g],
            ..Default::default()
        };
        assert!(gateway_models(&cfg, &catalog()).is_empty());
    }

    #[test]
    fn options_list_everything_with_enabled_flags() {
        let mut g = group("g", &["a"]);
        g.enabled = false;
        let cfg = GatewayConfig {
            groups: vec![g],
            enabled_models: vec!["b".into()],
            ..Default::default()
        };
        let all = model_options(&cfg, &catalog());
        let ids: Vec<&str> = all.iter().map(|o| o.id()).collect();
        assert_eq!(ids, ["group/g", "a", "b"], "停用的组和未启用的模型也要列出");
        assert!(!all[0].enabled, "组停用");
        assert!(!all[1].enabled, "直连模型未启用");
        assert!(all[2].enabled, "直连模型已启用");
    }

    #[test]
    fn enabled_options_match_gateway_models() {
        let cfg = GatewayConfig {
            groups: vec![group("g", &["a"])],
            enabled_models: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        let options = model_options(&cfg, &catalog());
        let from_options: Vec<&str> = options
            .iter()
            .filter(|o| o.enabled)
            .map(|o| o.id())
            .collect();
        let gateway = gateway_models(&cfg, &catalog());
        let from_gateway: Vec<&str> = gateway.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(from_options, from_gateway, "启用集合与网关模型表一致");
    }

    #[test]
    fn upstream_models_come_after_groups_and_dedup() {
        let cfg = GatewayConfig {
            groups: vec![group("g", &["a"])],
            enabled_models: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        let all = gateway_models(&cfg, &catalog());
        let ids: Vec<&str> = all.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["group/g", "a", "b"]);
    }

    #[test]
    fn selection_defaults_to_everything_enabled() {
        let cfg = GatewayConfig {
            groups: vec![group("g", &["a"])],
            enabled_models: vec!["b".into()],
            ..Default::default()
        };
        let all = gateway_models(&cfg, &catalog());
        let picked = selected(&all, None);
        assert_eq!(picked.len(), 2);
        assert_eq!(picked[0].id, "group/g");
        assert_eq!(picked[1].id, "b");

        let picked = selected(&all, Some(&["b".to_string()]));
        assert_eq!(picked[0].id, "b");
    }

    #[test]
    fn short_tokens_is_readable() {
        assert_eq!(short_tokens(999), "999");
        assert_eq!(short_tokens(262_144), "262k");
        assert_eq!(short_tokens(1_048_576), "1.0M");
    }
}
