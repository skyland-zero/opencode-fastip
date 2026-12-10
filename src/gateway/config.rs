//! 网关配置：`gateway.json`。
//!
//! 与主配置分开：网关有自己的监听地址、上游 key、代理与路由组，
//! 不懂网关的用户不会在 `config.json` 里看到这些。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 默认上游（OpenCode Go 的 OpenAI 兼容入口）。
pub const DEFAULT_UPSTREAM: &str = "https://opencode.ai/zen/go/v1";
/// 默认客户端供应商名（agent 里模型写作 `laputa/<组>`）。
pub const DEFAULT_PROVIDER: &str = "laputa";
/// 默认监听地址（只开本机）。
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8787";

/// 组内选路策略（名字与 Magpie 一致，未实现的按 `order` 处理）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Routing {
    /// 按列表顺序，不能答再换下一个。
    #[default]
    Order,
    /// 免费的先用。
    Free,
    /// 免费先用，其余按价格。
    FreeCheap,
    /// 免费额度先用，最快过期的先（暂同 `free`）。
    Expiring,
    /// 当前价格最低的先。
    Cheap,
    /// 近期响应最快的先（暂同 `order`）。
    Fast,
    /// 有余量的订阅里最快重置的先（暂同 `order`）。
    Smart,
    /// 每种模型按权重轮流。
    Weight,
    /// 每个会话的下一轮换下一个成员。
    Rotate,
    /// 手动钉住 `pick`。
    Manual,
}

impl Routing {
    pub fn label(self) -> &'static str {
        match self {
            Self::Order => "按顺序",
            Self::Free => "免费优先",
            Self::FreeCheap => "免费再比价",
            Self::Expiring => "先过期的先用",
            Self::Cheap => "便宜优先",
            Self::Fast => "最快优先",
            Self::Smart => "智能",
            Self::Weight => "按权重",
            Self::Rotate => "轮换",
            Self::Manual => "手动",
        }
    }
}

/// 会话粘性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stays {
    /// 跟随缓存最有价值的成员。
    #[default]
    Auto,
    /// 整个会话。
    Session,
    /// 只在一轮内。
    Turn,
    /// 每个请求重新选。
    Off,
}

/// 一个模型（或一组）走代理还是直连。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyMode {
    /// 区域受限的走代理，其余直连。
    #[default]
    Auto,
    /// 一律走代理。
    Proxy,
    /// 一律直连。
    Direct,
}

/// 代理设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    /// 代理地址，如 `http://127.0.0.1:7892`；空表示没有代理。
    pub url: String,
    /// 区域受限模型（上游 `/v1/models` 的 `go.limited_regions`）怎么走。
    pub limited_regions: ProxyMode,
    /// 按模型覆盖：`模型 id` 或 `group/<id>` → 模式。
    pub models: BTreeMap<String, ProxyMode>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            limited_regions: ProxyMode::Auto,
            models: BTreeMap::new(),
        }
    }
}

impl ProxyConfig {
    /// 是否配了可用代理。
    pub fn available(&self) -> bool {
        !self.url.trim().is_empty()
    }

    /// 这个模型该走代理吗？`limited` 是上游说的区域受限。
    pub fn use_proxy(&self, model: &str, group: Option<&str>, limited: bool) -> bool {
        if !self.available() {
            return false;
        }
        if let Some(mode) = self.lookup(model, group) {
            return mode == ProxyMode::Proxy;
        }
        match self.limited_regions {
            ProxyMode::Proxy => true,
            ProxyMode::Direct => false,
            ProxyMode::Auto => limited,
        }
    }

    fn lookup(&self, model: &str, group: Option<&str>) -> Option<ProxyMode> {
        if let Some(g) = group
            && let Some(m) = self.models.get(&format!("group/{g}"))
        {
            return Some(*m);
        }
        self.models
            .get(model)
            .or_else(|| self.models.get(&format!("*/{model}")))
            .copied()
    }
}

/// 一个路由组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupConfig {
    /// id，agent 以 `group/<id>` 选择它。
    pub id: String,
    /// 显示名。
    pub name: String,
    /// 备注，显示在名字下。
    pub note: String,
    /// 成员：模型 id，或模式（`*` glob、`free:*`、`re:...`）。
    pub members: Vec<String>,
    /// 选路策略。
    pub routing: Routing,
    /// 会话粘性。
    pub stays: Stays,
    /// `routing=weight` 时每个成员的权重。
    pub weight: BTreeMap<String, u32>,
    /// `routing=manual` 时钉住的成员。
    pub pick: String,
}

