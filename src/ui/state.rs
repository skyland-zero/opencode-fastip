//! 应用状态：所有信号集中在这里，UI 只读不写逻辑。
//!
//! 纯计算（时间格式化、hosts 解析、报告摘要、暂停到期）都做成自由函数，
//! 便于单测；只有真正触发探测/应用的函数才碰信号与线程。

use std::path::PathBuf;
use std::time::Duration;

use nsh_core::prelude::*;

use crate::config::{self, Config};
use crate::decide::{self, Current, Decision};
use crate::gateway::config::GatewayConfig;
use crate::hosts::{self, apply::ApplyError, elevate};
use crate::log::{Action, Level, LogBuffer, LogLine};
use crate::probe::{self, ProbeConfig, Report, Sample};

/// 日志上限（环形）。
pub const LOG_CAP: usize = 500;

// ---------------------------------------------------------------- 视图枚举

/// 顶部导航的五段视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Ip,
    Gateway,
    Logs,
    Settings,
}

impl Tab {
    pub const ALL: [Self; 5] = [
        Self::Overview,
        Self::Ip,
        Self::Gateway,
        Self::Logs,
        Self::Settings,
    ];

    /// 在 [`Self::ALL`] 里的序号（切页方向用）。
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|t| *t == self)
            .unwrap_or(0)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Ip => "优选",
            Self::Gateway => "网关",
            Self::Logs => "日志",
            Self::Settings => "设置",
        }
    }
}

/// 运行阶段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// 空闲，等下一次。
    Idle,
    /// 正在探测。
    Probing,
    /// 正在写 hosts。
    Applying,
    /// 用户暂停。
    Paused,
    /// 上一次操作失败。
    Error(String),
}

impl Phase {
    pub fn label(&self) -> &str {
        match self {
            Self::Idle => "运行中",
            Self::Probing => "正在检测",
            Self::Applying => "正在应用",
            Self::Paused => "已暂停",
            Self::Error(_) => "出错",
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Probing | Self::Applying)
    }
}

// ---------------------------------------------------------------- 当前生效

/// 当前生效的绑定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentInfo {
    pub ip: String,
    /// 机房（hosts 里没有，只有探测后才知道）。
    pub colo: Option<String>,
    /// TLS 耗时（同上）。
    pub tls_ms: Option<u32>,
    /// 上次写入时间（Unix ms）。
    pub applied_at_ms: Option<u64>,
}

impl CurrentInfo {
    pub fn colo_label(&self) -> String {
        self.colo.clone().unwrap_or_else(|| "—".to_string())
    }

    pub fn tls_label(&self) -> String {
        self.tls_ms
            .map(|v| format!("{v} ms"))
            .unwrap_or_else(|| "—".to_string())
    }
}

// ---------------------------------------------------------------- 报告摘要

/// 一轮探测的可展示摘要（`Report` 里有 `Duration`，不便直接进信号）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub candidates: usize,
    pub reachable: usize,
    pub fine_attempted: usize,
    pub fine_ok: usize,
    pub qualified: usize,
    pub coarse_ms: u64,
    pub fine_ms: u64,
    pub colo_hist: Vec<(String, usize)>,
    pub at_ms: u64,
}

impl Summary {
    pub fn from_report(r: &Report) -> Self {
        Self {
            candidates: r.candidates,
            reachable: r.reachable,
            fine_attempted: r.fine_attempted,
            fine_ok: r.fine_ok,
            qualified: r.samples.len(),
            coarse_ms: r.coarse_elapsed.as_millis() as u64,
            fine_ms: r.fine_elapsed.as_millis() as u64,
            colo_hist: r.colo_histogram.clone(),
            at_ms: crate::log::now_ms(),
        }
    }

    /// `762 候选 → 可达 283 → 精测 64 → 合格 9`
    pub fn one_line(&self) -> String {
        format!(
            "{} 候选 → 可达 {} → 精测 {} → 合格 {}",
            self.candidates, self.reachable, self.fine_attempted, self.qualified
        )
    }

