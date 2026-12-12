//! 网关配置：`gateway.json`。
//!
//! 与主配置分开：网关有自己的监听地址、上游 key、代理与路由组，
//! 不懂网关的用户不会在 `config.json` 里看到这些。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 默认上游（OpenCode Go 的 OpenAI 兼容入口）。
pub const DEFAULT_UPSTREAM: &str = "https://opencode.ai/inference/go/v1";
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
    /// 只用免费模型（不免费的成员直接剔除），按价格排序。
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
    /// 所有策略（界面里循环切换用）。
    pub const ALL: [Self; 10] = [
        Self::Order,
        Self::Free,
        Self::FreeCheap,
        Self::Expiring,
        Self::Cheap,
        Self::Fast,
        Self::Smart,
        Self::Weight,
        Self::Rotate,
        Self::Manual,
    ];

    /// 下一个策略（循环）。
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|x| *x == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Order => "按顺序",
            Self::Free => "免费优先",
            Self::FreeCheap => "仅免费",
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

impl ProxyMode {
    /// 所有模式（界面里循环切换用）。
    pub const ALL: [Self; 3] = [Self::Auto, Self::Proxy, Self::Direct];

    /// 下一个模式（循环）。
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|x| *x == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "仅区域受限模型",
            Self::Proxy => "所有模型",
            Self::Direct => "不用代理",
        }
    }
}

/// 代理设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    /// 代理地址，如 `http://127.0.0.1:7892` 或 `socks5h://host:1080`；空表示没有代理。
    pub url: String,
    /// 代理认证用户名；空表示不认证（也可以把 `user:pass@` 写进地址）。
    #[serde(default)]
    pub username: String,
    /// 代理认证密码；空表示无密码。
    #[serde(default)]
    pub password: String,
    /// 区域受限模型（上游 `/v1/models` 的 `go.limited_regions`）怎么走。
    pub limited_regions: ProxyMode,
    /// 按模型覆盖：`模型 id` 或 `group/<id>` → 模式。
    pub models: BTreeMap<String, ProxyMode>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            username: String::new(),
            password: String::new(),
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

    /// 构建上游 client 用到的参数：改范围/模型覆盖不需要重建客户端。
    pub fn client_params(&self) -> (&str, &str, &str) {
        (
            self.url.trim(),
            self.username.as_str(),
            self.password.as_str(),
        )
    }

    /// 这个模型该走代理吗？`limited` 是上游说的区域受限。
    pub fn use_proxy(&self, model: &str, group: Option<&str>, limited: bool) -> bool {
        if !self.available() {
            return false;
        }
        // 按模型覆盖里写 `auto` 表示不覆盖，回落到作用域设置（与 UI 的循环语义一致）。
        match self.lookup(model, group) {
            Some(ProxyMode::Proxy) => return true,
            Some(ProxyMode::Direct) => return false,
            Some(ProxyMode::Auto) | None => {}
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

/// 默认协议优先顺序（最常用的在最前）。
pub fn default_protocol_priority() -> Vec<String> {
    ["chat-completions", "responses", "messages"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// 网关认识的协议名。
pub const KNOWN_PROTOCOLS: [&str; 3] = ["chat-completions", "responses", "messages"];

/// 一个路由组。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupConfig {
    /// id，agent 以 `group/<id>` 选择它。
    pub id: String,
    /// 显示名。
    pub name: String,
    /// 是否对下游提供（停用后不列出、请求 404）。
    pub enabled: bool,
    /// 备注，显示在名字下。
    pub note: String,
    /// 成员：模型 id，或模式（`*` glob、`free:*`、`re:...`）。
    pub members: Vec<String>,
    /// 停用的成员：仍留在 `members` 里占位，但不参与选路与模型聚合。
    #[serde(default)]
    pub disabled_members: Vec<String>,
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
            enabled: true,
            note: String::new(),
            members: Vec::new(),
            disabled_members: Vec::new(),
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

    /// 成员是否启用（不在停用清单里）。
    pub fn member_enabled(&self, member: &str) -> bool {
        !self.disabled_members.iter().any(|m| m == member)
    }

    /// 启用或停用成员；停用只做标记，不把它从 `members` 里移走。
    pub fn set_member_enabled(&mut self, member: &str, enabled: bool) {
        if enabled {
            self.disabled_members.retain(|m| m != member);
        } else if !self.disabled_members.iter().any(|m| m == member) {
            self.disabled_members.push(member.to_string());
        }
    }

    /// 删除成员，同时清掉它的停用标记。
    pub fn remove_member(&mut self, member: &str) {
        self.members.retain(|m| m != member);
        self.disabled_members.retain(|m| m != member);
    }

    /// 添加成员；已存在（哪怕被停用）就重新启用，返回是否真的追加了。
    pub fn add_member(&mut self, member: String) -> bool {
        let member = member.trim().to_string();
        if member.is_empty() {
            return false;
        }
        if let Some(existing) = self.members.iter().find(|m| *m == &member).cloned() {
            self.set_member_enabled(&existing, true);
            return false;
        }
        self.members.push(member);
        true
    }

    /// 把 `from` 位置的成员移到 `to`（越界夹到合法范围），返回是否有变化。
    pub fn move_member(&mut self, from: usize, to: usize) -> bool {
        if from >= self.members.len() {
            return false;
        }
        let to = to.min(self.members.len() - 1);
        if to == from {
            return false;
        }
        let member = self.members.remove(from);
        self.members.insert(to, member);
        true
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
    /// 协议优先顺序（如 `chat-completions`、`responses`、`messages`）。
    pub protocol_priority: Vec<String>,
    /// 代理。
    pub proxy: ProxyConfig,
    /// 路由组。
    pub groups: Vec<GroupConfig>,
    /// 直连模型里对下游启用的那些（不经过组的模型 id）。
    pub enabled_models: Vec<String>,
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
            protocol_priority: default_protocol_priority(),
            proxy: ProxyConfig::default(),
            groups: default_groups(),
            enabled_models: Vec::new(),
            catalog_refresh_minutes: 30,
            request_timeout_seconds: 600,
        }
    }
}

/// key 的展示形式：只露最后 4 位，掩码点数跟随 key 长度（至少 4、至多 32），
/// 这样预览的宽度能反映 key 有多长；空 key 显示「未填写」。
pub fn mask_key(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return "未填写".to_string();
    }
    let n = k.chars().count();
    let tail: String = k
        .chars()
        .skip(n.saturating_sub(4))
        .collect();
    let dots = n.saturating_sub(4).clamp(4, 32);
    format!("{}{tail}", "•".repeat(dots))
}

/// 生成一个随机客户端 key（`sk-` + 32 位十六进制，来自系统随机数）。
pub fn generate_key() -> String {
    use std::fmt::Write;

    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        // 系统随机数不可用时兜底：时间 + pid + 地址的哈希扩散，避免 panic。
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        crate::log::now_ms().hash(&mut h);
        std::process::id().hash(&mut h);
        (&bytes as *const u8 as usize).hash(&mut h);
        let mut x = h.finish();
        for b in bytes.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x & 0xff) as u8;
        }
    }
    let mut out = String::with_capacity(3 + bytes.len() * 2);
    out.push_str("sk-");
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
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

