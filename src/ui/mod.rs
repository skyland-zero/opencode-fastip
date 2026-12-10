//! 主窗口：三段视图 + 托盘 + 定时器。
//!
//! 结构上只有这一层知道"有哪些页"，页面本身只拿 [`AppState`] 读信号。

pub mod gateway;
pub mod logs;
pub mod motion;
pub mod overview;
pub mod picker;
pub mod prompt;
pub mod providers;
pub mod settings;
pub mod state;
pub mod status;
pub mod theme;
pub mod widgets;

use nsh_base::theme;
use nsh_core::element::ImageSrc;
use nsh_core::element::desktop::{MenuItem, OpenChange, quit, set_quit_mode, set_tray, tray};
use nsh_core::prelude::*;

use state::{AppState, Tab};

/// 托盘用的单色标记。内联 SVG：不依赖运行时资源定位，
/// `cargo run` 直跑和打包后都能显示。
const MARK_SVG: &str = include_str!("../../assets/tray.svg");

/// 标题栏用的彩色宝石（与应用图标同一颗）。
const GEM_SVG: &str = include_str!("../../assets/mark.svg");

/// 根组件：托盘、每秒心跳、主窗口。
///
/// NSH 的桌面窗口模型里，根组件渲染在一个**隐藏的 host** 里；
/// 看得见的窗口要用 `window().content(..)` 声明。
/// （直接调 `main_window().show()` 是空操作：`Target::Main` 不显示。）
#[component]
pub fn App() -> impl IntoElement {
    set_quit_mode(nsh_core::desktop::QuitMode::Explicit);

    let st = AppState::new();

    // 本地网关（gateway.json 里 enabled 且有 upstream_key 才真正启动）
    crate::gateway::start_default();

    // 托盘：只放高频动作
    {
        let s = st.clone();
        set_tray(
            tray()
                .icon(ImageSrc::svg_markup(MARK_SVG))
                .tooltip(tooltip_text(&s))
                .menu([
                    MenuItem::new("立即检测").on_select({
                        let s = st.clone();
                        move || s.probe_now(true)
                    }),
                    MenuItem::new("立即应用").on_select({
                        let s = st.clone();
                        move || s.apply_best_now()
                    }),
                    MenuItem::new("暂停 1 小时").on_select({
                        let s = st.clone();
                        move || s.set_pause(state::pause_one_hour(crate::log::now_ms()))
                    }),
                    MenuItem::new("恢复").on_select({
                        let s = st.clone();
                        move || s.resume()
                    }),
                    MenuItem::separator(),
                    MenuItem::new("打开窗口").on_select({
                        let s = st.clone();
                        move || s.win_open.set(true)
                    }),
                    MenuItem::new("打开 hosts").on_select(|| {
                        let root = std::env::var_os("SystemRoot")
                            .unwrap_or_else(|| "C:\\Windows".into());
                        let _ = open_path(
                            std::path::PathBuf::from(root)
                                .join("System32")
                                .join("drivers")
                                .join("etc")
                                .join("hosts"),
                        );
                    }),
                    MenuItem::separator(),
                    MenuItem::new("退出").on_select(|| quit()),
                ]),
        );
    }

    // 每秒心跳：倒计时、到点自动检测、暂停到期恢复
    {
        let s = st.clone();
        set_interval(std::time::Duration::from_secs(1), move || s.tick());
    }

    // 启动后跟系统对一次登录项状态（只读，不改系统）
    {
        let s = st.clone();
        set_timeout(std::time::Duration::from_secs(1), move || {
            s.sync_launch_at_login();
        });
    }

    // 启动 5 秒后跑第一轮（等窗口先画出来）
    {
        let s = st.clone();
        set_timeout(std::time::Duration::from_secs(5), move || {
            s.log(
                crate::log::Level::Info,
                crate::log::Action::System,
                "启动后首次检测",
            );
            s.probe_now(true);
        });
    }

    // 主窗口：关掉只是隐藏，应用继续在托盘里跑
    {
        let s_open = st.clone();
        let s_change = st.clone();
        let s_content = st.clone();
        nsh_core::element::desktop::window()
            .id("main")
            .title("opencode-fastip")
            .attributes({
                // 隐藏系统标题栏，改由 nsh 的 TitleBar 画（系统的最小化/关闭按钮仍在）
                let mut bar = nsh_core::desktop::TitleBarOptions::default();
                bar.style = nsh_core::desktop::TitleBarStyle::Hidden;
                bar.height = Some(Points(36.0));
                let mut attrs = nsh_core::desktop::WindowAttributes::default();
                attrs.title_bar = Some(bar);
                // Windows 11 上是 Mica（`Backdrop::Window`）；旧系统自动退回不透明背景
                attrs.backdrop = Some(nsh_core::desktop::Backdrop::Window);
                attrs
            })
            .default_size(nsh_core::geometry::size(px(640.0), px(480.0)))
            .open(move || s_open.win_open.get())
            .on_open_change(move |e: &OpenChange| {
                if !e.open {
                    s_change.win_open.set(false);
                }
            })
            .content(move || root(s_content.clone()))
    }
}

