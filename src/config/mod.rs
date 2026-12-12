//! 配置：结构与默认值。

pub mod store;

use std::path::PathBuf;

/// 默认探测域名。
pub const DEFAULT_PROBE_DOMAIN: &str = "opencode.ai";

/// 默认机房优先级。
pub const DEFAULT_COLOS: &[&str] = &["SIN", "NRT", "HKG", "TPE", "ICN"];

/// 默认要改写的域名。
pub const DEFAULT_HOSTS_ENTRIES: &[&str] = &["opencode.ai", "www.opencode.ai", "api.opencode.ai"];

/// 用户配置。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    /// 结构版本，便于以后迁移。
    pub version: u32,
    /// 总开关。
    pub enabled: bool,
    /// 用哪个域名去问 colo（SNI 与 Host）。
    pub probe_domain: String,
    /// 要写进 hosts 的域名列表。
    pub hosts_entries: Vec<String>,
    /// 检测间隔（分钟）。
    pub interval_minutes: u32,
    /// 守护模式：决策通过后自动应用，不再询问。
    pub guard_mode: bool,
    /// 自动优选：开启后启动时先测一轮，此后按间隔周期检测（守护模式下自动写 hosts）。
    /// 关闭（默认）时启动不检测、也不调度周期检测，只有手动点「检测」才跑，应用重心在网关。
    pub auto_probe: bool,
    /// 机房优先级（有序）。空表示不限机房。
    pub colos: Vec<String>,
    /// 自定义网段（空表示用内置 15 段）。
    pub custom_ranges: Vec<String>,
    /// 额外候选 IP。
    pub custom_ips: Vec<String>,

    /// 粗筛超时（毫秒）。
    pub coarse_timeout_ms: u64,
    /// worker 数。
    pub coarse_concurrency: usize,
    /// 进入精测的候选数。
    pub fine_top_k: usize,
    /// HTTP 首字节耗时上限（EMA），超过视为不合格。旧配置名 `max_tls_ms` 自动兼容。
    #[serde(alias = "max_tls_ms")]
    pub max_ttfb_ms: u32,
    /// 精测轮数（多轮取中位数 + EMA + 抖动）。
    pub probe_rounds: u8,
    /// EMA 权重：新样本占比，越大越跟手。
    pub ema_alpha: f64,
    /// 抖动上限（TTFB 极差），超过视为线路不稳。
    pub max_jitter_ms: u32,
    /// 前 N 名额外做一次真实上游 API 延迟探测；0 表示关闭。
    /// 只测 `/inference/go/v1/models`，不带模型推理噪声。
    pub api_top_k: usize,
    /// 每个候选跑几轮 API 探测（取中位数）。
    pub api_rounds: u8,
    /// 端到端校验用的免费模型（最终选出的 IP 跑一次 chat）。
    pub api_probe_model: String,
    /// 明显更优后还要连续几轮复测确认才真正写入。
    pub switch_confirm: u32,

    /// 显著更优才切换：比例门槛。
    pub switch_ratio: f64,
    /// 显著更优才切换：绝对毫秒门槛。
    pub switch_min_ms: u32,
    /// 超过这个延迟即判定劣化。
    pub degrade_ms: u32,
    /// 两次实际写入的最短间隔（分钟）。
    pub min_switch_interval_minutes: u32,
    /// 连续多少次劣化才强制切换。
    pub consecutive_bad: u32,

    /// 手动应用前是否确认。
    pub confirm_before_apply: bool,
    /// 界面动效（页面切换、指示器滑动等）。
    pub ui_animations: bool,
    /// 开机自启。
    pub launch_at_login: bool,
    /// 日志保留天数。
    pub log_keep_days: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            enabled: true,
            probe_domain: DEFAULT_PROBE_DOMAIN.to_string(),
            hosts_entries: DEFAULT_HOSTS_ENTRIES.iter().map(|s| s.to_string()).collect(),
            interval_minutes: 30,
            guard_mode: true,
            auto_probe: false,
            colos: DEFAULT_COLOS.iter().map(|s| s.to_string()).collect(),
            custom_ranges: Vec::new(),
            custom_ips: Vec::new(),

            coarse_timeout_ms: 800,
            coarse_concurrency: 32,
            // M1 实测：64 个精测能拿到约 16 个 colo，合格 9 个
            fine_top_k: 64,
            max_ttfb_ms: 400,
            probe_rounds: 3,
            ema_alpha: 0.4,
            max_jitter_ms: 150,
            api_top_k: 5,
            api_rounds: 2,
            api_probe_model: "subq-savant-1.4-free".to_string(),
            switch_confirm: 2,

            switch_ratio: 0.15,
            switch_min_ms: 12,
            // 必须低于 max_ttfb_ms+抖动折半的可达分数上限，否则劣化判定永不触发
            // （旧值 800 配默认 max_ttfb 400 就是死代码）。
            degrade_ms: 350,
            min_switch_interval_minutes: 30,
            consecutive_bad: 2,

            confirm_before_apply: true,
            ui_animations: true,
            launch_at_login: false,
            log_keep_days: 7,
        }
    }
}

