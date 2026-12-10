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
    /// 精测耗时上限，超过视为不合格。
    pub max_tls_ms: u32,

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
            colos: DEFAULT_COLOS.iter().map(|s| s.to_string()).collect(),
            custom_ranges: Vec::new(),
            custom_ips: Vec::new(),

            coarse_timeout_ms: 800,
            coarse_concurrency: 32,
            // M1 实测：64 个精测能拿到约 16 个 colo，合格 9 个
            fine_top_k: 64,
            max_tls_ms: 400,

            switch_ratio: 0.15,
            switch_min_ms: 12,
            degrade_ms: 800,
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
        // 域名统一小写去空白
        for d in &mut self.hosts_entries {
            *d = d.trim().to_ascii_lowercase();
        }
        self.hosts_entries.retain(|d| !d.is_empty());
        self.hosts_entries.dedup();

        fixed
    }

    /// 本工具的配置目录：`%LOCALAPPDATA%\opencode-fastip`。
    ///
    /// 不用 `data_dir()`：M0 实测它在 `cargo run` 下返回 `Roaming\default`，
    /// 而计划任务要读的 `pending.json` 必须两种形态都可预测。
    pub fn data_dir() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("opencode-fastip")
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
        assert!(c.confirm_before_apply);
        assert!(c.ui_animations, "动效默认开");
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
            ..Default::default()
        };
        let fixed = c.sanitize();
        assert!(fixed.contains(&"interval_minutes"));
        assert!(fixed.contains(&"coarse_concurrency"));
        assert!(fixed.contains(&"fine_top_k"));
        assert!(fixed.contains(&"coarse_timeout_ms"));
        assert!(fixed.contains(&"switch_ratio"));
        assert_eq!(c.interval_minutes, 5);
        assert_eq!(c.coarse_concurrency, 32);
        assert_eq!(c.fine_top_k, 64);
        assert_eq!(c.coarse_timeout_ms, 800);
        assert_eq!(c.switch_ratio, 0.15);
    }

    #[test]
    fn sanitize_normalizes_colos_and_domains() {
        let mut c = Config {
            colos: vec!["sin".into(), " NRT ".into(), "toolong".into(), "H1".into()],
            hosts_entries: vec![" OpenCode.AI ".into(), "".into(), "opencode.ai".into()],
            ..Default::default()
        };
        c.sanitize();
        assert_eq!(c.colos, vec!["SIN", "NRT"]);
        assert_eq!(c.hosts_entries, vec!["opencode.ai"]);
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