fn root(st: AppState) -> View {
    let t = theme();
    view()
        .w_full()
        .h_full()
        .flex_col()
        .bg(t.background)
        .child(title_bar(st.clone()))
        .child(tab_bar(st.clone()))
        .child(
            view()
                .w_full()
                .flex_1()
                .child(page_body(st.clone(), Tab::Overview, overview::page))
                .child(page_body(st.clone(), Tab::Ip, status::page))
                .child(page_body(st.clone(), Tab::Gateway, gateway::page))
                .child(page_body(st.clone(), Tab::Providers, providers::page))
                .child(page_body(st.clone(), Tab::Logs, logs::page))
                .child(page_body(st.clone(), Tab::Settings, settings::page)),
        )
        .child(status::footer(st.clone()))
        .child(prompt::prompt_modal(st))
}

/// 当前页：切页时从切换方向的一侧滑入（绘制位移，不影响布局）。
fn page_body(st: AppState, tab: Tab, body: fn(AppState) -> View) -> impl IntoElement {
    let s = st.clone();
    let slide = st.page_slide;
    when(
        move || s.tab.get() == tab,
        move || {
            let s2 = s.clone();
            view()
                .w_full()
                .flex_1()
                .bind_translate_x(&slide)
                .child(body(s2))
        },
    )
}

/// 自绘标题栏（系统标题栏已在窗口属性里隐藏）。
///
/// `TitleBar` 自己处理拖动与系统按钮占位，这里只管标识和运行状态点。
fn title_bar(st: AppState) -> impl IntoElement {
    let t = theme();
    let s = st.clone();
    let breath = st.breath;
    nsh_base::title_bar()
        .h(px(36.0))
        .px(px(12.0))
        .gap(px(8.0))
        .bg(t.background)
        .child(
            svg(ImageSrc::svg_markup(GEM_SVG))
                .w(px(15.0))
                .h(px(16.0)),
        )
        .child(
            view()
                .w(px(8.0))
                .h(px(8.0))
                .rounded_full()
                .bind_opacity(&breath)
                .bg(move || status::phase_color(&s.phase.get())),
        )
        .child(
            text("opencode-fastip")
                .text_size(px(12.0))
                .text_color(t.muted_foreground),
        )
}

/// 顶部导航（Fluent 2 NavigationView 的 top 摆放：项高 40、指示条 2px）。
///
/// 位置固定在标题栏下方，不因 Fluent 化而改结构（见 DECISIONS 里的导航约束）。
fn tab_bar(st: AppState) -> View {
    let t = theme();
    let (primary, fg, muted_fg, hover_bg) =
        (t.primary, t.foreground, t.muted_foreground, t.muted);
    view()
        .w_full()
        .px(px(16.0))
        .border_b_1()
        .border_color(t.border)
        .child(
            nsh_base::tabs()
                .flex_row()
                .w_full()
                .gap(px(4.0))
                .indicator_style(move |s| {
                    s.bottom(px(0.0))
                        .h(px(2.0))
                        .mx(px(12.0))
                        .rounded_full()
                        .bg(primary)
                })
                .children(Tab::ALL.map(|tab| {
                    let s = st.clone();
                    let selected = {
                        let s2 = st.clone();
                        move || s2.tab.get() == tab
                    };
                    let label_color = {
                        let selected = selected.clone();
                        move || if selected() { fg } else { muted_fg }
                    };
                    nsh_base::tab()
                        .h(px(32.0))
                        .px(px(12.0))
                        .flex_row()
                        .items_center()
                        .rounded(widgets::control_radius())
                        .hover(move |s| s.bg(hover_bg))
                        .focus_visible(widgets::focus_visible_ring)
                        .selected(selected)
                        .on_press(move |_: &()| s.switch_tab(tab))
                        .child(text(tab.label()).text_size(px(13.0)).text_color(label_color))
                })),
        )
}

/// 调试用最小根组件（`OF_MINIMAL=1`），用于隔离窗口问题。
#[component]
pub fn MinimalApp() -> impl IntoElement {
    view()
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .child(text("minimal").text_size(px(20.0)))
}

fn tooltip_text(st: &AppState) -> String {
    match st.current.get() {
        Some(c) => format!(
            "{} → {} {}",
            st.config.get().probe_domain,
            c.colo_label(),
            c.tls_label()
        ),
        None => "opencode-fastip · 未绑定".to_string(),
    }
}