impl Default for GroupConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            note: String::new(),
            members: Vec::new(),
            routing: Routing::Order,
            stays: Stays::Auto,
            weight: BTreeMap::new(),
            pick: String::new(),
        }
    }
}

impl GroupConfig {
    /// 名字 → id（小写、空格与标点变 `-`）。
    pub fn slug(name: &str) -> String {
        let mut out = String::new();
        let mut dash = false;
        for c in name.trim().chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
                dash = false;
            } else if !dash && !out.is_empty() {
                out.push('-');
                dash = true;
            }
        }
        out.trim_end_matches('-').to_string()
    }
}

/// 网关配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    /// 总开关。
    pub enabled: bool,
    /// 监听地址。
    pub listen: String,
    /// 客户端（opencode）要带的 key；空表示不校验。
    pub api_key: String,
    /// 上游 OpenAI 兼容入口。
    pub upstream_base: String,
    /// 上游订阅 key（`oc_sk_...`）。
    pub upstream_key: String,
    /// 客户端（agent）里的供应商名：模型写作 `provider/group`。
    pub provider: String,
    /// 代理。
    pub proxy: ProxyConfig,
    /// 路由组。
    pub groups: Vec<GroupConfig>,
    /// 模型目录刷新间隔（分钟）。
    pub catalog_refresh_minutes: u32,
    /// 上游请求超时（秒）。
    pub request_timeout_seconds: u64,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            listen: DEFAULT_LISTEN.to_string(),
            api_key: String::new(),
            upstream_base: DEFAULT_UPSTREAM.to_string(),
            upstream_key: String::new(),
            provider: DEFAULT_PROVIDER.to_string(),
            proxy: ProxyConfig::default(),
            groups: default_groups(),
            catalog_refresh_minutes: 30,
            request_timeout_seconds: 600,
        }
    }
}

/// key 的展示形式：只露最后 4 位，空 key 显示「未填写」。
pub fn mask_key(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return "未填写".to_string();
    }
    let tail: String = k
        .chars()
        .skip(k.chars().count().saturating_sub(4))
        .collect();
    format!("••••{tail}")
}

/// 代理地址的展示形式：URL 里嵌的账号密码不显示。
pub fn mask_proxy(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() {
        return "未配置".to_string();
    }
    match u.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.rsplit('@').next().unwrap_or(rest);
            format!("{scheme}://{host}")
        }
        None => u.rsplit('@').next().unwrap_or(u).to_string(),
    }
}

/// 开箱即用的两个组：免费池与 DeepSeek。
pub fn default_groups() -> Vec<GroupConfig> {
    vec![
        GroupConfig {
            id: "free".to_string(),
            name: "Auto Free".to_string(),
            note: "所有免费模型，自动跟随目录".to_string(),
            members: vec!["free:*".to_string()],
            routing: Routing::FreeCheap,
            stays: Stays::Session,
            ..Default::default()
        },
        GroupConfig {
            id: "deepseek".to_string(),
            name: "DeepSeek".to_string(),
            note: "所有 DeepSeek 模型".to_string(),
            members: vec!["*deepseek*".to_string()],
            routing: Routing::Cheap,
            stays: Stays::Session,
            ..Default::default()
        },
    ]
}

impl GatewayConfig {
    /// `%LOCALAPPDATA%\opencode-fastip\gateway.json`。
    pub fn path() -> PathBuf {
        crate::config::Config::data_dir().join("gateway.json")
    }