    /// `SIN 15 · NRT 1`
    pub fn colo_line(&self) -> String {
        if self.colo_hist.is_empty() {
            return "无".to_string();
        }
        self.colo_hist
            .iter()
            .map(|(c, n)| format!("{c} {n}"))
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

// ---------------------------------------------------------------- 暂停

/// 暂停到什么时候。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseUntil {
    /// 没暂停。
    None,
    /// 到某个 Unix ms。
    At(u64),
    /// 直到本次进程退出。
    Restart,
}

impl PauseUntil {
    pub fn is_paused(&self, now_ms: u64) -> bool {
        match self {
            Self::None => false,
            Self::Restart => true,
            Self::At(t) => now_ms < *t,
        }
    }

    /// 剩余秒数（`Restart` 返回 `None`）。
    pub fn remaining_secs(&self, now_ms: u64) -> Option<u32> {
        match self {
            Self::None => Some(0),
            Self::Restart => None,
            Self::At(t) => Some((t.saturating_sub(now_ms) / 1000) as u32),
        }
    }
}

/// 暂停 1 小时。
pub fn pause_one_hour(now_ms: u64) -> PauseUntil {
    PauseUntil::At(now_ms + 3_600_000)
}

/// 暂停到今天结束（本地 24:00）。
pub fn pause_today(now_ms: u64) -> PauseUntil {
    let (h, m, s) = crate::log::local_hms(now_ms);
    let elapsed = (h as u64 * 3600 + m as u64 * 60 + s as u64) * 1000 + now_ms % 1000;
    let day = 86_400_000u64;
    PauseUntil::At(now_ms - elapsed + day)
}

// ---------------------------------------------------------------- 纯工具

/// `95` → `1:35`；`3725` → `1:02:05`。
pub fn fmt_mmss(secs: u32) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// 从 hosts 文本里读出本工具写入的 IP。
pub fn managed_ip(hosts_text: &str) -> Option<String> {
    hosts_core::extract_block(hosts_text)
        .and_then(|e| e.first().map(|x| x.ip.clone()))
}

/// 读真实 hosts（失败返回空串）。
pub fn read_hosts() -> String {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let p: PathBuf = PathBuf::from(root)
        .join("System32")
        .join("drivers")
        .join("etc")
        .join("hosts");
    hosts_core::read_best_effort(&p).unwrap_or_default()
}

/// hosts 文件的修改时间（Unix ms），当作"上次应用时间"。
pub fn hosts_mtime_ms() -> Option<u64> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let p = PathBuf::from(root)
        .join("System32")
        .join("drivers")
        .join("etc")
        .join("hosts");
    let meta = std::fs::metadata(p).ok()?;
    let t = meta.modified().ok()?;
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as u64)
}

/// 配置 → 探测参数。
pub fn probe_config(cfg: &Config) -> ProbeConfig {
    ProbeConfig {
        sni: cfg.probe_domain.clone(),
        path: "/cdn-cgi/trace".to_string(),
        coarse_timeout: Duration::from_millis(cfg.coarse_timeout_ms),
        fine_timeout: Duration::from_secs(5),
        workers: cfg.coarse_concurrency,
        fine_top_k: cfg.fine_top_k,
        colos: cfg.colos.clone(),
        max_tls_ms: cfg.max_tls_ms,
    }
}

/// 决策日志的（级别, 文案）。
pub fn decision_log(d: &Decision) -> (Level, String) {
    match d {
        Decision::Apply { .. } => (Level::Apply, d.summary()),
        Decision::Keep(_) => (Level::Skip, d.summary()),
    }
}

// ---------------------------------------------------------------- 状态容器

/// 全部信号。
#[derive(Clone)]
pub struct AppState {
    pub tab: Signal<Tab>,
    pub phase: Signal<Phase>,
    pub current: Signal<Option<CurrentInfo>>,
    pub candidates: Signal<Vec<Sample>>,
    pub summary: Signal<Option<Summary>>,
    pub proxy: Signal<Option<String>>,
    pub config: Signal<Config>,
    /// 网关配置（`gateway.json`）。
    pub gateway: Signal<GatewayConfig>,
    pub logs: Signal<Vec<LogLine>>,
    pub log_level: Signal<Option<Level>>,
    pub log_action: Signal<Option<Action>>,
    pub countdown: Signal<u32>,
    pub pause: Signal<PauseUntil>,
    pub task_ready: Signal<bool>,
    pub last_error: Signal<Option<String>>,
    /// 主窗口是否打开（关掉只是隐藏，托盘还在）。
    pub win_open: Signal<bool>,
    /// 设置页「高级」是否展开。
    pub advanced_open: Signal<bool>,
    /// 检测中呼吸点的透明度值。
    pub breath: AnimatedValue,
    /// 页面滑入的水平位移（pt），切换后归零。
    pub page_slide: AnimatedValue,
    /// 概览路由动画的进度（0..1 循环）。
    pub route_t: AnimatedValue,
    /// 路由画布尺寸（`on_layout` 写入，绘制时读）。
    pub route_canvas: Signal<(f32, f32)>,
    buf: Stored<LogBuffer>,
    next_probe_at: Stored<u64>,
    consecutive_bad: Stored<u32>,
    breathing: Stored<bool>,
    route_running: Stored<bool>,
}

