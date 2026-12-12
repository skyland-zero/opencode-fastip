//! 接入客户端：把本地网关写进 pi / opencode 的配置，一键应用、一键撤销。
//!
//! 只做网关这一个供应商。每个目标同一时间只有一份「当前接入」记录，
//! 重复应用沿用最初的 before，撤销一定回到第一次接入前。
//!
//! 详见 `docs/PROVIDERS.md`。

pub mod journal;
pub mod models;
pub mod opencode;
pub mod pi;
pub mod settings;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::gateway::config::GatewayConfig;

use self::journal::Journal;
use self::models::GatewayModel;
use self::settings::TargetSettings;

/// 接入目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    Pi,
    Opencode,
}

impl Default for Target {
    fn default() -> Self {
        Self::Pi
    }
}

impl Target {
    pub const ALL: [Self; 2] = [Self::Pi, Self::Opencode];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Opencode => "opencode",
        }
    }

    /// 备份目录名。
    pub fn key(self) -> &'static str {
        self.label()
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    /// 会被改写的文件。
    pub fn paths(self) -> Vec<PathBuf> {
        match self {
            Self::Pi => pi::Paths::real()
                .files()
                .iter()
                .map(|p| p.to_path_buf())
                .collect(),
            Self::Opencode => vec![opencode::config_path()],
        }
    }
}

/// 用户主目录（Windows 用 `USERPROFILE`）。空字符串环境变量视为未设。
pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `~` / `~/…` / `~\…` 展开到主目录；其余原样。
pub fn expand_home(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if s == "~" {
        return home_dir();
    }
    for prefix in ["~/", "~\\"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return home_dir().join(rest);
        }
    }
    path
}

/// 客户端里用的供应商名：与网关 `sanitize` 同口径（slug 化、空则默认）。
/// 主进程从文件读到的网关配置未经 sanitize，这里统一归一化，避免计划/状态各用一种写法。
pub fn normalized_provider(cfg: &GatewayConfig) -> String {
    let slug = crate::gateway::config::GroupConfig::slug(cfg.provider.trim());
    if slug.is_empty() {
        crate::gateway::config::DEFAULT_PROVIDER.to_string()
    } else {
        slug
    }
}

/// 客户端连网关的 base URL：`http://<listen>/v1`。
///
/// 监听在 `0.0.0.0` / `[::]` 时，客户端仍用回环地址。
pub fn client_base_url(cfg: &GatewayConfig) -> String {
    let listen = cfg.listen.trim().trim_end_matches('/');
    let host = if let Some(rest) = listen.strip_prefix("0.0.0.0:") {
        format!("127.0.0.1:{rest}")
    } else if let Some(rest) = listen.strip_prefix("[::]:") {
        format!("[::1]:{rest}")
    } else {
        listen.to_string()
    };
    format!("http://{host}/v1")
}

/// 写进客户端的 key：网关没设客户端 key 时给一个占位值。
pub fn gateway_key(cfg: &GatewayConfig) -> String {
    let k = cfg.api_key.trim();
    if k.is_empty() {
        "local".to_string()
    } else {
        k.to_string()
    }
}

/// 一条当前接入记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub at_ms: u64,
    pub updated_ms: u64,
    pub provider: String,
    pub models: usize,
}

/// 一个目标的现场状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetStatus {
    pub target: Target,
    pub paths: Vec<PathBuf>,
    /// 配置文件里现在有没有网关供应商。
    pub provider_present: bool,
    /// 配置文件里的模型数。
    pub model_count: usize,
    /// 有没有可撤销的接入记录。
    pub applied: Option<Applied>,
}

pub fn status(t: Target, cfg: &GatewayConfig) -> TargetStatus {
    let provider = normalized_provider(cfg);
    let (present, count) = match t {
        Target::Pi => pi::inspect(&pi::Paths::real(), &provider),
        Target::Opencode => opencode::inspect(&opencode::config_path(), &provider),
    };
    TargetStatus {
        target: t,
        paths: t.paths(),
        provider_present: present,
        model_count: count,
        applied: Journal::real().active(t).map(|e| Applied {
            at_ms: e.at_ms,
            updated_ms: e.updated_ms,
            provider: e.provider,
            models: e.models,
        }),
    }
}

pub fn status_all(cfg: &GatewayConfig) -> Vec<TargetStatus> {
    Target::ALL.iter().map(|t| status(*t, cfg)).collect()
}

/// 应用结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub written: Vec<PathBuf>,
    pub models: usize,
    pub unchanged: bool,
}

/// 写入网关供应商、勾选的模型与默认模型。
pub fn apply(
    t: Target,
    cfg: &GatewayConfig,
    all: &[GatewayModel],
    settings: &TargetSettings,
) -> Result<ApplyReport, String> {
    // 统一用归一化后的供应商名：计划、meta 记录、状态查询三处必须用同一个值。
    let provider = normalized_provider(cfg);
    let mut cfg_owned = cfg.clone();
    cfg_owned.provider = provider.clone();
    let cfg = &cfg_owned;
    let edits = match t {
        Target::Pi => pi::plan(&pi::Paths::real(), cfg, all, settings)?,
        Target::Opencode => {
            opencode::plan(&opencode::config_path(), cfg, all, settings)?
        }
    };
    let selected = models::selected(all, settings.models.as_deref());
    let report = Journal::real().commit(t, &provider, selected.len(), edits)?;
    Ok(ApplyReport {
        written: report.written,
        models: selected.len(),
        unchanged: report.unchanged,
    })
}

/// 计算撤销计划（不改文件）。
pub fn plan_undo(t: Target) -> Result<journal::UndoPlan, String> {
    Journal::real().plan_undo(t)
}

/// 执行撤销计划。
pub fn apply_undo(
    plan: &journal::UndoPlan,
    mode: journal::ConflictMode,
) -> Result<journal::UndoReport, String> {
    Journal::real().apply_undo(plan, mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_rewrites_wildcard_listen() {
        let mut cfg = GatewayConfig::default();
        assert_eq!(client_base_url(&cfg), "http://127.0.0.1:8787/v1");
        cfg.listen = "0.0.0.0:9000".into();
        assert_eq!(client_base_url(&cfg), "http://127.0.0.1:9000/v1");
        cfg.listen = "[::]:9000".into();
        assert_eq!(client_base_url(&cfg), "http://[::1]:9000/v1");
    }

    #[test]
    fn key_falls_back_to_placeholder() {
        let mut cfg = GatewayConfig::default();
        cfg.api_key = "  ".into();
        assert_eq!(gateway_key(&cfg), "local");
        cfg.api_key = " sk-x ".into();
        assert_eq!(gateway_key(&cfg), "sk-x");
    }

    #[test]
    fn targets_have_distinct_keys() {
        assert_eq!(Target::Pi.key(), "pi");
        assert_eq!(Target::Opencode.key(), "opencode");
        assert_eq!(Target::Pi.index(), 0);
        assert_eq!(Target::Opencode.index(), 1);
    }
}
