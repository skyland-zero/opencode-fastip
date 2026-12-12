//! 应用状态：所有信号集中在这里，UI 只读不写逻辑。
//!
//! 纯计算（时间格式化、hosts 解析、报告摘要、暂停到期）都做成自由函数，
//! 便于单测；只有真正触发探测/应用的函数才碰信号与线程。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use nsh_core::prelude::*;

use crate::config::{self, Config};
use crate::decide::{self, Current, Decision, KeepReason};
use crate::gateway::config::GatewayConfig;
use crate::hosts::{self, apply::ApplyError, elevate};
use crate::log::{Action, Level, LogBuffer, LogLine};
use crate::probe::{self, ApiResult, ProbeConfig, Progress, ProgressStage, Report, Sample};
use crate::providers::{
    self, Target, TargetStatus,
    models::{GatewayModel, ModelOption},
    settings::IntegrationSettings,
};

/// 日志上限（环形）。
pub const LOG_CAP: usize = 500;

// ---------------------------------------------------------------- 视图枚举

/// 顶部导航的六段视图。概览是首页放第一，之后网关优先（配网关、接入客户端），
/// 优选（hosts 改写）退到后面且默认手动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Gateway,
    Providers,
    Ip,
    Logs,
    Settings,
}

impl Tab {
    pub const ALL: [Self; 6] = [
        Self::Overview,
        Self::Gateway,
        Self::Providers,
        Self::Ip,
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
            Self::Providers => "接入",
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
    /// 平滑后的网络分（同上）。
    pub score_ms: Option<u32>,
    /// 统一排序分（网络 / API / 模型），与候选表同一口径。
    pub rank_ms: Option<u32>,
    /// 多轮 TTFB 极差（同上）。
    pub jitter_ms: Option<u32>,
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
    pub api_ms: u64,
    pub api_rows: Vec<ApiResult>,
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
            api_ms: r.api_elapsed.as_millis() as u64,
            api_rows: r.api.clone(),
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

    /// `API 前 5 名 312ms / 480ms / …`
    pub fn api_line(&self) -> String {
        if self.api_rows.is_empty() {
            return "API 探测未启用".to_string();
        }
        let rows = self
            .api_rows
            .iter()
            .map(|a| {
                format!(
                    "{} {}",
                    a.ip,
                    a.models_ms
                        .map(|v| format!("{v}ms"))
                        .unwrap_or_else(|| "失败".to_string())
                )
            })
            .collect::<Vec<_>>()
            .join(" / ");
        format!("API 探测 {rows}（{} ms）", self.api_ms)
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

/// 配置 → 探测参数（key 从 gateway.json 读，不另存一份）。
pub fn probe_config(cfg: &Config, gateway: &GatewayConfig) -> ProbeConfig {
    ProbeConfig {
        sni: cfg.probe_domain.clone(),
        path: "/cdn-cgi/trace".to_string(),
        coarse_timeout: Duration::from_millis(cfg.coarse_timeout_ms),
        fine_timeout: Duration::from_secs(5),
        workers: cfg.coarse_concurrency,
        fine_top_k: cfg.fine_top_k,
        colos: cfg.colos.clone(),
        max_ttfb_ms: cfg.max_ttfb_ms,
        rounds: cfg.probe_rounds,
        ema_alpha: cfg.ema_alpha,
        max_jitter_ms: cfg.max_jitter_ms,
        api_key: gateway.upstream_key.clone(),
        api_model: cfg.api_probe_model.clone(),
        api_top_k: cfg.api_top_k,
        api_rounds: cfg.api_rounds,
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

/// 接入页最近一次操作的可见反馈（成功/无变化/失败）。
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderNotice {
    pub ok: bool,
    pub text: String,
}

/// 全部信号。
#[derive(Clone)]
pub struct AppState {
    pub tab: Signal<Tab>,
    pub phase: Signal<Phase>,
    pub current: Signal<Option<CurrentInfo>>,
    pub candidates: Signal<Vec<Sample>>,
    pub summary: Signal<Option<Summary>>,
    /// 当前探测阶段 / 已完成数 / 正在测的 IP。
    pub progress: Signal<Option<Progress>>,
    /// 前 5 名的真实 API 延迟结果。
    pub api_rows: Signal<Vec<ApiResult>>,
    pub proxy: Signal<Option<String>>,
    pub config: Signal<Config>,
    /// 网关配置（`gateway.json`）。
    pub gateway: Signal<GatewayConfig>,
    /// 网关真实运行状态（由 tick 从 `gateway::started()` 同步）。
    /// 开关绑这个、不是绑配置里的 `enabled`——没 key、绑定失败时两者会不一致。
    pub gateway_running: Signal<bool>,
    /// 接入设置（`integration.json`）。
    pub integration: Signal<IntegrationSettings>,
    /// 当前查看的接入目标。
    pub provider_target: Signal<Target>,
    /// 网关能提供的模型（组 + 目录）。
    pub provider_models: Signal<Vec<GatewayModel>>,
    /// 接入页的完整可选清单（所有组 + 目录里的所有模型）。
    pub provider_options: Signal<Vec<ModelOption>>,
    /// 两个目标的现场状态（按 [`Target::ALL`] 顺序）。
    pub provider_status: Signal<Vec<TargetStatus>>,
    /// 接入页最近一次「应用/撤销」的结果，直接显示在页面上。
    pub provider_notice: Signal<Option<ProviderNotice>>,
    pub logs: Signal<Vec<LogLine>>,
    pub log_level: Signal<Option<Level>>,
    pub log_action: Signal<Option<Action>>,
    pub countdown: Signal<u32>,
    pub pause: Signal<PauseUntil>,
    pub task_ready: Signal<bool>,
    pub last_error: Signal<Option<String>>,
    /// 主窗口是否打开（关掉只是隐藏，托盘还在）。
    pub win_open: Signal<bool>,
    /// 检测中呼吸点的透明度值。
    pub breath: AnimatedValue,
    /// 页面滑入的水平位移（pt），切换后归零。
    pub page_slide: AnimatedValue,
    /// 路由组/直连模型选择器打开时的目标（`None` = 关闭）。
    pub picker_target: Signal<Option<super::picker::PickerTarget>>,
    /// 选择器里的模型（打开时从订阅目录缓存读）。
    pub picker_models: Signal<Vec<crate::gateway::catalog::ModelEntry>>,
    /// 应用内文本输入弹窗。
    pub prompt: Signal<Option<super::prompt::Prompt>>,
    /// 弹窗输入框的当前文本。
    pub prompt_text: Signal<String>,
    /// 顶层的轻提示（`toast` 组件）；`None` 时隐藏。
    pub toast: Signal<Option<String>>,
    /// 轻提示到期时间（毫秒）。
    toast_until: Stored<u64>,
    /// 概览路由动画的进度（0..1 循环）。
    pub route_t: AnimatedValue,
    /// 飞行包槽位（固定 3 个，避免重建画布）。
    pub route_flights: [AnimatedValue; 3],
    /// 网关收到新请求时的脉冲（0..1）。
    pub route_pulse: AnimatedValue,
    /// 路由画布尺寸（`on_layout` 写入，绘制时读）。
    pub route_canvas: Signal<(f32, f32)>,
    /// 最近的网关路由事件（尾部最新）。
    pub route_events: Signal<Vec<crate::gateway::server::RouteEvent>>,
    /// OpenCode Go 额度/用量（最近一次成功拉取）。
    pub gateway_usage: Signal<Option<crate::gateway::usage::GatewayUsage>>,
    /// 额度拉取错误（成功后清空）。
    pub gateway_usage_error: Signal<Option<String>>,
    /// 额度是否正在刷新。
    pub gateway_usage_loading: Signal<bool>,
    /// 网关用量记录（最近 72 小时）。
    pub gateway_metrics: Signal<std::sync::Arc<Vec<crate::gateway::metrics::UsageRecord>>>,
    /// 用量统计窗口。
    pub gateway_metrics_window: Signal<crate::gateway::metrics::UsageWindow>,
    buf: Stored<LogBuffer>,
    /// 上次已同步的日志版本与筛选；都没变就不重建快照。
    log_revision: Stored<u64>,
    log_filter: Stored<(Option<Level>, Option<Action>)>,
    /// 上次已同步的 metrics 写入版本。
    gateway_metrics_version: Stored<u64>,
    next_probe_at: Stored<u64>,
    consecutive_bad: Stored<u32>,
    consecutive_better: Stored<u32>,
    /// `consecutive_better` 统计的是哪个候选 IP：候选换人时计数清零，
    /// 「连续 N 轮确认」确认的必须是同一个 IP。
    better_ip: Stored<Option<String>>,
    /// 已处理到的目录变化标记。
    catalog_sync_at: Stored<u64>,
    /// 上次刷新额度的时间。
    gateway_usage_at: Stored<u64>,
    breathing: Stored<bool>,
    route_running: Stored<bool>,
    /// 每个飞行槽位的信息（失败包画成环）。
    route_flight_info: Stored<[FlightInfo; 3]>,
    /// 下一个要用的飞行槽位。
    route_next_slot: Stored<usize>,
    /// 已播报到的事件 seq。
    route_seen: Stored<u64>,
}

/// 一个飞行包槽位的状态。
#[derive(Clone, Default, PartialEq)]
#[allow(dead_code)]
pub struct FlightInfo {
    pub seq: u64,
    pub failed: bool,
    /// 失败后有没有改试下一个成员。
    pub retried: bool,
    /// 来源 agent 的 id（用于上色）。
    pub agent: String,
    /// 来源行的竖直偏移（多个 agent 分行）。
    pub offset: f32,
}

impl AppState {
    pub fn new() -> Self {
        let loaded = config::store::load_or_default(&Config::path());
        let cfg = loaded.config.clone();
        let created = loaded.created;
        let recovered = loaded.recovered;
        let hosts = read_hosts();
        let ip = managed_ip(&hosts);
        let current = ip.map(|ip| CurrentInfo {
            ip,
            colo: None,
            tls_ms: None,
            score_ms: None,
            rank_ms: None,
            jitter_ms: None,
            applied_at_ms: hosts_mtime_ms(),
        });

        let mut gateway = GatewayConfig::load_or_create();
        let catalog = crate::gateway::catalog::Catalog::load_cached().unwrap_or_default();
        let mut free_expanded = false;
        for g in gateway.groups.iter_mut() {
            free_expanded |= crate::gateway::group::expand_free(g, &catalog);
        }
        if free_expanded {
            let _ = gateway.save();
        }
        let provider_models = providers::models::gateway_models(&gateway, &catalog);
        let provider_options = providers::models::model_options(&gateway, &catalog);
        let provider_status = providers::status_all(&gateway);

        let s = Self {
            tab: signal(Tab::Overview),
            phase: signal(Phase::Idle),
            current: signal(current),
            candidates: signal(Vec::new()),
            summary: signal(None),
            progress: signal(None),
            api_rows: signal(Vec::new()),
            proxy: signal(None),
            config: signal(cfg.clone()),
            gateway: signal(gateway),
            gateway_running: signal(false),
            integration: signal(IntegrationSettings::load_or_create()),
            provider_target: signal(Target::Pi),
            provider_models: signal(provider_models),
            provider_options: signal(provider_options),
            provider_status: signal(provider_status),
            provider_notice: signal(None),
            logs: signal(Vec::new()),
            log_level: signal(None),
            log_action: signal(None),
            countdown: signal(if cfg.auto_probe {
                cfg.interval_minutes.saturating_mul(60).max(60)
            } else {
                0
            }),
            pause: signal(PauseUntil::None),
            task_ready: signal(elevate::task_status().is_ready()),
            last_error: signal(None),
            win_open: signal(true),
            breath: animated_value(1.0),
            page_slide: animated_value(0.0),
            picker_target: signal(None),
            picker_models: signal(Vec::new()),
            prompt: signal(None),
            prompt_text: signal(String::new()),
            toast: signal(None),
            toast_until: stored(0),
            route_t: animated_value(0.0),
            route_flights: [
                animated_value(1.0),
                animated_value(1.0),
                animated_value(1.0),
            ],
            route_pulse: animated_value(1.0),
            route_canvas: signal((0.0, 0.0)),
            route_events: signal(Vec::new()),
            gateway_usage: signal(None),
            gateway_usage_error: signal(None),
            gateway_usage_loading: signal(false),
            gateway_metrics: signal(std::sync::Arc::new(Vec::new())),
            gateway_metrics_window: signal(crate::gateway::metrics::UsageWindow::Last24h),
            buf: stored(LogBuffer::new(LOG_CAP)),
            log_revision: stored(0),
            log_filter: stored((None, None)),
            gateway_metrics_version: stored(0),
            // 自动优选开启才排首次检测（5 秒后跑第一轮，与旧行为一致）；
            // 关闭时先放哨兵值，tick 直接跳过调度，倒计时显示 0。
            next_probe_at: stored(initial_next_probe_at(cfg.auto_probe, crate::log::now_ms())),
            consecutive_bad: stored(0),
            consecutive_better: stored(0),
            better_ip: stored(None),
            catalog_sync_at: stored(0),
            gateway_usage_at: stored(0),
            breathing: stored(false),
            route_running: stored(false),
            route_flight_info: stored([
                FlightInfo::default(),
                FlightInfo::default(),
                FlightInfo::default(),
            ]),
            route_next_slot: stored(0),
            route_seen: stored(0),
        };

        if created {
            s.log(Level::Info, Action::Config, "首次启动，已写入默认配置");
        } else if recovered {
            s.log(
                Level::Error,
                Action::Config,
                "配置文件损坏或不可读，已用默认配置启动（原文件已隔离为 .broken 或原样保留，请检查后改回）",
            );
        } else {
            s.log(
                Level::Info,
                Action::System,
                format!("启动 · 配置 {}", Config::path().display()),
            );
        }
        if free_expanded {
            s.log(
                Level::Info,
                Action::Config,
                "free 分组已按目录展开成具体模型",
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
                "提权任务未就绪（未注册或版本过旧），自动应用不可用（设置页点「注册/修复」）",
            );
        }
        if let Some(c) = s.current.get() {
            s.log(
                Level::Info,
                Action::System,
                format!("hosts 当前绑定 {}", c.ip),
            );
        }
        if !cfg.auto_probe {
            s.log(
                Level::Info,
                Action::System,
                "自动优选关闭：启动不自动检测、不更新 hosts（优选页可开启）",
            );
        }
        s.sync_route_anim();
        s
    }

    // ------------------------------------------------------------ 日志

    /// 显示一条轻提示，约 3 秒后自动消失；新提示会顶掉旧提示。
    pub fn show_toast(&self, text: impl Into<String>) {
        self.toast.set(Some(text.into()));
        self.toast_until
            .with(|until| *until = crate::log::now_ms() + 3_000);
    }

    pub fn log(&self, level: Level, action: Action, text: impl Into<String>) {
        self.buf.with(|b| b.push(level, action, text));
        self.refresh_logs();
    }

    /// 用当前筛选条件刷新快照（内容/筛选都没变时直接跳过）。
    pub fn refresh_logs(&self) {
        let level = self.log_level.get();
        let action = self.log_action.get();
        let rev = self.buf.with(|b| b.revision());
        let changed = self.log_revision.with(|r| *r != rev)
            || self.log_filter.with(|f| *f != (level, action));
        if !changed {
            return;
        }
        let next = self.buf.with(|b| b.filtered(level, action));
        if self.animates() && self.tab.get() == Tab::Logs {
            animate_layout(super::motion::list_animation());
        }
        self.logs.set(next);
        self.log_revision.with(|r| *r = rev);
        self.log_filter.with(|f| *f = (level, action));
    }

    /// 概览路由动画：只在概览页且允许动效时循环。
    pub fn sync_route_anim(&self) {
        let should = self.animates() && self.tab.get() == Tab::Overview;
        self.route_running.with(|running| {
            if should && !*running {
                *running = true;
                let mut timing = KeyframeTiming::new(super::motion::ROUTE_IDLE_MS);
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

    /// 拉取网关最近路由事件（只在概览页且网关运行时读）。
    fn sync_route_events(&self) {
        if self.tab.get() != Tab::Overview || !crate::gateway::started() {
            return;
        }
        // 没有新 seq 就别每秒克隆整条事件队列。
        let seen = self.route_seen.with(|s| *s);
        if crate::gateway::route_seq() <= seen {
            return;
        }
        let mut next = crate::gateway::recent_routes();
        if next.is_empty() {
            return;
        }
        // 只保留最近 12 条给舞台和列表用。
        if next.len() > 12 {
            next.drain(0..next.len() - 12);
        }
        self.play_new_events(&next);
        let changed = self
            .route_events
            .with(|cur| cur.last().map(|e| e.seq) != next.last().map(|e| e.seq));
        if changed {
            self.route_events.set(next);
        }
    }

    fn sync_gateway_metrics(&self) {
        // 概览页才拉，避免无意义刷新；未启动也允许读空。
        if self.tab.get() != Tab::Overview {
            return;
        }
        let version = crate::gateway::metrics_version();
        if version == self.gateway_metrics_version.with(|v| *v) {
            return;
        }
        let next = crate::gateway::recent_metrics();
        let changed = self.gateway_metrics.with(|cur| {
            cur.len() != next.len() || cur.last().map(|r| r.ts_ms) != next.last().map(|r| r.ts_ms)
        });
        if changed {
            self.gateway_metrics.set(next);
        }
        self.gateway_metrics_version.with(|v| *v = version);
    }

    /// 新事件到来时发一个飞行包（固定槽位轮转）和一个 hub 脉冲。
    fn play_new_events(&self, events: &[crate::gateway::server::RouteEvent]) {
        let newest = events.last().map(|e| e.seq).unwrap_or(0);
        let mut fresh = Vec::new();
        self.route_seen.with(|seen| {
            if newest > *seen {
                fresh = events
                    .iter()
                    .filter(|e| e.seq > *seen)
                    .cloned()
                    .collect();
                *seen = newest;
            }
        });
        if fresh.is_empty() {
            return;
        }
        if !self.animates() {
            // 关闭动效：包不可见（进度停在 1），不留残影。
            for slot in &self.route_flights {
                slot.set(1.0);
            }
            self.route_pulse.set(1.0);
            return;
        }
        // 当前 agent 的分行（与画布一致：最新在前，最多 3 个）。
        let mut agents: Vec<&str> = Vec::new();
        for ev in events.iter().rev() {
            if !agents.contains(&ev.agent.as_str()) {
                agents.push(&ev.agent);
            }
            if agents.len() == 3 {
                break;
            }
        }
        let n = agents.len().max(1) as f32;
        // 最多播最新的两条：回到概览时不把积压的事件一下全飞完。
        for e in fresh.iter().rev().take(2).rev() {
            let i = self.route_next_slot.with(|s| {
                let i = *s;
                *s = (i + 1) % self.route_flights.len();
                i
            });
            let idx = agents.iter().position(|a| *a == e.agent).unwrap_or(0) as f32;
            self.route_flight_info.with(|infos| {
                infos[i] = FlightInfo {
                    seq: e.seq,
                    failed: e.status == 0 || e.status >= 400,
                    retried: e.tries.len() > 1,
                    agent: e.agent.clone(),
                    offset: (idx - (n - 1.0) * 0.5) * 12.0,
                };
            });
            let p = self.route_flights[i];
            p.set(0.0);
            let mut timing = KeyframeTiming::new(super::motion::ROUTE_FLIGHT_MS);
            timing.iterations = Some(1);
            timing.easing = super::motion::route_flight_easing();
            p.keyframes([Keyframe::new(0.0), Keyframe::new(1.0)], timing);
        }
        self.route_pulse.set(0.0);
        let mut timing = KeyframeTiming::new(super::motion::ROUTE_PULSE_MS);
        timing.iterations = Some(1);
        timing.easing = Easing::EaseOut;
        self.route_pulse
            .keyframes([Keyframe::new(0.0), Keyframe::new(1.0)], timing);
    }

    /// 一个飞行槽位是不是失败包（失败画成环）。
    pub fn flight_failed(&self, slot: usize) -> bool {
        self.route_flight_info
            .with(|infos| infos.get(slot).map(|i| i.failed).unwrap_or(false))
    }

    /// 一个飞行槽位的来源行偏移。
    pub fn flight_offset(&self, slot: usize) -> f32 {
        self.route_flight_info
            .with(|infos| infos.get(slot).map(|i| i.offset).unwrap_or(0.0))
    }

    /// 一个飞行槽位的失败请求是否改试过下一个成员。
    pub fn flight_retried(&self, slot: usize) -> bool {
        self.route_flight_info
            .with(|infos| infos.get(slot).map(|i| i.retried).unwrap_or(false))
    }

    /// 一个飞行槽位来自哪个 agent（用于上色）。
    pub fn flight_agent(&self, slot: usize) -> String {
        self.route_flight_info
            .with(|infos| infos.get(slot).map(|i| i.agent.clone()).unwrap_or_default())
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
        let was_auto = self.config.get().auto_probe;
        let is_auto = cfg.auto_probe;
        self.config.set(cfg);
        if is_auto && !was_auto {
            // 自动优选从关到开：不等完整周期，1 秒后先测一轮（和首次启动开着时的节奏一致）。
            self.next_probe_at
                .with(|t| *t = crate::log::now_ms() + 1_000);
            self.countdown.set(1);
            self.log(
                Level::Info,
                Action::Config,
                "自动优选已开启，1 秒后开始首次检测",
            );
        } else {
            // 改间隔要立刻重排下一轮：只改 countdown 显示会被 tick 每秒算回旧的 next_probe_at。
            // 自动优选关着时 schedule_next 只做停摆（哨兵值），不会误排检测。
            self.schedule_next();
            if !is_auto && was_auto {
                self.log(
                    Level::Info,
                    Action::Config,
                    "自动优选已关闭，不再自动检测或更新 hosts（仍可手动检测）",
                );
            }
        }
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

    /// 保存网关配置；网关没在跑时顺手启动，已在跑时热更新（监听地址与总开关除外）。
    pub fn save_gateway(&self, mut cfg: GatewayConfig) {
        let fixed = cfg.sanitize();
        if self.expand_free_groups(&mut cfg) {
            self.log(
                Level::Info,
                Action::Config,
                "free 分组已按目录展开成具体模型",
            );
        }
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
        let is_enabled = cfg.enabled;
        self.gateway.set(cfg.clone());
        self.refresh_provider_models();
        self.refresh_provider_status();
        self.sync_route_events();
        self.log(Level::Info, Action::Config, "网关配置已保存");
        if running && !is_enabled {
            // 开关关：真的停掉运行中的网关（以前是热更新把 enabled 回滚，
            // 界面显示关、网关却还在跑，两边不一致）。
            crate::gateway::stop_gateway();
            self.gateway_running.set(false);
            self.log(Level::Info, Action::Config, "网关已停止");
            return;
        }
        if running {
            match crate::gateway::apply_config(cfg) {
                Ok(notes) => {
                    self.log(Level::Info, Action::Config, "网关配置已热更新");
                    for note in notes {
                        self.log(Level::Skip, Action::Config, note);
                    }
                }
                Err(e) => self.log(
                    Level::Error,
                    Action::Config,
                    format!("网关热更新失败（重启后生效）: {e}"),
                ),
            }
            return;
        }
        if is_enabled {
            crate::gateway::start_default();
            self.gateway_running.set(crate::gateway::started());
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
                    "网关未启动（未填 key 或监听被占用等，详见日志）"
                },
            );
        }
    }

    // ------------------------------------------------------------ 接入

    /// 当前目标的接入选项。
    pub fn provider_settings(&self) -> crate::providers::settings::TargetSettings {
        self.integration
            .get()
            .get(self.provider_target.get())
            .clone()
    }

    /// 当前目标生效的默认模型。
    pub fn provider_default(&self) -> String {
        self.provider_settings()
            .resolve_default(&self.provider_models.get())
    }

    pub fn save_integration(&self, cfg: IntegrationSettings) {
        if let Err(e) = cfg.save() {
            self.log(Level::Error, Action::Config, format!("保存接入设置失败: {e}"));
            return;
        }
        self.integration.set(cfg);
    }

    pub fn toggle_provider_option(&self, id: &str) {
        let target = self.provider_target.get();
        let Some(option) = self
            .provider_options
            .get()
            .into_iter()
            .find(|o| o.id() == id)
        else {
            return;
        };

        // 网关还没启用：先加进网关（组启用 / 直连模型白名单），
        // 再把当前客户端勾上，避免往客户端写一个会 404 的模型。
        if !option.enabled {
            self.enable_gateway_option(id);
            let mut cfg = self.integration.get();
            let s = cfg.get_mut(target);
            if let Some(list) = &mut s.models
                && !list.iter().any(|x| x == id)
            {
                list.push(id.to_string());
            }
            self.save_integration(cfg);
            return;
        }

        let all = self.provider_models.get();
        let mut cfg = self.integration.get();
        cfg.get_mut(target).toggle(id, &all);
        self.save_integration(cfg);
    }

    /// 把一个接入页条目加进网关（组 → 启用；直连模型 → 白名单）。
    fn enable_gateway_option(&self, id: &str) {
        let mut cfg = self.gateway.get();
        if let Some(g) = cfg
            .groups
            .iter_mut()
            .find(|g| format!("group/{}", g.id) == id)
        {
            if g.enabled {
                return;
            }
            g.enabled = true;
        } else if !cfg.enabled_models.iter().any(|x| x == id) {
            cfg.enabled_models.push(id.to_string());
        } else {
            return;
        }
        self.save_gateway(cfg);
    }

    /// 启用/停用一个直连模型（网关对外提供的集合）。
    pub fn toggle_gateway_model(&self, id: &str) {
        let mut cfg = self.gateway.get();
        if let Some(i) = cfg.enabled_models.iter().position(|x| x == id) {
            cfg.enabled_models.remove(i);
        } else {
            cfg.enabled_models.push(id.to_string());
        }
        self.save_gateway(cfg);
    }

    pub fn set_provider_default(&self, id: String) {
        let target = self.provider_target.get();
        let mut cfg = self.integration.get();
        cfg.get_mut(target).default_model = id;
        self.save_integration(cfg);
    }

    pub fn cycle_provider_default(&self) {
        let target = self.provider_target.get();
        let all = self.provider_models.get();
        let mut cfg = self.integration.get();
        cfg.get_mut(target).cycle_default(&all);
        self.save_integration(cfg);
    }

    pub fn set_provider_scoped(&self, on: bool) {
        let target = self.provider_target.get();
        if target != Target::Pi {
            self.log(
                Level::Skip,
                Action::Provider,
                "scoped models 只对 pi 生效",
            );
            return;
        }
        let mut cfg = self.integration.get();
        cfg.get_mut(target).scoped_models = on;
        self.save_integration(cfg);
    }

    /// free 组还是 `free:*` 模式时，按当前目录展开成具体成员：
    /// 已有成员的顺序保留（就是优先级），新免费模型补在末尾。
    fn expand_free_groups(&self, cfg: &mut GatewayConfig) -> bool {
        let Some(catalog) = crate::gateway::catalog::Catalog::load_cached() else {
            return false;
        };
        let mut changed = false;
        for g in cfg.groups.iter_mut() {
            changed |= crate::gateway::group::expand_free(g, &catalog);
        }
        changed
    }

    /// 网关配置/目录变了之后重算模型表。
    pub fn refresh_provider_models(&self) {
        let cfg = self.gateway.get();
        let catalog = crate::gateway::catalog::Catalog::load_cached().unwrap_or_default();
        self.provider_models
            .set(providers::models::gateway_models(&cfg, &catalog));
        self.provider_options
            .set(providers::models::model_options(&cfg, &catalog));
    }

    pub fn refresh_provider_status(&self) {
        self.provider_status
            .set(providers::status_all(&self.gateway.get()));
    }

    /// 网关刷新目录后如果免费模型变了，重新展开分组并同步已接入的客户端。
    ///
    /// 分组本身是 `free:*` 模式，不需要改 `gateway.json`；要更新的是
    /// 展开后的模型元数据，以及 pi / opencode 里写下的那份清单。
    pub fn sync_catalog_changes(&self) {
        // 没有上游 key（或网关关着）根本拉不到新目录，什么都不改。
        let cfg = self.gateway.get();
        if !cfg.enabled || cfg.upstream_key.trim().is_empty() {
            return;
        }
        let marker = crate::gateway::sync::SyncMarker::real();
        let Some(change) = marker.read() else {
            return;
        };
        if self.catalog_sync_at.with(|t| *t >= change.at_ms) {
            return;
        }
        self.catalog_sync_at.with(|t| *t = change.at_ms);

        self.log(
            Level::Info,
            Action::Provider,
            format!("上游目录变化：{}", change.summary()),
        );
        // free 组还是模式的话，按新目录展开成具体成员（顺序即优先级）。
        let mut cfg = self.gateway.get();
        if self.expand_free_groups(&mut cfg) {
            if let Err(e) = cfg.save() {
                self.log(
                    Level::Error,
                    Action::Config,
                    format!("保存网关配置失败: {e}"),
                );
            } else {
                self.gateway.set(cfg.clone());
                self.log(
                    Level::Info,
                    Action::Config,
                    "free 分组已按目录展开成具体模型",
                );
            }
        }
        self.refresh_provider_models();

        let all = self.provider_models.get();
        let mut synced: Vec<&str> = Vec::new();
        let mut failed = false;
        for target in Target::ALL {
            if !providers::journal::Journal::real().has_active(target) {
                continue;
            }
            let settings = self.integration.get().get(target).clone();
            match providers::apply(target, &cfg, &all, &settings) {
                Ok(_) => synced.push(target.label()),
                Err(e) => {
                    failed = true;
                    self.log(
                        Level::Error,
                        Action::Provider,
                        format!("自动同步 {} 失败: {e}", target.label()),
                    );
                }
            }
        }
        if !synced.is_empty() {
            self.log(
                Level::Apply,
                Action::Provider,
                format!("已按新目录同步 {} 的网关模型", synced.join(" / ")),
            );
        }
        self.refresh_provider_status();
        // 失败时保留标记：下次目录变化或重启后再试，避免每秒重试。
        if !failed {
            marker.clear(change.at_ms);
        }
    }

    /// 一个目标的现场状态。
    pub fn provider_status_of(&self, t: Target) -> TargetStatus {
        self.provider_status
            .get()
            .get(t.index())
            .cloned()
            .unwrap_or_default()
    }

    /// 一键应用：把网关供应商、勾选的模型与默认模型写进当前目标。
    pub fn apply_provider(&self) {
        let target = self.provider_target.get();
        let cfg = self.gateway.get();
        let all = self.provider_models.get();
        let settings = self.provider_settings();
        let (level, ok, text) = match providers::apply(target, &cfg, &all, &settings) {
            Ok(r) if r.unchanged => (
                Level::Info,
                true,
                format!("{} 已经是最新的，没有变化", target.label()),
            ),
            Ok(r) => (
                Level::Apply,
                true,
                format!(
                    "接入 {} ✓ 供应商 {} · {} 个模型 · 写了 {} 个文件",
                    target.label(),
                    cfg.provider,
                    r.models,
                    r.written.len()
                ),
            ),
            Err(e) => (
                Level::Error,
                false,
                format!("接入 {} 失败: {e}", target.label()),
            ),
        };
        self.log(level, Action::Provider, text.clone());
        self.provider_notice
            .set(Some(ProviderNotice { ok, text: text.clone() }));
        self.show_toast(text);
        self.refresh_provider_status();
    }

    /// 一键撤销：指针级还原；有冲突时先问。
    pub fn undo_provider(&self) {
        let target = self.provider_target.get();
        let plan = match providers::plan_undo(target) {
            Ok(p) => p,
            Err(e) => {
                self.log(Level::Skip, Action::Provider, e.clone());
                self.provider_notice.set(Some(ProviderNotice {
                    ok: false,
                    text: e,
                }));
                return;
            }
        };

        if !plan.has_conflicts() {
            self.finish_undo(target, &plan, providers::journal::ConflictMode::Skip);
            return;
        }

        let st = self.handle();
        let conflicts = plan.conflicts.len();
        spawn(async move {
            let r = nsh_base::alert_dialog()
                .title("撤销接入")
                .description(format!(
                    "{conflicts} 个字段在接入后被改过。\n跳过冲突：只撤其它字段；整份恢复：用接入前的备份覆盖冲突文件。"
                ))
                .action("skip", "跳过冲突")
                .action("restore", "整份恢复")
                .cancel("cancel", "取消")
                .show()
                .await;
            let mode = match r {
                Ok(r) => match r.action.as_deref() {
                    Some("skip") => providers::journal::ConflictMode::Skip,
                    Some("restore") => providers::journal::ConflictMode::Restore,
                    _ => providers::journal::ConflictMode::Cancel,
                },
                Err(_) => providers::journal::ConflictMode::Cancel,
            };
            st.finish_undo(target, &plan, mode);
        });
    }

    fn finish_undo(
        &self,
        target: Target,
        plan: &providers::journal::UndoPlan,
        mode: providers::journal::ConflictMode,
    ) {
        use providers::journal::ConflictMode;
        let (level, ok, text) = match providers::apply_undo(plan, mode) {
            Ok(_) if mode == ConflictMode::Cancel => (
                Level::Skip,
                true,
                "撤销已取消".to_string(),
            ),
            Ok(r) => (
                Level::Apply,
                true,
                format!(
                    "撤销 {} ✓ 恢复 {} 个文件（跳过 {}）{}",
                    target.label(),
                    r.restored.len(),
                    r.skipped,
                    if r.retained {
                        "（仍有未撤内容，已保留接入记录，可再次撤销）"
                    } else {
                        ""
                    }
                ),
            ),
            Err(e) => (Level::Error, false, format!("撤销失败: {e}")),
        };
        self.log(level, Action::Provider, text.clone());
        self.provider_notice
            .set(Some(ProviderNotice { ok, text: text.clone() }));
        self.show_toast(text);
        self.refresh_provider_status();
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
        let gateway = self.gateway.get();
        let pcfg = probe_config(&cfg, &gateway);
        let alpha = cfg.ema_alpha;
        let candidates = crate::net::default_candidates();

        self.phase.set(Phase::Probing);
        self.progress.set(Some(Progress {
            stage: ProgressStage::Coarse,
            done: 0,
            total: candidates.len(),
            ip: String::new(),
            detail: "生成候选".to_string(),
        }));
        if manual {
            self.log(Level::Info, Action::Probe, "手动检测开始");
        } else {
            self.log(Level::Info, Action::Probe, "定时检测开始");
        }

        let st = self.handle();

        // 探测线程不能直接写 Signal（NSH 要求引擎线程写）。回调只发到通道，
        // 由下面这个 UI 任务在引擎线程上写回信号，进度才能实时刷新。
        let (progress_tx, progress_rx) = mpsc::channel::<Progress>();
        let progress_tx = Arc::new(Mutex::new(progress_tx));
        let on_progress: probe::ProgressFn = Arc::new(move |p| {
            if let Ok(tx) = progress_tx.lock() {
                let _ = tx.send(p);
            }
        });
        let progress_rx = Arc::new(Mutex::new(progress_rx));
        let ui_progress = st.clone();
        spawn(async move {
            loop {
                let rx = Arc::clone(&progress_rx);
                let got = nsh_core::element::blocking(move || rx.lock().unwrap().recv()).await;
                match got {
                    Ok(Ok(p)) if p.stage != ProgressStage::Done => {
                        ui_progress.progress.set(Some(p))
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(_)) | Err(_) => break,
                }
            }
        });

        spawn(async move {
            let report = nsh_core::element::blocking(move || {
                probe::run_with_progress(&pcfg, candidates, on_progress)
            })
            .await
            .unwrap_or_default();

            // 一轮 Report 只摘要一次；日志文案先取出来，避免重复克隆 api/colo。
            let summary = Summary::from_report(&report);
            let colo_line = summary.colo_line();
            let api_line = summary.api_line();
            st.summary.set(Some(summary));
            st.api_rows.set(report.api.clone());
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

            // 当前绑定的 IP 如果在本轮候选里，补上机房与延迟（hosts 里只有 IP）。
            // 它若慢到被门槛过滤也有 observed 里的新鲜观测可更新——否则当前分数
            // 永远停在旧值，劣化判定永远看不见它变差。
            if let Some(cur) = st.current.get()
                && let Some(hit) = report
                    .samples
                    .iter()
                    .find(|s| s.ip == cur.ip)
                    .or_else(|| report.observed.iter().find(|s| s.ip == cur.ip))
            {
                // 跨轮再做一次 EMA：本轮样本只是观测值，当前分数要跟着走势走
                let observed = hit.score_ms();
                let smoothed = cur.score_ms.filter(|v| *v > 0).map_or(observed, |prev| {
                    (alpha * observed as f64 + (1.0 - alpha) * prev as f64).round() as u32
                });
                st.current.set(Some(CurrentInfo {
                    colo: Some(hit.colo.clone()),
                    tls_ms: Some(hit.tls_ms),
                    score_ms: Some(smoothed),
                    rank_ms: Some(hit.rank_ms()),
                    jitter_ms: Some(hit.jitter_ms),
                    ..cur
                }));
            }

            st.log(Level::Info, Action::Probe, report_line(&report));
            st.log(Level::Info, Action::Probe, format!("机房分布 {colo_line}"));
            st.log(Level::Info, Action::Probe, api_line);
            if let Some(p) = proxy {
                st.log(
                    Level::Skip,
                    Action::Probe,
                    format!("出口 IP {p} — 检测到代理/VPN，hosts 优选效果有限"),
                );
            }

            st.progress.set(None);
            st.phase.set(Phase::Idle);
            st.schedule_next();
            st.decide_and_maybe_apply();
        });
    }

    /// 决策；守护模式且判定要换时直接应用。
    pub fn decide_and_maybe_apply(&self) {
        let cfg = self.config.get();
        let pool = self.candidates.get();
        // 「连续确认」只对同一个候选计数：最优候选换人时清零重来。
        let candidate_ip = decide::best_eligible(&pool, &cfg).map(|s| s.ip);
        if self.better_ip.with(|v| v.clone()) != candidate_ip {
            self.better_ip.with(|v| *v = candidate_ip);
            self.consecutive_better.with(|n| *n = 0);
        }
        let mut cur = self.current_input();

        // 两个计数器都在决策前更新，本轮就能看到「连续第 N 轮」
        if let Some(c) = &mut cur {
            let bad = if c.score_ms > cfg.degrade_ms {
                self.consecutive_bad.with(|n| *n = n.saturating_add(1));
                self.consecutive_bad.with(|n| *n)
            } else {
                self.consecutive_bad.with(|n| *n = 0);
                0
            };
            c.consecutive_bad = bad;
        }
        let d = decide::decide(cur.as_ref(), &pool, &cfg);
        let (level, text) = decision_log(&d);
        self.log(level, Action::Decide, text);

        let better = d.is_apply() || matches!(d, Decision::Keep(KeepReason::AwaitingConfirmation));
        self.consecutive_better.with(|n| {
            *n = if better { n.saturating_add(1) } else { 0 }
        });
        if !better {
            return;
        }

        if !d.is_apply() {
            return;
        }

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
        let score = sample.score_ms();
        let jitter = sample.jitter_ms;
        spawn(async move {
            if confirm {
                let answer = nsh_base::alert_dialog()
                    .title("确认写入 hosts")
                    .description(format!(
                        "把 {} 指向 {}（{} · TTFB {} ms / 抖动 {} ms）？\n将影响：{}",
                        domains.join(" / "),
                        ip,
                        colo,
                        score,
                        jitter,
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
                        score_ms: Some(score),
                        rank_ms: Some(sample.rank_ms()),
                        jitter_ms: Some(jitter),
                        applied_at_ms: Some(crate::log::now_ms()),
                    }));
                    st.last_error.set(None);
                    st.phase.set(Phase::Idle);
                    st.consecutive_bad.with(|n| *n = 0);
                    st.consecutive_better.with(|n| *n = 0);
                    st.better_ip.with(|v| *v = None);
                    st.show_toast(format!("已应用 {ip}"));
                }
                Ok(Err(e)) => {
                    st.log(Level::Error, Action::Apply, format!("{e}"));
                    st.show_toast(format!("写入失败：{e}"));
                    st.last_error.set(Some(e.to_string()));
                    st.phase.set(Phase::Error(e.to_string()));
                    if matches!(e, ApplyError::TaskMissing | ApplyError::TaskOutdated) {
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

    /// 手动“立即应用”：先决策，再走确认。
    pub fn apply_best_now(&self) {
        let cfg = self.config.get();
        let pool = self.candidates.get();
        if pool.is_empty() {
            self.log(Level::Skip, Action::Apply, "还没有候选，先检测");
            return;
        }
        let cur = self.current_input();
        let d = decide::decide(cur.as_ref(), &pool, &cfg);
        match d {
            Decision::Apply { .. } => {
                // 手动应用不看节流：这是人的意图（由 apply_sample 走确认/执行）。
                self.apply_sample(&d, true);
            }
            Decision::Keep(reason) => {
                // 手动时允许钉住当前最优合格候选，但必须经过与决策相同的过滤/优先级规则。
                let Some(best) = decide::best_eligible(&pool, &cfg) else {
                    self.log(
                        Level::Skip,
                        Action::Apply,
                        format!("没有合格候选可应用（{}）", reason.text()),
                    );
                    return;
                };
                if cur.as_ref().is_some_and(|c| c.ip == best.ip) {
                    self.log(
                        Level::Skip,
                        Action::Apply,
                        format!("当前已是最优 {} ({})", best.ip, best.colo),
                    );
                    return;
                }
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

    fn current_input(&self) -> Option<Current> {
        let cur = self.current.get()?;
        let last = cur.applied_at_ms.unwrap_or(0);
        let now = crate::log::now_ms();
        Some(Current {
            ip: cur.ip,
            colo: cur.colo.unwrap_or_default(),
            tls_ms: cur.tls_ms.unwrap_or(0),
            score_ms: cur.score_ms.unwrap_or(0),
            rank_ms: cur.rank_ms.or(cur.score_ms).unwrap_or(0),
            since_last_apply: Duration::from_millis(now.saturating_sub(last)),
            consecutive_bad: self.consecutive_bad.with(|n| *n),
            consecutive_better: self.consecutive_better.with(|n| *n),
        })
    }

    // ------------------------------------------------------------ Go 额度

    /// 刷新 OpenCode Go 用量（5 小时/周/月）。`force` 忽略 60s 节流。
    pub fn refresh_gateway_usage(&self, force: bool) {
        let cfg = self.gateway.get();
        let key = cfg.upstream_key.trim().to_string();
        if key.is_empty() {
            self.gateway_usage_loading.set(false);
            self.gateway_usage_error.set(None);
            self.gateway_usage.set(None);
            self.gateway_usage_at.with(|t| *t = 0);
            return;
        }
        if self.gateway_usage_loading.get() {
            return;
        }
        let now = crate::log::now_ms();
        let last = self.gateway_usage_at.with(|t| *t);
        if !force && now.saturating_sub(last) < 60_000 {
            return;
        }
        let base = cfg.upstream_base.clone();
        let proxy = cfg.proxy.clone();
        let timeout = std::time::Duration::from_secs(cfg.request_timeout_seconds.max(10));
        self.gateway_usage_loading.set(true);
        self.gateway_usage_error.set(None);
        let s = self.clone();
        spawn(async move {
            let result = async {
                let up = crate::gateway::upstream::Upstream::new(&base, &key, &proxy, timeout)
                    .map_err(|e| e.to_string())?;
                up.fetch_usage().await.map_err(|e| e.to_string())
            }
            .await;
            match result {
                Ok(usage) => {
                    s.gateway_usage_at.with(|t| *t = crate::log::now_ms());
                    s.gateway_usage.set(Some(usage));
                    s.gateway_usage_error.set(None);
                }
                Err(e) => {
                    s.gateway_usage_error.set(Some(e));
                }
            }
            s.gateway_usage_loading.set(false);
        });
    }

    // ------------------------------------------------------------ 定时

    pub fn schedule_next(&self) {
        if !self.config.get().auto_probe {
            // 关着就停摆：哨兵值 + 倒计时归零。手动检测完成后也会走到这里，
            // 不会因为点过一次检测就悄悄打开周期调度。
            self.next_probe_at.with(|t| *t = u64::MAX);
            self.countdown.set(0);
            return;
        }
        let secs = self.config.get().interval_minutes.saturating_mul(60);
        self.next_probe_at
            .with(|t| *t = crate::log::now_ms() + secs as u64 * 1000);
        self.countdown.set(secs);
    }

    /// 每秒调用一次。
    pub fn tick(&self) {
        // 网关线程自己启停/退出时 started() 会变，同步到信号让开关跟随真实状态。
        let running = crate::gateway::started();
        if self.gateway_running.get() != running {
            self.gateway_running.set(running);
        }
        if self.toast.get().is_some() && crate::log::now_ms() >= self.toast_until.with(|t| *t)
        {
            self.toast.set(None);
        }
        self.tick_breath();
        // 目录变化同步不受探测暂停影响
        self.sync_catalog_changes();
        self.sync_route_events();
        self.sync_gateway_metrics();
        self.refresh_gateway_usage(false);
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

        if !self.config.get().auto_probe {
            // 自动优选关闭：停摆期间 tick 只做上面的同步类工作，不算倒计时、不触发检测。
            self.countdown.set(0);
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

/// 启动时首次检测的时刻：开头时优选立刻排一轮（给 UI 让出起步时间），关着停摆。
/// 哨兵值 `u64::MAX` 表示不调度（tick 的自动开关联着时直接跳过，不止靠它）。
fn initial_next_probe_at(auto_probe: bool, now_ms: u64) -> u64 {
    if auto_probe {
        now_ms + 5_000
    } else {
        u64::MAX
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
    fn initial_schedule_follows_auto_probe_switch() {
        assert_eq!(initial_next_probe_at(true, 1_000_000), 1_005_000);
        assert_eq!(initial_next_probe_at(false, 1_000_000), u64::MAX);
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
                ttfb_ms: 233,
                jitter_ms: 18,
                ema_ms: 228,
                loc: Some("CN".into()),
                exit_ip: None,
                samples: 1,
                api_ms: None,
                chat_ms: None,
            }],
            colo_histogram: vec![("SIN".into(), 15), ("NRT".into(), 1)],
            coarse_elapsed: Duration::from_millis(187),
            fine_elapsed: Duration::from_millis(10_030),
            ..Default::default()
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
                ttfb_ms: 2,
                jitter_ms: 0,
                ema_ms: 2,
                loc: None,
                exit_ip: None,
                samples: 1,
                api_ms: None,
                chat_ms: None,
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
    fn summary_shows_api_results() {
        let mut s = Summary::default();
        assert_eq!(s.api_line(), "API 探测未启用");
        s.api_ms = 320;
        s.api_rows.push(ApiResult {
            ip: "1.2.3.4".into(),
            models_ms: Some(480),
            models_status: Some(403),
            chat_ms: None,
            chat_status: None,
            chat_model: String::new(),
            note: String::new(),
        });
        assert_eq!(s.api_line(), "API 探测 1.2.3.4 480ms（320 ms）");
    }

    #[test]
    fn probe_config_maps_every_field() {
        let cfg = Config::default();
        let mut gateway = GatewayConfig::default();
        gateway.upstream_key = "sk-test".into();
        let p = probe_config(&cfg, &gateway);
        assert_eq!(p.sni, "opencode.ai");
        assert_eq!(p.fine_top_k, 64);
        assert_eq!(p.workers, 32);
        assert_eq!(p.colos, cfg.colos);
        assert_eq!(p.max_ttfb_ms, 400);
        assert_eq!(p.rounds, 3);
        assert_eq!(p.max_jitter_ms, 150);
        assert_eq!(p.api_key, "sk-test");
        assert_eq!(p.api_model, "subq-savant-1.4-free");
        assert_eq!(p.api_top_k, 5);
        assert_eq!(p.api_rounds, 2);
        assert!((p.ema_alpha - 0.4).abs() < f64::EPSILON);
        assert_eq!(p.coarse_timeout.as_millis() as u64, 800);
    }

    #[test]
    fn tab_labels() {
        let labels: Vec<_> = Tab::ALL.iter().map(|t| t.label()).collect();
        // 概览是首页放第一，其后网关优先（见 D35）
        assert_eq!(labels, vec!["概览", "网关", "接入", "优选", "日志", "设置"]);
    }
}
