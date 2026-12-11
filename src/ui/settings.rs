//! 设置页：系统、权限与高级只读项。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::config::Config;

const ICON_POWER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2.5v9M6.3 5.7a9 9 0 1 0 11.4 0"/></svg>"##;
const ICON_SPARKLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/><path d="m19 15 .8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8z"/></svg>"##;
const ICON_SHIELD: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2.5 4.5 5.5v6c0 4.6 3.1 8.6 7.5 10 4.4-1.4 7.5-5.4 7.5-10v-6z"/><path d="m9 12 2 2 4-4"/></svg>"##;
const ICON_CODE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m8 7-5 5 5 5M16 7l5 5-5 5M14 4l-4 16"/></svg>"##;

pub fn page(st: AppState) -> View {
    let t = theme();
    view()
        .w_full()
        .flex_1()
        .child(
            scroll().w_full().h_full().child(
                view()
                    .w_full()
                    .p(px(16.0))
                    .gap(px(16.0))
                    .child(system_section(st.clone()))
                    .child(permissions_section(st.clone()))
                    .child(advanced_section(st)),
            ),
        )
        .border_color(t.border)
}

// ------------------------------------------------------------ 系统

fn system_section(st: AppState) -> View {
    let s_login = st.clone();
    let s_anim = st.clone();
    w::setting_group(
        "系统",
        vec![
            w::setting_card(
                ICON_POWER,
                "开机自启",
                "登录 Windows 时在托盘里静默启动",
                {
                    let on = {
                        let s = s_login.clone();
                        move || s.config.get().launch_at_login
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let value = !s_login.config.get().launch_at_login;
                        s_login.set_launch_at_login(value);
                    })
                },
            ),
            w::setting_card(
                ICON_SPARKLE,
                "界面动画",
                "页面切换与指示器滑动；系统要求减少动效时自动关闭",
                {
                    let on = {
                        let s = s_anim.clone();
                        move || s.config.get().ui_animations
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let mut cfg = s_anim.config.get();
                        cfg.ui_animations = !cfg.ui_animations;
                        s_anim.save_config(cfg);
                    })
                },
            ),
        ],
    )
}

// ------------------------------------------------------------ 权限

fn permissions_section(st: AppState) -> View {
    let s_state = st.clone();
    let s_tone = st.clone();
    let s_note = st.clone();
    let s_boot = st.clone();
    let s_recheck = st.clone();
    w::setting_group(
        "权限",
        vec![w::feature_card(
            ICON_SHIELD,
            "提权任务",
            "自动写入 hosts 需要管理员权限",
            move || {
                if s_state.task_ready.get() {
                    "已就绪".to_string()
                } else {
                    "未就绪".to_string()
                }
            },
            move || {
                if s_tone.task_ready.get() {
                    w::success()
                } else {
                    w::warning()
                }
            },
            w::footnote(move || {
                if s_note.task_ready.get() {
                    "已就绪，可自动写入 hosts".to_string()
                } else {
                    "未就绪：点「注册/修复」，需要一次管理员授权（UAC）".to_string()
                }
            }),
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(w::ghost_button("注册/修复").on_press(move || {
                    match crate::hosts::elevate::run_bootstrap() {
                        Ok(()) => s_boot.log(
                            crate::log::Level::Info,
                            crate::log::Action::Elevate,
                            "已请求管理员授权；完成后点「重新检查」",
                        ),
                        Err(e) => s_boot.log(
                            crate::log::Level::Error,
                            crate::log::Action::Elevate,
                            e,
                        ),
                    }
                }))
                .child(w::ghost_button("重新检查").on_press(move || {
                    let ready = crate::hosts::elevate::task_status().is_ready();
                    s_recheck.task_ready.set(ready);
                    s_recheck.log(
                        if ready {
                            crate::log::Level::Info
                        } else {
                            crate::log::Level::Skip
                        },
                        crate::log::Action::Elevate,
                        if ready {
                            "提权任务已就绪"
                        } else {
                            "提权任务仍未就绪：未注册或版本过旧，点「注册/修复」"
                        },
                    );
                })),
        )],
    )
}

// ------------------------------------------------------------ 高级

fn advanced_section(st: AppState) -> View {
    let s = st;
    let desc = format!(
        "v{} · 并发、超时、阈值与配置文件位置",
        env!("CARGO_PKG_VERSION")
    );
    w::setting_group(
        "高级（只读）",
        vec![w::setting_with_body(
            ICON_CODE,
            "参数与路径",
            desc,
            view(),
            view()
                .w_full()
                .gap(px(4.0))
                .child(w::kv("粗筛并发", move || {
                    format!("{}", s.config.get().coarse_concurrency)
                }))
                .child(w::kv("粗筛超时", move || {
                    format!("{} ms", s.config.get().coarse_timeout_ms)
                }))
                .child(w::kv("精测 TopK", move || {
                    format!("{}", s.config.get().fine_top_k)
                }))
                .child(w::kv("TTFB 上限", move || {
                    format!("{} ms", s.config.get().max_ttfb_ms)
                }))
                .child(w::kv("精测轮数", move || {
                    format!("{}", s.config.get().probe_rounds)
                }))
                .child(w::kv("抖动上限", move || {
                    format!("{} ms", s.config.get().max_jitter_ms)
                }))
                .child(w::kv("API 探测 TopK", move || {
                    let n = s.config.get().api_top_k;
                    if n == 0 {
                        "关闭".to_string()
                    } else {
                        format!("{n}")
                    }
                }))
                .child(w::kv("API 探测模型", move || {
                    s.config.get().api_probe_model
                }))
                .child(w::kv("切换确认", move || {
                    format!("{} 轮", s.config.get().switch_confirm)
                }))
                .child(w::kv("EMA 权重", move || {
                    format!("{:.2}", s.config.get().ema_alpha)
                }))
                .child(w::kv("日志保留", move || {
                    format!("{} 天", s.config.get().log_keep_days)
                }))
                .child(w::kv("配置文件", || {
                    Config::path().display().to_string()
                })),
        )],
    )
}
