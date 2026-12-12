//! 接入设置：`integration.json`（每个目标勾了哪些模型、默认模型）。
//!
//! 与 `gateway.json` 分开：网关是「提供什么」，这里是「往哪个客户端写什么」。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::Target;
use super::models::GatewayModel;

/// 一个客户端（pi / opencode）的接入选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetSettings {
    /// 勾选的模型 id；`None` = 默认（全部路由组）。
    pub models: Option<Vec<String>>,
    /// 默认模型 id；空 = 勾选里的第一个。
    pub default_model: String,
    /// pi：是否用网关勾选的路由组/模型整体替换 `enabledModels`。
    pub scoped_models: bool,
}

impl Default for TargetSettings {
    fn default() -> Self {
        Self {
            models: None,
            default_model: String::new(),
            scoped_models: true,
        }
    }
}

impl TargetSettings {
    /// 这个模型勾上了吗（`None` 时全部默认勾选）。
    pub fn is_checked(&self, m: &GatewayModel) -> bool {
        match &self.models {
            None => true,
            Some(list) => list.iter().any(|x| x == &m.id),
        }
    }

    /// 实际选中的模型 id（按目录顺序）。
    pub fn effective(&self, all: &[GatewayModel]) -> Vec<String> {
        super::models::selected(all, self.models.as_deref())
            .into_iter()
            .map(|m| m.id)
            .collect()
    }

    /// 切换一个模型；结果恰好等于「全部路由组」时收敛回 `None`。
    pub fn toggle(&mut self, id: &str, all: &[GatewayModel]) {
        let mut current = self.effective(all);
        if let Some(i) = current.iter().position(|x| x == id) {
            current.remove(i);
        } else {
            current.push(id.to_string());
        }
        let every: Vec<String> = all.iter().map(|m| m.id.clone()).collect();
        let is_default =
            current.len() == every.len() && every.iter().all(|g| current.contains(g));
        self.models = if is_default { None } else { Some(current) };

        if !self.effective(all).contains(&self.default_model) {
            self.default_model.clear();
        }
    }

    /// 生效的默认模型：存的还在勾选里就用它，否则用第一个。
    pub fn resolve_default(&self, all: &[GatewayModel]) -> String {
        let effective = self.effective(all);
        if effective.contains(&self.default_model) {
            self.default_model.clone()
        } else {
            effective.first().cloned().unwrap_or_default()
        }
    }

    /// 在勾选的模型里轮换默认模型。
    pub fn cycle_default(&mut self, all: &[GatewayModel]) {
        let effective = self.effective(all);
        if effective.is_empty() {
            return;
        }
        let current = self.resolve_default(all);
        let i = effective
            .iter()
            .position(|x| x == &current)
            .unwrap_or(0);
        self.default_model = effective[(i + 1) % effective.len()].clone();
    }
}

/// `integration.json` 的全文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationSettings {
    pub version: u32,
    pub pi: TargetSettings,
    pub opencode: TargetSettings,
}

impl Default for IntegrationSettings {
    fn default() -> Self {
        Self {
            version: 1,
            pi: TargetSettings::default(),
            opencode: TargetSettings::default(),
        }
    }
}

impl IntegrationSettings {
    pub fn get(&self, t: Target) -> &TargetSettings {
        match t {
            Target::Pi => &self.pi,
            Target::Opencode => &self.opencode,
        }
    }

    pub fn get_mut(&mut self, t: Target) -> &mut TargetSettings {
        match t {
            Target::Pi => &mut self.pi,
            Target::Opencode => &mut self.opencode,
        }
    }

    /// `%LOCALAPPDATA%\opencode-fastip\integration.json`。
    pub fn path() -> PathBuf {
        crate::config::Config::data_dir().join("integration.json")
    }

    /// 读配置；不存在时写一份默认值，方便用户直接改。
    /// 解析失败先把原文件原样留一份 `.broken`；读失败（权限/占用）只回默认值、
    /// 不覆盖原文件——否则下一次保存就会把完好的选项目录静默冲掉。
    pub fn load_or_create() -> Self {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("integration.json 解析失败（用默认值）: {e}");
                let _ = std::fs::copy(&p, p.with_extension("json.broken"));
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Self::default();
                let _ = cfg.save();
                cfg
            }
            Err(e) => {
                log::warn!("integration.json 读取失败（用默认值、不覆盖原文件）: {e}");
                Self::default()
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        hosts_core::write_atomic(&p, &format!("{text}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::models::{GatewayModel, ModelKind};

    fn model(id: &str, group: bool) -> GatewayModel {
        GatewayModel {
            id: id.into(),
            name: id.into(),
            context: 0,
            max_output: 0,
            input: vec![],
            output: vec![],
            input_price: 0.0,
            output_price: 0.0,
            cache_read_price: 0.0,
            reasoning: false,
            kind: if group {
                ModelKind::Group { members: vec![] }
            } else {
                ModelKind::Upstream
            },
        }
    }

    fn all() -> Vec<GatewayModel> {
        vec![model("group/free", true), model("group/ds", true), model("m1", false)]
    }

    #[test]
    fn defaults_check_everything() {
        let s = TargetSettings::default();
        let all = all();
        assert!(all.iter().all(|m| s.is_checked(m)));
        assert_eq!(s.effective(&all), ["group/free", "group/ds", "m1"]);
    }

    #[test]
    fn toggle_materializes_then_collapses_back() {
        let all = all();
        let mut s = TargetSettings::default();
        s.toggle("m1", &all);
        assert_eq!(
            s.models.as_deref(),
            Some(&["group/free".to_string(), "group/ds".to_string()][..])
        );
        s.toggle("group/free", &all);
        assert_eq!(s.models.as_deref(), Some(&["group/ds".to_string()][..]));
        s.toggle("group/free", &all);
        // 又回到全部？不：顺序变成 ds、free
        assert_ne!(s.models, None);
        s.toggle("m1", &all);
        assert_eq!(s.models, None, "恰好等于全部条目时收敛回默认");
    }

    #[test]
    fn can_uncheck_everything() {
        let all = all();
        let mut s = TargetSettings::default();
        for id in ["group/free", "group/ds", "m1"] {
            s.toggle(id, &all);
        }
        assert_eq!(s.models, Some(vec![]));
        assert!(s.effective(&all).is_empty());
    }

    #[test]
    fn default_resolution_falls_back_to_first() {
        let all = all();
        let mut s = TargetSettings::default();
        assert_eq!(s.resolve_default(&all), "group/free");
        s.models = Some(vec!["group/free".into()]);
        s.default_model = "m1".into();
        assert_eq!(s.resolve_default(&all), "group/free", "没勾选就不算");
        s.default_model = "group/ds".into();
        assert_eq!(s.resolve_default(&all), "group/free");
        s.models = None;
        s.default_model = "group/ds".into();
        assert_eq!(s.resolve_default(&all), "group/ds");
    }

    #[test]
    fn cycle_default_wraps() {
        let all = all();
        let mut s = TargetSettings::default();
        s.cycle_default(&all);
        assert_eq!(s.default_model, "group/ds");
        s.cycle_default(&all);
        assert_eq!(s.default_model, "m1");
        s.cycle_default(&all);
        assert_eq!(s.default_model, "group/free");
    }
}