impl AppState {
    pub fn new() -> Self {
        let loaded = config::store::load_or_default(&Config::path());
        let cfg = loaded.config.clone();
        let created = loaded.created;
        let hosts = read_hosts();
        let ip = managed_ip(&hosts);
        let current = ip.map(|ip| CurrentInfo {
            ip,
            colo: None,
            tls_ms: None,
            applied_at_ms: hosts_mtime_ms(),
        });

        let s = Self {
            tab: signal(Tab::Overview),
            phase: signal(Phase::Idle),
            current: signal(current),
            candidates: signal(Vec::new()),
            summary: signal(None),
            proxy: signal(None),
            config: signal(cfg.clone()),
            gateway: signal(GatewayConfig::load_or_create()),
            logs: signal(Vec::new()),
            log_level: signal(None),
            log_action: signal(None),
            countdown: signal(cfg.interval_minutes * 60),
            pause: signal(PauseUntil::None),
            task_ready: signal(elevate::task_exists()),
            last_error: signal(None),
            win_open: signal(true),
            advanced_open: signal(false),
            breath: animated_value(1.0),
            page_slide: animated_value(0.0),
            route_t: animated_value(0.0),
            route_canvas: signal((0.0, 0.0)),
            buf: stored(LogBuffer::new(LOG_CAP)),
            next_probe_at: stored(crate::log::now_ms() + 5_000),
            consecutive_bad: stored(0),
            breathing: stored(false),
            route_running: stored(false),
        };

        if created {
            s.log(Level::Info, Action::Config, "首次启动，已写入默认配置");
        } else {
            s.log(
                Level::Info,
                Action::System,
                format!("启动 · 配置 {}", Config::path().display()),
            );
        }
        // 按保留天数裁剪导出的日志
        let log_dir = Config::data_dir().join("logs");
        match crate::log::prune_exports(&log_dir, cfg.log_keep_days, crate::log::now_ms()) {
            Ok(0) => {}
            Ok(n) => s.log(Level::Info, Action::System, format!("清理旧日志 {n} 个")),
            Err(e) => s.log(Level::Skip, Action::System, format!("清理旧日志失败: {e}")),
        }
        if !s.task_ready.get() {
            s.log(
                Level::Skip,
                Action::Elevate,
                "提权任务未注册，自动应用不可用（设置页可注册）",
            );
        }
        if let Some(c) = s.current.get() {
            s.log(
                Level::Info,
                Action::System,
                format!("hosts 当前绑定 {}", c.ip),
            );
        }
        s.sync_route_anim();
        s
    }

    // ------------------------------------------------------------ 日志

    pub fn log(&self, level: Level, action: Action, text: impl Into<String>) {
        self.buf.with(|b| b.push(level, action, text));
        self.refresh_logs();
    }

    /// 用当前筛选条件刷新快照。
    pub fn refresh_logs(&self) {
        let level = self.log_level.get();
        let action = self.log_action.get();
        let next = self.buf.with(|b| b.filtered(level, action));
        if self.animates() && self.tab.get() == Tab::Logs {
            animate_layout(super::motion::list_animation());
        }
        self.logs.set(next);
    }

    /// 概览路由动画：只在概览页且允许动效时循环。
    pub fn sync_route_anim(&self) {
        let should = self.animates() && self.tab.get() == Tab::Overview;
        self.route_running.with(|running| {
            if should && !*running {
                *running = true;
                let mut timing = KeyframeTiming::new(1_800.0);
                timing.iterations = None;
                timing.easing = Easing::Linear;
                self.route_t
                    .keyframes([Keyframe::new(0.0), Keyframe::new(1.0)], timing);
            } else if !should && *running {
                *running = false;
                self.route_t.stop();
                self.route_t.set(0.0);
            }
        });
    }

