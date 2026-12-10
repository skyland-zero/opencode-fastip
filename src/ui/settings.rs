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
                    .gap(px(16.0))
                    .child(system_group(st.clone()))
                    .child(advanced_group(s)),
            ),
        )
        .border_color(t.border)
}

// ------------------------------------------------------------ 系统

fn system_group(st: AppState) -> View {
    let s_login = st.clone();
    let s_anim = st.clone();
    let s_task = st.clone();
    w::group(
        "系统",
        vec![
            w::row("开机自启", "登录 Windows 时在托盘里静默启动", {
                let on = {
                    let s = s_login.clone();
                    move || s.config.get().launch_at_login
                };
                w::switch_pill(on, st.animates(), move || {
                    let value = !s_login.config.get().launch_at_login;
                    s_login.set_launch_at_login(value);
                })
            }),
            w::row(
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
            w::row(
                "提权任务",
                move || {
                    if s_task.task_ready.get() {
                        "已注册，可自动写入 hosts".to_string()
                    } else {
                        "未注册：需要一次管理员授权（scripts\\bootstrap-task.ps1）".to_string()
                    }
                },
                {
                    let s = st.clone();
                    w::ghost_button("重新检查").on_press(move || {
                        let ready = crate::hosts::elevate::task_exists();
                        s.task_ready.set(ready);
                        s.log(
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
                    })
                },
            ),
        ],
    )
}

// ------------------------------------------------------------ 高级

fn advanced_group(st: AppState) -> View {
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
    w::group(
        "高级（只读）",
        vec![
            w::row(
                "参数与路径",
                "并发、超时、阈值与配置文件位置",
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
            view().w_full().child(
                nsh_base::collapsible()
                    .open(open)
                    .reveal(reveal)
                    .reveal_spring(Some(super::motion::reveal_spring()))
                    .content(
                        view()
                            .w_full()
                            .pb(px(12.0))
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
                                if n == 0 { "关闭".to_string() } else { format!("{n}") }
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
                            .child(w::kv("配置文件", || Config::path().display().to_string())),
                    ),
            ),
        ],
    )
}
