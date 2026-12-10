//! 设置页：系统（自启、动画、提权）与高级只读项。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::config::Config;

pub fn page(st: AppState) -> View {
    let t = theme();
    let s = st.clone();
    view()
        .w_full()
        .flex_1()
        .child(
            scroll().w_full().h_full().child(
                view()
                    .w_full()
                    .p(px(16.0))
                    .gap(px(12.0))
                    .child(system_section(st.clone()))
                    .child(advanced_section(s)),
            ),
        )
        .border_color(t.border)
}

// ------------------------------------------------------------ 系统

fn system_section(st: AppState) -> View {
    let t = theme();
    let s = st.clone();
    let s_task = st.clone();
    let s_login = st.clone();
    w::card()
        .child(w::section("系统"))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(text("开机自启").text_size(px(13.0)))
                .child({
                    let on = {
                        let s2 = s.clone();
                        move || s2.config.get().launch_at_login
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let value = !s_login.config.get().launch_at_login;
                        s_login.set_launch_at_login(value);
                    })
                }),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(
                    view()
                        .gap(px(2.0))
                        .child(text("界面动画").text_size(px(13.0)))
                        .child(w::footnote("页面切换与指示器滑动；系统要求减少动效时自动关闭")),
                )
                .child({
                    let on = {
                        let s2 = s.clone();
                        move || s2.config.get().ui_animations
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let mut cfg = s.config.get();
                        cfg.ui_animations = !cfg.ui_animations;
                        s.save_config(cfg);
                    })
                }),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(
                    text(move || {
                        if s_task.task_ready.get() {
                            "提权任务 ✓ 已注册".to_string()
                        } else {
                            "提权任务 ⚠ 未注册".to_string()
                        }
                    })
                    .text_size(px(13.0))
                    .text_color(move || {
                        if s_task.task_ready.get() {
                            t.foreground
                        } else {
                            w::warning()
                        }
                    }),
                )
                .child(w::ghost_button("重新检查").on_press(move || {
                    let ready = crate::hosts::elevate::task_exists();
                    s_task.task_ready.set(ready);
                    s_task.log(
                        if ready {
                            crate::log::Level::Info
                        } else {
                            crate::log::Level::Skip
                        },
                        crate::log::Action::Elevate,
                        if ready {
                            "提权任务已就绪"
                        } else {
                            "提权任务仍未注册，见 scripts/bootstrap-task.ps1"
                        },
                    );
                })),
        )
        .child(w::footnote(
            "注册需要一次管理员授权：scripts\\bootstrap-task.ps1",
        ))
}

// ------------------------------------------------------------ 高级

fn advanced_section(st: AppState) -> View {
    let t = theme();
    let s = st.clone();
    let s_toggle = st.clone();
    let open = {
        let s2 = st.clone();
        move || s2.advanced_open.get()
    };
    let reveal = {
        let s3 = st.clone();
        move || s3.animates()
    };
    w::card()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(w::section("高级（只读）"))
                .child(
                    w::ghost_button(move || {
                        if s_toggle.advanced_open.get() {
                            "收起"
                        } else {
                            "展开"
                        }
                    })
                    .px(px(8.0))
                    .py(px(2.0))
                    .on_press(move || {
                        let now = s_toggle.advanced_open.get();
                        s_toggle.advanced_open.set(!now);
                    }),
                ),
        )
        .child(
            nsh_base::collapsible()
                .open(open)
                .reveal(reveal)
                .reveal_spring(Some(super::motion::reveal_spring()))
                .content(
                    view()
                        .w_full()
                        .gap(px(4.0))
                        .pt(px(4.0))
                        .child(w::kv("粗筛并发", move || {
                            format!("{}", s.config.get().coarse_concurrency)
                        }))
                        .child(w::kv("粗筛超时", move || {
                            format!("{} ms", s.config.get().coarse_timeout_ms)
                        }))
                        .child(w::kv("精测 TopK", move || {
                            format!("{}", s.config.get().fine_top_k)
                        }))
                        .child(w::kv("TLS 上限", move || {
                            format!("{} ms", s.config.get().max_tls_ms)
                        }))
                        .child(w::kv("日志保留", move || {
                            format!("{} 天", s.config.get().log_keep_days)
                        }))
                        .child(w::kv("配置文件", || Config::path().display().to_string())),
                ),
        )
        .border_color(t.border)
}