    pub fn clear_logs(&self) {
        self.buf.with(|b| b.clear());
        self.refresh_logs();
    }

    pub fn log_count(&self) -> usize {
        self.buf.with(|b| b.len())
    }

    pub fn export_logs(&self) -> std::io::Result<PathBuf> {
        let dir = Config::data_dir().join("logs");
        std::fs::create_dir_all(&dir)?;
        let p = dir.join(format!("export-{}.log", crate::log::now_ms()));
        std::fs::write(&p, self.buf.with(|b| b.export_text()))?;
        Ok(p)
    }

    // ------------------------------------------------------------ 配置

    pub fn save_config(&self, mut cfg: Config) {
        let fixed = cfg.sanitize();
        if let Err(e) = config::store::save(&Config::path(), &cfg) {
            self.log(Level::Error, Action::Config, format!("保存配置失败: {e}"));
            return;
        }
        if !fixed.is_empty() {
            self.log(
                Level::Skip,
                Action::Config,
                format!("已修正越界字段: {}", fixed.join(", ")),
            );
        }
        self.countdown
            .set(cfg.interval_minutes.saturating_mul(60).max(60));
        self.config.set(cfg);
        self.log(Level::Info, Action::Config, "配置已保存");
    }

    // ------------------------------------------------------------ 页面

    /// 界面动效是否该播（应用开关 + 系统减少动效）。
    pub fn animates(&self) -> bool {
        super::motion::enabled(self.config.get().ui_animations)
    }

    /// 切换页面：先给下一次提交装上布局动画，再改当前页。
    pub fn switch_tab(&self, tab: Tab) {
        if self.tab.get() == tab {
            return;
        }
        if self.animates() {
            // 新页从切换方向的一侧滑入（只移动绘制，不动布局）。
            let dir = if tab.index() > self.tab.get().index() {
                12.0
            } else {
                -12.0
            };
            self.page_slide.set(dir);
            self.page_slide
                .timing(0.0, super::motion::PAGE_MS, Easing::Bezier(0.0, 0.0, 0.58, 1.0));
            animate_layout(super::motion::page_animation());
        }
        self.tab.set(tab);
        self.sync_route_anim();
    }

    // ------------------------------------------------------------ 网关

    /// 保存网关配置；网关没在跑时顺手启动，已在跑则等重启生效。
    pub fn save_gateway(&self, mut cfg: GatewayConfig) {
        let fixed = cfg.sanitize();
        if let Err(e) = cfg.save() {
            self.log(Level::Error, Action::Config, format!("保存网关配置失败: {e}"));
            return;
        }
        if !fixed.is_empty() {
            self.log(
                Level::Skip,
                Action::Config,
                format!("已修正网关字段: {}", fixed.join(", ")),
            );
        }
        let running = crate::gateway::started();
        self.gateway.set(cfg);
        self.log(Level::Info, Action::Config, "网关配置已保存");
        if running {
            self.log(Level::Skip, Action::Config, "网关已在运行，改动重启应用后生效");
            return;
        }
        crate::gateway::start_default();
        self.log(
            if crate::gateway::started() {
                Level::Info
            } else {
                Level::Skip
            },
            Action::Config,
            if crate::gateway::started() {
                "网关已启动"
            } else {
                "网关未启动（开关关闭或未填 key）"
            },
        );
    }

    // ------------------------------------------------------------ 自启

    /// 读系统的登录项状态，以系统为准同步到配置。
    ///
    /// 只读不改系统：按 nsh 的约定，用户在系统设置里改过的状态要保留，
    /// 应用不能每次启动都按自己的配置回写。
    pub fn sync_launch_at_login(&self) {
        let st = self.handle();
        spawn(async move {
            let system = nsh_core::element::desktop::launch_at_login().await;
            let cfg_value = st.config.get().launch_at_login;
            if system == cfg_value {
                return;
            }
            let mut cfg = st.config.get();
            cfg.launch_at_login = system;
            st.save_config(cfg);
            st.log(
                Level::Info,
                Action::System,
                format!(
                    "开机自启以系统为准 → {}",
                    if system { "开" } else { "关" }
                ),
            );
        });
    }