impl Config {
    /// 校验并夹紧到合理范围；返回被修正的字段名。
    pub fn sanitize(&mut self) -> Vec<&'static str> {
        let mut fixed = Vec::new();

        if self.interval_minutes < 5 {
            self.interval_minutes = 5;
            fixed.push("interval_minutes");
        }
        if self.interval_minutes > 10_080 {
            // 一周上限：防止手改配置后 `interval * 60` 一类计算溢出、或间隔大到实际永不探测。
            self.interval_minutes = 10_080;
            fixed.push("interval_minutes");
        }
        if self.max_ttfb_ms == 0 {
            self.max_ttfb_ms = 400;
            fixed.push("max_ttfb_ms");
        }
        if self.degrade_ms > self.max_ttfb_ms {
            // 劣化阈值高于候选分数上限时永远达不到，夹到与上限一致。
            self.degrade_ms = self.max_ttfb_ms;
            fixed.push("degrade_ms");
        }
        if self.coarse_concurrency == 0 || self.coarse_concurrency > 128 {
            self.coarse_concurrency = 32;
            fixed.push("coarse_concurrency");
        }
        if self.fine_top_k == 0 || self.fine_top_k > 512 {
            self.fine_top_k = 64;
            fixed.push("fine_top_k");
        }
        if self.coarse_timeout_ms < 100 || self.coarse_timeout_ms > 5000 {
            self.coarse_timeout_ms = 800;
            fixed.push("coarse_timeout_ms");
        }
        if !(0.0..=1.0).contains(&self.switch_ratio) {
            self.switch_ratio = 0.15;
            fixed.push("switch_ratio");
        }
        if !(1..=8).contains(&self.probe_rounds) {
            self.probe_rounds = 3;
            fixed.push("probe_rounds");
        }
        if !(0.05..=0.95).contains(&self.ema_alpha) {
            self.ema_alpha = 0.4;
            fixed.push("ema_alpha");
        }
        if !(10..=1000).contains(&self.max_jitter_ms) {
            self.max_jitter_ms = 150;
            fixed.push("max_jitter_ms");
        }
        if self.api_top_k > 32 {
            self.api_top_k = 5;
            fixed.push("api_top_k");
        }
        if !(1..=5).contains(&self.api_rounds) {
            self.api_rounds = 2;
            fixed.push("api_rounds");
        }
        self.api_probe_model = self.api_probe_model.trim().to_string();
        if self.api_probe_model.is_empty() {
            self.api_probe_model = "subq-savant-1.4-free".to_string();
            fixed.push("api_probe_model");
        }
        if !(1..=5).contains(&self.switch_confirm) {
            self.switch_confirm = 2;
            fixed.push("switch_confirm");
        }
        if self.hosts_entries.is_empty() {
            self.hosts_entries = DEFAULT_HOSTS_ENTRIES.iter().map(|s| s.to_string()).collect();
            fixed.push("hosts_entries");
        }
        if self.probe_domain.trim().is_empty() {
            self.probe_domain = DEFAULT_PROBE_DOMAIN.to_string();
            fixed.push("probe_domain");
        }
        // 机房码统一大写
        for c in &mut self.colos {
            *c = c.trim().to_ascii_uppercase();
        }
        self.colos.retain(|c| c.len() == 3 && c.chars().all(|ch| ch.is_ascii_uppercase()));
        // 域名统一小写去空白，并限制在固定策略内
        self.probe_domain = self.probe_domain.trim().to_ascii_lowercase();
        if !hosts_core::is_pinned_domain(&self.probe_domain) {
            self.probe_domain = DEFAULT_PROBE_DOMAIN.to_string();
            fixed.push("probe_domain");
        }
        for d in &mut self.hosts_entries {
            *d = d.trim().to_ascii_lowercase();
        }
        self.hosts_entries.retain(|d| !d.is_empty());
        // 全局去重保序（`dedup` 只处理相邻重复，非相邻重复会穿过校验在 helper 里被拒）。
        let mut seen_domains = std::collections::BTreeSet::new();
        self.hosts_entries
            .retain(|d| seen_domains.insert(d.clone()));
        let before = self.hosts_entries.len();
        self.hosts_entries.retain(|d| hosts_core::is_pinned_domain(d));
        if self.hosts_entries.len() != before {
            fixed.push("hosts_entries");
        }
        if self.hosts_entries.is_empty() {
            self.hosts_entries = DEFAULT_HOSTS_ENTRIES.iter().map(|s| s.to_string()).collect();
            fixed.push("hosts_entries");
        }