    /// 读配置；文件不存在时返回默认值并写出一份，便于用户直接改。
    pub fn load_or_create() -> Self {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("gateway.json 解析失败（用默认值）: {e}");
                Self::default()
            }),
            Err(_) => {
                let cfg = Self::default();
                let _ = cfg.save();
                cfg
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(p, text)
    }

    /// 校验并夹紧；返回被修正的字段。
    pub fn sanitize(&mut self) -> Vec<&'static str> {
        let mut fixed = Vec::new();
        if self.listen.trim().is_empty() {
            self.listen = DEFAULT_LISTEN.to_string();
            fixed.push("listen");
        }
        if self.upstream_base.trim().is_empty() {
            self.upstream_base = DEFAULT_UPSTREAM.to_string();
            fixed.push("upstream_base");
        }
        self.provider = GroupConfig::slug(&self.provider);
        if self.provider.is_empty() {
            self.provider = DEFAULT_PROVIDER.to_string();
            fixed.push("provider");
        }
        if self.catalog_refresh_minutes < 1 {
            self.catalog_refresh_minutes = 30;
            fixed.push("catalog_refresh_minutes");
        }
        if self.request_timeout_seconds < 10 {
            self.request_timeout_seconds = 600;
            fixed.push("request_timeout_seconds");
        }
        // 组的 id 与小写、去重
        let mut seen = std::collections::BTreeSet::new();
        self.groups.retain_mut(|g| {
            if g.id.trim().is_empty() {
                g.id = GroupConfig::slug(&g.name);
            }
            g.id = g.id.trim().to_ascii_lowercase();
            if g.name.trim().is_empty() {
                g.name = g.id.clone();
            }
            g.members.retain(|m| !m.trim().is_empty());
            g.members.dedup();
            if g.id.is_empty() || g.members.is_empty() || !seen.insert(g.id.clone()) {
                return false;
            }
            true
        });
        fixed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_two_groups_and_point_at_opencode_go() {
        let c = GatewayConfig::default();
        assert_eq!(c.listen, "127.0.0.1:8787");
        assert!(c.upstream_base.contains("opencode.ai"));
        assert_eq!(c.provider, "laputa");
        let ids: Vec<_> = c.groups.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["free", "deepseek"]);
        assert_eq!(c.groups[0].members, ["free:*"]);
        assert_eq!(c.groups[1].routing, Routing::Cheap);
    }

    #[test]
    fn slug_makes_ids() {
        assert_eq!(GroupConfig::slug("Auto Free"), "auto-free");
        assert_eq!(GroupConfig::slug("  DeepSeek  "), "deepseek");
        assert_eq!(GroupConfig::slug("a--b__c"), "a-b-c");
        assert_eq!(GroupConfig::slug("中文"), "");
    }

    #[test]
    fn proxy_mode_auto_follows_limited_regions() {
        let mut p = ProxyConfig {
            url: "http://127.0.0.1:7890".into(),
            ..Default::default()
        };
        assert!(p.use_proxy("muse-spark-1.3-contributor", None, true));
        assert!(!p.use_proxy("deepseek-v4.1-flash", None, false));

        p.models.insert("gpt-6-luna".into(), ProxyMode::Proxy);
        assert!(p.use_proxy("gpt-6-luna", None, false));

        p.models.insert("group/deepseek".into(), ProxyMode::Direct);
        assert!(!p.use_proxy("deepseek-v4-pro", Some("deepseek"), true));

        p.url.clear();
        assert!(!p.use_proxy("muse-spark-1.3-contributor", None, true));
    }

    #[test]
    fn sanitize_drops_empty_and_duplicate_groups() {
        let mut c = GatewayConfig {
            groups: vec![
                GroupConfig {
                    id: "Free".into(),
                    name: "Free".into(),
                    members: vec!["free:*".into(), " ".into()],
                    ..Default::default()
                },
                GroupConfig {
                    id: "free".into(),
                    name: "dup".into(),
                    members: vec!["x".into()],
                    ..Default::default()
                },
                GroupConfig {
                    id: "empty".into(),
                    name: "empty".into(),
                    members: vec![],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        c.sanitize();
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.groups[0].id, "free");
        assert_eq!(c.groups[0].members, ["free:*"]);
    }

    #[test]
    fn mask_key_hides_all_but_tail() {
        assert_eq!(mask_key(""), "未填写");
        assert_eq!(mask_key("   "), "未填写");
        assert_eq!(mask_key("oc_sk_1234567890ab"), "••••90ab");
        assert_eq!(mask_key("abc"), "••••abc");
    }

    #[test]
    fn mask_proxy_hides_credentials() {
        assert_eq!(mask_proxy(""), "未配置");
        assert_eq!(mask_proxy("http://127.0.0.1:7892"), "http://127.0.0.1:7892");
        assert_eq!(
            mask_proxy("socks5h://user:secret@frp.example.com:53833"),
            "socks5h://frp.example.com:53833"
        );
    }

    #[test]
    fn config_round_trips_through_json() {
        let c = GatewayConfig::default();
        let text = serde_json::to_string(&c).unwrap();
        let back: GatewayConfig = serde_json::from_str(&text).unwrap();
        assert_eq!(back.listen, c.listen);
        assert_eq!(back.groups.len(), 2);
    }

    #[test]
    fn unknown_fields_are_tolerated() {
        let c: GatewayConfig = serde_json::from_str(r#"{"enabled":false,"future":1}"#).unwrap();
        assert!(!c.enabled);
        assert_eq!(c.listen, DEFAULT_LISTEN);
    }
}