    /// 用户拨动开关：写系统登录项（失败时回滚配置并记录原因）。
    pub fn set_launch_at_login(&self, enabled: bool) {
        let mut cfg = self.config.get();
        cfg.launch_at_login = enabled;
        self.save_config(cfg);

        let st = self.handle();
        spawn(async move {
            match nsh_core::element::desktop::set_launch_at_login(enabled).await {
                Ok(()) => st.log(
                    Level::Info,
                    Action::System,
                    format!("开机自启 → {}", if enabled { "开" } else { "关" }),
                ),
                Err(e) => {
                    // 系统拒绝：配置回到系统的真实状态
                    let mut cfg = st.config.get();
                    cfg.launch_at_login = !enabled;
                    st.save_config(cfg);
                    st.log(Level::Skip, Action::System, format!("开机自启未生效: {e}"));
                }
            }
        });
    }

    // ------------------------------------------------------------ 暂停

    pub fn set_pause(&self, p: PauseUntil) {
        self.pause.set(p);
        if p.is_paused(crate::log::now_ms()) {
            self.phase.set(Phase::Paused);
            let what = match p {
                PauseUntil::Restart => "直到重启".to_string(),
                PauseUntil::At(t) => {
                    let secs = p.remaining_secs(crate::log::now_ms()).unwrap_or(0);
                    format!("{}（{}）", fmt_mmss(secs), t)
                }
                PauseUntil::None => String::new(),
            };
            self.log(Level::Info, Action::System, format!("已暂停 {what}"));
        } else {
            self.phase.set(Phase::Idle);
            self.log(Level::Info, Action::System, "已恢复");
        }
    }

    pub fn resume(&self) {
        self.pause.set(PauseUntil::None);
        self.phase.set(Phase::Idle);
        self.log(Level::Info, Action::System, "已恢复");
    }

    // ------------------------------------------------------------ 探测

    /// 跑一轮探测（异步），结束后按需自动应用。
    pub fn probe_now(&self, manual: bool) {
        if self.phase.get().is_busy() {
            return;
        }
        let cfg = self.config.get();
        let pcfg = probe_config(&cfg);

        self.phase.set(Phase::Probing);
        if manual {
            self.log(Level::Info, Action::Probe, "手动检测开始");
        } else {
            self.log(Level::Info, Action::Probe, "定时检测开始");
        }

        let st = self.handle();
        spawn(async move {
            let report = nsh_core::element::blocking(move || probe::run(&pcfg))
                .await
                .unwrap_or_default();

            st.summary.set(Some(Summary::from_report(&report)));
            if st.animates() && st.tab.get() == Tab::Ip {
                animate_layout(super::motion::list_animation());
            }
            st.candidates.set(report.samples.clone());

            let proxy = report
                .samples
                .iter()
                .find(|s| s.looks_proxied())
                .map(|s| s.exit_summary());
            st.proxy.set(proxy.clone());

            // 当前绑定的 IP 如果在本轮候选里，补上机房与延迟（hosts 里只有 IP）
            if let Some(cur) = st.current.get()
                && let Some(hit) = report.samples.iter().find(|s| s.ip == cur.ip)
            {
                st.current.set(Some(CurrentInfo {
                    colo: Some(hit.colo.clone()),
                    tls_ms: Some(hit.tls_ms),
                    ..cur
                }));
            }

            st.log(Level::Info, Action::Probe, report_line(&report));
            st.log(
                Level::Info,
                Action::Probe,
                format!("机房分布 {}", Summary::from_report(&report).colo_line()),
            );
            if let Some(p) = proxy {
                st.log(
                    Level::Skip,
                    Action::Probe,
                    format!("出口 IP {p} — 检测到代理/VPN，hosts 优选效果有限"),
                );
            }

            st.phase.set(Phase::Idle);
            st.schedule_next();
            st.decide_and_maybe_apply();
        });
    }

    /// 决策；守护模式且判定要换时直接应用。
    pub fn decide_and_maybe_apply(&self) {
        let cfg = self.config.get();
        let pool = self.candidates.get();
        let cur = self.current_input();
        let d = decide::decide(cur.as_ref(), &pool, &cfg);
        let (level, text) = decision_log(&d);
        self.log(level, Action::Decide, text);

        if !d.is_apply() {
            self.consecutive_bad.with(|n| *n = 0);
            return;
        }

        // 劣化计数（用于连续 N 次才切的规则）
        self.consecutive_bad.with(|n| *n = n.saturating_add(1));

        if !cfg.guard_mode || !cfg.enabled {
            self.log(
                Level::Skip,
                Action::Decide,
                "守护模式关闭，等手动应用",
            );
            return;
        }
        if !self.task_ready.get() {
            self.log(Level::Error, Action::Elevate, "提权任务未注册，无法自动应用");
            return;
        }
        // 代理开着时测到的是隧道出口的 PoP，写 hosts 只会在关掉代理后变差
        if self.proxy.get().is_some() {
            self.log(
                Level::Skip,
                Action::Decide,
                "检测到代理，跳过自动应用（避免写入隧道线路的结果）",
            );
            return;
        }
        self.apply_sample(&d, false);
    }