        fixed
    }

    /// 本工具的配置目录：`%LOCALAPPDATA%\opencode-fastip`。
    ///
    /// 不用 `data_dir()`：M0 实测它在 `cargo run` 下返回 `Roaming\default`，
    /// 而计划任务要读的 `pending.json` 必须两种形态都可预测。
    /// 环境变量缺失/为空时回落到 USERPROFILE 下的同名结构，而不是临时目录
    /// （临时目录会被系统清理、且不同启动上下文会指向不同位置造成双写）。
    pub fn data_dir() -> PathBuf {
        fn env_nonempty(key: &str) -> Option<std::ffi::OsString> {
            std::env::var_os(key).filter(|v| !v.is_empty())
        }
        if let Some(v) = env_nonempty("LOCALAPPDATA") {
            return PathBuf::from(v).join("opencode-fastip");
        }
        if let Some(v) = env_nonempty("USERPROFILE") {
            return PathBuf::from(v)
                .join("AppData")
                .join("Local")
                .join("opencode-fastip");
        }
        if let Some(v) = env_nonempty("HOME") {
            return PathBuf::from(v)
                .join(".local")
                .join("share")
                .join("opencode-fastip");
        }
        std::env::temp_dir().join("opencode-fastip")
    }

    /// `config.json` 的完整路径。
    pub fn path() -> PathBuf {
        Self::data_dir().join("config.json")
    }

    /// 检测间隔。
    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.interval_minutes as u64 * 60)
    }

    /// 最短切换间隔。
    pub fn min_switch_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.min_switch_interval_minutes as u64 * 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let c = Config::default();
        assert_eq!(c.probe_domain, "opencode.ai");
        assert_eq!(c.colos, vec!["SIN", "NRT", "HKG", "TPE", "ICN"]);
        assert_eq!(c.fine_top_k, 64);
        assert!(c.guard_mode);
        assert!(!c.auto_probe, "自动优选默认关：网关优先，启动不检测、不自动改 hosts");
        assert!(c.confirm_before_apply);
        assert!(c.ui_animations, "动效默认开");
        assert_eq!(c.probe_rounds, 3);
        assert!((c.ema_alpha - 0.4).abs() < f64::EPSILON);
        assert_eq!(c.max_jitter_ms, 150);
        assert_eq!(c.switch_confirm, 2);
        assert_eq!(c.interval().as_secs(), 1800);
    }

    #[test]
    fn sanitize_clamps_out_of_range() {
        let mut c = Config {
            interval_minutes: 0,
            coarse_concurrency: 999,
            fine_top_k: 0,
            coarse_timeout_ms: 1,
            switch_ratio: 2.0,
            probe_rounds: 99,
            ema_alpha: f64::NAN,
            max_jitter_ms: 0,
            switch_confirm: 0,
            ..Default::default()
        };
        let fixed = c.sanitize();
        assert!(fixed.contains(&"interval_minutes"));
        assert!(fixed.contains(&"coarse_concurrency"));
        assert!(fixed.contains(&"fine_top_k"));
        assert!(fixed.contains(&"coarse_timeout_ms"));
        assert!(fixed.contains(&"switch_ratio"));
        assert!(fixed.contains(&"probe_rounds"));
        assert!(fixed.contains(&"ema_alpha"));
        assert!(fixed.contains(&"max_jitter_ms"));
        assert!(fixed.contains(&"switch_confirm"));
        assert_eq!(c.interval_minutes, 5);
        assert_eq!(c.coarse_concurrency, 32);
        assert_eq!(c.fine_top_k, 64);
        assert_eq!(c.coarse_timeout_ms, 800);
        assert_eq!(c.switch_ratio, 0.15);
        assert_eq!(c.probe_rounds, 3);
        assert!((c.ema_alpha - 0.4).abs() < f64::EPSILON);
        assert_eq!(c.max_jitter_ms, 150);
        assert_eq!(c.switch_confirm, 2);
    }

    #[test]
    fn old_max_tls_ms_config_still_loads() {
        let old = r#"{"max_tls_ms": 500}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert_eq!(c.max_ttfb_ms, 500);
    }

    #[test]
    fn sanitize_normalizes_colos_and_domains() {
        let mut c = Config {
            colos: vec!["sin".into(), " NRT ".into(), "toolong".into(), "H1".into()],
            hosts_entries: vec![
                " OpenCode.AI ".into(),
                "".into(),
                "opencode.ai".into(),
                "www.opencode.ai".into(),
            ],
            ..Default::default()
        };
        c.sanitize();
        assert_eq!(c.colos, vec!["SIN", "NRT"]);
        assert_eq!(c.hosts_entries, vec!["opencode.ai", "www.opencode.ai"]);
    }

    #[test]
    fn sanitize_drops_domains_outside_pinned_policy() {
        let mut c = Config {
            probe_domain: "evil.example".into(),
            hosts_entries: vec!["evil.example".into(), "api.opencode.ai".into()],
            ..Default::default()
        };
        let fixed = c.sanitize();
        assert_eq!(c.probe_domain, "opencode.ai");
        assert_eq!(c.hosts_entries, vec!["api.opencode.ai"]);
        assert!(fixed.contains(&"probe_domain"));
        assert!(fixed.contains(&"hosts_entries"));
    }

    #[test]
    fn empty_essentials_are_restored() {
        let mut c = Config {
            hosts_entries: vec![],
            probe_domain: "   ".into(),
            ..Default::default()
        };
        let fixed = c.sanitize();
        assert!(fixed.contains(&"hosts_entries"));
        assert!(fixed.contains(&"probe_domain"));
        assert!(!c.hosts_entries.is_empty());
        assert_eq!(c.probe_domain, "opencode.ai");
    }

    #[test]
    fn unknown_fields_do_not_break_loading() {
        // serde(default) + 未知字段应被忽略
        let json = r#"{"version":1,"interval_minutes":15,"future_field":true}"#;
        let c: Config = serde_json::from_str(json).expect("应能容忍未知字段");
        assert_eq!(c.interval_minutes, 15);
        assert_eq!(c.fine_top_k, 64, "缺省字段应取默认值");
    }

    #[test]
    fn partial_json_fills_defaults() {
        let json = r#"{"colos":["LAX"]}"#;
        let c: Config = serde_json::from_str(json).unwrap();
        assert_eq!(c.colos, vec!["LAX"]);
        assert_eq!(c.probe_domain, "opencode.ai");
    }
}