/// 开箱即用的两个组：免费池与 DeepSeek V4.1 Flash。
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
            id: "deepseek-flash".to_string(),
            name: "DeepSeek Flash".to_string(),
            note: "只用 deepseek-v4.1-flash".to_string(),
            members: vec!["deepseek-v4.1-flash".to_string()],
            routing: Routing::Order,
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

    /// 这个路由组对下游提供吗？
    pub fn group_enabled(&self, id: &str) -> bool {
        self.groups.iter().any(|g| g.id == id && g.enabled)
    }

    /// 这个直连模型对下游提供吗？
    pub fn model_enabled(&self, id: &str) -> bool {
        self.enabled_models.iter().any(|m| m == id)
    }

    /// 读配置；文件不存在时返回默认值并写出一份，便于用户直接改。
    ///
    /// 解析失败时先把原文件原样留一份 `.broken` 再回默认值；读失败（权限/占用）
    /// 只回内存默认值、绝不覆盖原文件，避免暂时性 IO 错误把完好配置冲掉。
    pub fn load_or_create() -> Self {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("gateway.json 解析失败（用默认值）: {e}");
                let broken = p.with_extension("json.broken");
                let _ = std::fs::copy(&p, &broken);
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Self::default();
                let _ = cfg.save();
                cfg
            }
            Err(e) => {
                log::warn!("gateway.json 读取失败（用默认值、不覆盖原文件）: {e}");
                Self::default()
            }
        }
    }

    /// 原子保存：写临时文件 + rename，崩溃不会留下半截 `gateway.json`。
    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self)?;
        hosts_core::write_atomic(&p, &text)
    }

    /// 校验并夹紧；返回被修正的字段。
    pub fn sanitize(&mut self) -> Vec<&'static str> {
        let mut fixed = Vec::new();
        self.listen = self.listen.trim().to_string();
        if self.listen.is_empty() {
            self.listen = DEFAULT_LISTEN.to_string();
            fixed.push("listen");
        }
        self.upstream_base = self.upstream_base.trim().to_string();
        if self.upstream_base.is_empty() {
            self.upstream_base = DEFAULT_UPSTREAM.to_string();
            fixed.push("upstream_base");
        }
        self.provider = GroupConfig::slug(&self.provider);
        if self.provider.is_empty() {
            self.provider = DEFAULT_PROVIDER.to_string();
            fixed.push("provider");
        }
        self.protocol_priority = {
            let mut seen = std::collections::BTreeSet::new();
            let kept: Vec<String> = self
                .protocol_priority
                .iter()
                .map(|p| p.trim().to_string())
                .filter(|p| KNOWN_PROTOCOLS.contains(&p.as_str()) && seen.insert(p.clone()))
                .collect();
            if kept.is_empty() {
                fixed.push("protocol_priority");
                default_protocol_priority()
            } else {
                kept
            }
        };
        if self.catalog_refresh_minutes < 1 {
            self.catalog_refresh_minutes = 30;
            fixed.push("catalog_refresh_minutes");
        }
        if self.request_timeout_seconds < 10 {
            self.request_timeout_seconds = 600;
            fixed.push("request_timeout_seconds");
        }
        // 代理：地址与用户名去空白；密码原样保留（空格可能是密码的一部分）。
        self.proxy.url = self.proxy.url.trim().to_string();
        self.proxy.username = self.proxy.username.trim().to_string();
        self.proxy.models = self
            .proxy
            .models
            .iter()
            .map(|(k, v)| (k.trim().to_string(), *v))
            .filter(|(k, _)| !k.is_empty())
            .collect();
        // 直连模型：去空白、去重（顺序保留）
        self.enabled_models = {
            let mut seen = std::collections::BTreeSet::new();
            self.enabled_models
                .iter()
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty() && seen.insert(m.clone()))
                .collect()
        };
        // 组的 id 先 slug 成规范形式（小写、标点变 `-`），再去重
        let mut seen = std::collections::BTreeSet::new();
        self.groups.retain_mut(|g| {
            g.id = GroupConfig::slug(&g.id);
            if g.id.is_empty() {
                g.id = GroupConfig::slug(&g.name);
            }
            if g.name.trim().is_empty() {
                g.name = g.id.clone();
            }
            // 成员去重保序（`dedup` 只去相邻重复，不够用）：先去空白再按集合去重。
            let mut member_seen = std::collections::BTreeSet::new();
            g.members = g
                .members
                .iter()
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty() && member_seen.insert(m.clone()))
                .collect();
            let mut disabled_seen = std::collections::BTreeSet::new();
            g.disabled_members = g
                .disabled_members
                .iter()
                .map(|m| m.trim().to_string())
                .filter(|m| g.members.contains(m) && disabled_seen.insert(m.clone()))
                .collect();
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
        assert_eq!(ids, ["free", "deepseek-flash"]);
        assert_eq!(c.groups[0].members, ["free:*"]);
        assert_eq!(c.groups[1].name, "DeepSeek Flash");
        assert_eq!(c.groups[1].members, ["deepseek-v4.1-flash"]);
        assert_eq!(c.groups[1].routing, Routing::Order);
        assert!(c.groups.iter().all(|g| g.enabled), "组默认启用");
        assert!(c.enabled_models.is_empty(), "直连模型默认一个都不启用");
    }

    #[test]
    fn enabled_helpers_follow_the_config() {
        let mut c = GatewayConfig::default();
        assert!(c.group_enabled("free"));
        assert!(!c.group_enabled("nope"));
        assert!(!c.model_enabled("gpt-6-luna"));

        c.groups[0].enabled = false;
        c.enabled_models.push("gpt-6-luna".into());
        assert!(!c.group_enabled("free"));
        assert!(c.model_enabled("gpt-6-luna"));
    }

    #[test]
    fn sanitize_cleans_enabled_models() {
        let mut c = GatewayConfig {
            enabled_models: vec![
                " a ".into(),
                "a".into(),
                "".into(),
                "b".into(),
            ],
            ..Default::default()
        };
        c.sanitize();
        assert_eq!(c.enabled_models, ["a", "b"]);
    }

    #[test]
    fn member_list_can_move_toggle_and_remove() {
        let mut g = GroupConfig {
            members: vec!["a".into(), "b".into(), "c".into()],
            ..Default::default()
        };
        assert!(g.member_enabled("b"));
        g.set_member_enabled("b", false);
        assert!(!g.member_enabled("b"));
        assert_eq!(g.members, ["a", "b", "c"], "停用不挪位置");
        assert!(g.move_member(2, 0));
        assert_eq!(g.members, ["c", "a", "b"]);
        assert!(!g.move_member(9, 0));
        assert!(!g.add_member(" b ".into()), "已存在只是重新启用");
        assert!(g.member_enabled("b"));
        assert_eq!(g.members, ["c", "a", "b"]);
        assert!(g.add_member("d".into()));
        g.remove_member("b");
        assert_eq!(g.members, ["c", "a", "d"]);
        assert!(g.disabled_members.is_empty());
    }

    #[test]
    fn sanitize_drops_stale_disabled_markers() {
        let mut c = GatewayConfig {
            groups: vec![GroupConfig {
                id: "g".into(),
                members: vec!["a".into(), "b".into()],
                disabled_members: vec![" b ".into(), "b".into(), "gone".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        c.sanitize();
        assert_eq!(c.groups[0].disabled_members, ["b"]);
    }

    #[test]
    fn slug_makes_ids() {
        assert_eq!(GroupConfig::slug("Auto Free"), "auto-free");
        assert_eq!(GroupConfig::slug("  DeepSeek  "), "deepseek");
        assert_eq!(GroupConfig::slug("a--b__c"), "a-b-c");
        assert_eq!(GroupConfig::slug("中文"), "");
    }

    #[test]
    fn proxy_mode_cycles_and_labels() {
        assert_eq!(ProxyMode::Auto.next(), ProxyMode::Proxy);
        assert_eq!(ProxyMode::Proxy.next(), ProxyMode::Direct);
        assert_eq!(ProxyMode::Direct.next(), ProxyMode::Auto);
        assert_eq!(ProxyMode::Auto.label(), "仅区域受限模型");
        assert_eq!(ProxyMode::Proxy.label(), "所有模型");
        assert_eq!(ProxyMode::Direct.label(), "不用代理");
    }

    #[test]
    fn proxy_credentials_default_empty_and_round_trip() {
        let mut c = GatewayConfig::default();
        assert_eq!(c.proxy.username, "");
        assert_eq!(c.proxy.password, "");
        c.proxy.url = "socks5h://host:1080".into();
        c.proxy.username = "u".into();
        c.proxy.password = "p".into();
        c.sanitize();
        assert_eq!(
            c.proxy.client_params(),
            ("socks5h://host:1080", "u", "p")
        );
        let text = serde_json::to_string(&c).unwrap();
        let back: GatewayConfig = serde_json::from_str(&text).unwrap();
        assert_eq!(back.proxy, c.proxy);
        // 老配置没有这两个字段也能读
        let old: ProxyConfig = serde_json::from_str(
            r#"{"url":"http://127.0.0.1:7890","limited_regions":"proxy"}"#,
        )
        .unwrap();
        assert_eq!(old.username, "");
        assert_eq!(old.password, "");
        assert!(old.use_proxy("any-model", None, false));
    }

    #[test]
    fn sanitize_trims_proxy_fields() {
        let mut c = GatewayConfig {
            proxy: ProxyConfig {
                url: "  socks5h://host:1080  ".into(),
                username: "  user  ".into(),
                password: "  p a s s  ".into(),
                models: [(" bad ".into(), ProxyMode::Proxy)].into_iter().collect(),
                ..Default::default()
            },
            ..Default::default()
        };
        c.sanitize();
        assert_eq!(c.proxy.url, "socks5h://host:1080");
        assert_eq!(c.proxy.username, "user");
        assert_eq!(c.proxy.password, "  p a s s  ", "密码不裁剪");
        assert!(c.proxy.models.contains_key("bad"));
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
        assert_eq!(mask_key("oc_sk_1234567890ab"), format!("{}90ab", "•".repeat(14)));
        assert_eq!(mask_key("abc"), "••••abc");
        // 掩码点数封顶 32，再长也不会把行撑爆
        let long = "x".repeat(80);
        assert_eq!(mask_key(&long), format!("{}xxxx", "•".repeat(32)));
    }

    #[test]
    fn generate_key_is_random_and_prefixed() {
        let a = generate_key();
        let b = generate_key();
        assert!(a.starts_with("sk-"));
        assert_eq!(a.len(), 35);
        assert!(a[3..].chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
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