    /// 应用决策里的样本（`manual` 决定是否弹确认）。
    pub fn apply_sample(&self, d: &Decision, manual: bool) {
        let Decision::Apply { sample, .. } = d.clone() else {
            return;
        };
        let cfg = self.config.get();
        let domains = cfg.hosts_entries.clone();
        let confirm = manual && cfg.confirm_before_apply;

        if self.phase.get().is_busy() {
            return;
        }
        self.phase.set(Phase::Applying);

        let st = self.handle();
        let ip = sample.ip.clone();
        let colo = sample.colo.clone();
        let tls = sample.tls_ms;
        spawn(async move {
            if confirm {
                let answer = nsh_base::alert_dialog()
                    .title("确认写入 hosts")
                    .description(format!(
                        "把 {} 指向 {}（{} · {} ms）？\n将影响：{}",
                        domains.join(" / "),
                        ip,
                        colo,
                        tls,
                        ip
                    ))
                    .action("ok", "应用")
                    .cancel("cancel", "取消")
                    .show()
                    .await;
                let ok = matches!(answer, Ok(r) if r.action.as_deref() == Some("ok"));
                if !ok {
                    st.phase.set(Phase::Idle);
                    st.log(Level::Skip, Action::Apply, "用户取消");
                    return;
                }
            }

            let ip_for_blocking = ip.clone();
            let domains_for_blocking = domains.clone();
            let res = nsh_core::element::blocking(move || {
                hosts::apply::apply_now(
                    &ip_for_blocking,
                    &domains_for_blocking,
                    hosts::apply::DEFAULT_TIMEOUT,
                )
            })
            .await;

            match res {
                Ok(Ok(r)) => {
                    st.log(
                        Level::Apply,
                        Action::Apply,
                        format!(
                            "写 hosts ✓ {} {} · 清理外来行 {}",
                            r.action, ip, r.removed_foreign
                        ),
                    );
                    st.current.set(Some(CurrentInfo {
                        ip: ip.clone(),
                        colo: Some(colo.clone()),
                        tls_ms: Some(tls),
                        applied_at_ms: Some(crate::log::now_ms()),
                    }));
                    st.last_error.set(None);
                    st.phase.set(Phase::Idle);
                    st.consecutive_bad.with(|n| *n = 0);
                }
                Ok(Err(e)) => {
                    st.log(Level::Error, Action::Apply, format!("{e}"));
                    st.last_error.set(Some(e.to_string()));
                    st.phase.set(Phase::Error(e.to_string()));
                    if matches!(e, ApplyError::TaskMissing) {
                        st.task_ready.set(false);
                    }
                }
                Err(e) => {
                    st.log(Level::Error, Action::Apply, format!("提权任务失败: {e}"));
                    st.last_error.set(Some(e.to_string()));
                    st.phase.set(Phase::Error(e.to_string()));
                }
            }
            st.schedule_next();
        });
    }

    /// 手动"立即应用"：先决策，再走确认。
    pub fn apply_best_now(&self) {
        let cfg = self.config.get();
        let pool = self.candidates.get();
        if pool.is_empty() {
            self.log(Level::Skip, Action::Apply, "还没有候选，先检测");
            return;
        }
        let cur = self.current_input();
        let d = decide::decide(cur.as_ref(), &pool, &cfg);
        match &d {
            Decision::Apply { sample, .. } => {
                // 手动应用不看节流：这是人的意图
                let _ = sample;
                self.apply_sample(&d, true);
            }
            Decision::Keep(_) => {
                // 手动时即使"不够显著"也允许钉住最优
                if let Some(best) = pool.first() {
                    let forced = Decision::Apply {
                        sample: best.clone(),
                        reason: decide::Reason::SignificantlyBetter,
                    };
                    self.log(
                        Level::Info,
                        Action::Apply,
                        format!("手动应用最优 {} ({})", best.ip, best.colo),
                    );
                    self.apply_sample(&forced, true);
                }
            }
        }
    }

    fn current_input(&self) -> Option<Current> {
        let cur = self.current.get()?;
        let last = cur.applied_at_ms.unwrap_or(0);
        let now = crate::log::now_ms();
        Some(Current {
            ip: cur.ip,
            colo: cur.colo.unwrap_or_default(),
            tls_ms: cur.tls_ms.unwrap_or(0),
            since_last_apply: Duration::from_millis(now.saturating_sub(last)),
            consecutive_bad: self.consecutive_bad.with(|n| *n),
        })
    }

    // ------------------------------------------------------------ 定时

    pub fn schedule_next(&self) {
        let secs = self.config.get().interval_minutes.saturating_mul(60);
        self.next_probe_at
            .with(|t| *t = crate::log::now_ms() + secs as u64 * 1000);
        self.countdown.set(secs);
    }

    /// 每秒调用一次。
    pub fn tick(&self) {
        self.tick_breath();
        let now = crate::log::now_ms();
        let pause = self.pause.get();

        if pause.is_paused(now) {
            if self.phase.get() != Phase::Paused {
                self.phase.set(Phase::Paused);
            }
            self.countdown
                .set(pause.remaining_secs(now).unwrap_or(u32::MAX));
            return;
        }
        if pause != PauseUntil::None && !pause.is_paused(now) {
            // 到点自动恢复
            self.pause.set(PauseUntil::None);
            self.phase.set(Phase::Idle);
            self.log(Level::Info, Action::System, "暂停结束，恢复运行");
            self.schedule_next();
            return;
        }

        let next = self.next_probe_at.with(|t| *t);
        let left = (next.saturating_sub(now) / 1000) as u32;
        self.countdown.set(left);

        if now >= next && !self.phase.get().is_busy() {
            self.probe_now(false);
        }
    }

    /// 检测/应用时让呼吸点循环淡入淡出，结束时回到常亮。
    fn tick_breath(&self) {
        let busy = self.phase.get().is_busy();
        let animate = busy && super::motion::enabled(self.config.get().ui_animations);
        self.breathing.with(|b| {
            if animate && !*b {
                *b = true;
                let mut timing = KeyframeTiming::new(1_200.0);
                timing.iterations = None;
                timing.direction = PlaybackDirection::Alternate;
                self.breath
                    .keyframes([Keyframe::new(0.35), Keyframe::new(1.0)], timing);
            } else if !animate && *b {
                *b = false;
                self.breath.stop();
                self.breath.set(1.0);
            }
        });
    }

    /// 生成一个只带信号句柄的副本（`spawn` 里用）。
    fn handle(&self) -> Self {
        self.clone()
    }
}

/// `762 候选 → 可达 283 → 精测 64 → 合格 9（粗筛 187ms / 精测 10.0s）`
pub fn report_line(r: &Report) -> String {
    format!(
        "{} 候选 → 可达 {} → 精测 {} → 合格 {}（粗筛 {}ms / 精测 {:.1}s）",
        r.candidates,
        r.reachable,
        r.fine_attempted,
        r.samples.len(),
        r.coarse_elapsed.as_millis(),
        r.fine_elapsed.as_secs_f64()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmss_formats_short_and_long() {
        assert_eq!(fmt_mmss(0), "0:00");
        assert_eq!(fmt_mmss(59), "0:59");
        assert_eq!(fmt_mmss(95), "1:35");
        assert_eq!(fmt_mmss(1800), "30:00");
        assert_eq!(fmt_mmss(3725), "1:02:05");
    }

    #[test]
    fn managed_ip_reads_first_entry_of_block() {
        let text = format!(
            "127.0.0.1 localhost\n{}\n104.18.32.1 opencode.ai\n104.18.32.1 www.opencode.ai\n{}\n",
            hosts_core::BEGIN_MARKER,
            hosts_core::END_MARKER
        );
        assert_eq!(managed_ip(&text), Some("104.18.32.1".to_string()));
    }

    #[test]
    fn managed_ip_is_none_without_block() {
        assert_eq!(managed_ip("127.0.0.1 localhost\n"), None);
    }

    #[test]
    fn pause_one_hour_is_an_hour() {
        let now = 1_000_000;
        let p = pause_one_hour(now);
        assert!(p.is_paused(now));
        assert_eq!(p.remaining_secs(now), Some(3600));
        assert!(!p.is_paused(now + 3_600_001));
    }

    #[test]
    fn pause_today_lands_before_next_midnight() {
        let now = crate::log::now_ms();
        let p = pause_today(now);
        let PauseUntil::At(t) = p else {
            panic!("应是 At")
        };
        // 剩余不超过 24 小时，且大于 0
        let left = t - now;
        assert!(left > 0 && left <= 86_400_000, "left={left}");
    }

    #[test]
    fn restart_pause_has_no_countdown() {
        let p = PauseUntil::Restart;
        assert!(p.is_paused(0));
        assert_eq!(p.remaining_secs(0), None);
    }

    #[test]
    fn none_pause_is_not_paused() {
        let p = PauseUntil::None;
        assert!(!p.is_paused(u64::MAX));
        assert_eq!(p.remaining_secs(0), Some(0));
    }

    #[test]
    fn summary_from_report_is_consistent() {
        let r = Report {
            candidates: 762,
            reachable: 283,
            fine_attempted: 64,
            fine_ok: 16,
            samples: vec![Sample {
                ip: "1.2.3.4".into(),
                colo: "SIN".into(),
                tcp_ms: 30,
                tls_ms: 66,
                loc: Some("CN".into()),
                exit_ip: None,
                samples: 1,
            }],
            colo_histogram: vec![("SIN".into(), 15), ("NRT".into(), 1)],
            coarse_elapsed: Duration::from_millis(187),
            fine_elapsed: Duration::from_millis(10_030),
        };
        let s = Summary::from_report(&r);
        assert_eq!(s.qualified, 1);
        assert_eq!(s.coarse_ms, 187);
        assert_eq!(s.fine_ms, 10_030);
        assert_eq!(s.one_line(), "762 候选 → 可达 283 → 精测 64 → 合格 1");
        assert_eq!(s.colo_line(), "SIN 15 · NRT 1");
    }

    #[test]
    fn summary_without_colos_says_none() {
        let s = Summary::default();
        assert_eq!(s.colo_line(), "无");
    }

    #[test]
    fn report_line_matches_ui_style() {
        let r = Report {
            candidates: 762,
            reachable: 283,
            fine_attempted: 64,
            coarse_elapsed: Duration::from_millis(187),
            fine_elapsed: Duration::from_millis(10_000),
            ..Default::default()
        };
        let l = report_line(&r);
        assert!(l.contains("762 候选"));
        assert!(l.contains("合格 0"));
        assert!(l.contains("10.0s"));
    }

    #[test]
    fn decision_log_levels_differ() {
        let apply = Decision::Apply {
            sample: Sample {
                ip: "1.2.3.4".into(),
                colo: "SIN".into(),
                tcp_ms: 1,
                tls_ms: 2,
                loc: None,
                exit_ip: None,
                samples: 1,
            },
            reason: decide::Reason::SignificantlyBetter,
        };
        let keep = Decision::Keep(decide::KeepReason::Throttled);
        assert_eq!(decision_log(&apply).0, Level::Apply);
        assert_eq!(decision_log(&keep).0, Level::Skip);
        assert!(decision_log(&keep).1.contains("保持现状"));
    }

    #[test]
    fn phase_labels_and_busy() {
        assert_eq!(Phase::Idle.label(), "运行中");
        assert!(Phase::Probing.is_busy());
        assert!(Phase::Applying.is_busy());
        assert!(!Phase::Paused.is_busy());
        assert!(!Phase::Error("x".into()).is_busy());
    }

    #[test]
    fn probe_config_maps_every_field() {
        let cfg = Config::default();
        let p = probe_config(&cfg);
        assert_eq!(p.sni, "opencode.ai");
        assert_eq!(p.fine_top_k, 64);
        assert_eq!(p.workers, 32);
        assert_eq!(p.colos, cfg.colos);
        assert_eq!(p.max_tls_ms, 400);
        assert_eq!(p.coarse_timeout.as_millis() as u64, 800);
    }

    #[test]
    fn tab_labels() {
        let labels: Vec<_> = Tab::ALL.iter().map(|t| t.label()).collect();
        assert_eq!(labels, vec!["概览", "优选", "网关", "日志", "设置"]);
    }
}
