//! 设置页：周期、守护、域名、机房优先级、阈值、系统。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::config::Config;
use crate::gateway::config::{mask_key, GatewayConfig};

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
                    .child(probe_section(st.clone()))
                    .child(domains_section(st.clone()))
                    .child(colos_section(st.clone()))
                    .child(threshold_section(st.clone()))
                    .child(system_section(st.clone()))
                    .child(gateway_section(st.clone()))
                    .child(advanced_section(s)),
            ),
        )
        .border_color(t.border)
}

// ------------------------------------------------------------ 检测

fn probe_section(st: AppState) -> View {
    let s = st.clone();
    let s2 = st.clone();
    w::card()
        .child(w::section("检测"))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(text("检测周期").text_size(px(13.0)))
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .children([10u32, 30, 60].map(|m| {
                            let s3 = s2.clone();
                            let active = {
                                let s4 = s2.clone();
                                move || s4.config.get().interval_minutes == m
                            };
                            interval_button(m, active, move || {
                                let mut cfg = s3.config.get();
                                cfg.interval_minutes = m;
                                s3.save_config(cfg);
                            })
                        })),
                ),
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
                        .child(text("守护模式").text_size(px(13.0)))
                        .child(w::footnote("自动应用最优结果")),
                )
                .child({
                    let s5 = s.clone();
                    let on = {
                        let s6 = s5.clone();
                        move || s6.config.get().guard_mode
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let mut cfg = s5.config.get();
                        cfg.guard_mode = !cfg.guard_mode;
                        s5.save_config(cfg);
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
                        .child(text("手动应用前确认").text_size(px(13.0)))
                        .child(w::footnote("自动定时路径不弹确认")),
                )
                .child({
                    let s6 = st.clone();
                    let on = {
                        let s7 = s6.clone();
                        move || s7.config.get().confirm_before_apply
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let mut cfg = s6.config.get();
                        cfg.confirm_before_apply = !cfg.confirm_before_apply;
                        s6.save_config(cfg);
                    })
                }),
        )
}

fn interval_button(
    minutes: u32,
    active: impl Fn() -> bool + Clone + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let t = theme();
    let (primary, card, primary_fg, fg) =
        (t.primary, t.card, t.primary_foreground, t.foreground);
    let a_bg = active.clone();
    let a_fg = active.clone();
    nsh_base::button()
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.border)
        .bg(move || if a_bg() { primary } else { card })
        .child(
            text(format!("{minutes} 分"))
                .text_size(px(12.0))
                .text_color(move || if a_fg() { primary_fg } else { fg }),
        )
        .on_press(move || on_press())
}

// ------------------------------------------------------------ 域名

fn domains_section(st: AppState) -> View {
    let t = theme();
    let s = st.clone();
    let s_add = st.clone();
    w::card()
        .child(w::section("目标域名"))
        .child(
            view()
                .w_full()
                .gap(px(4.0))
                .child(each(
                    move || s.config.get().hosts_entries,
                    |d: &String| d.clone(),
                    {
                        let s2 = st.clone();
                        move |item: ReadSignal<String>, _| {
                            let name = item.get();
                            let s3 = s2.clone();
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .py(px(4.0))
                                .child(w::mono(name.clone(), 13.0))
                                .child(
                                    w::ghost_button("✕").on_press(move || {
                                        let mut cfg = s3.config.get();
                                        cfg.hosts_entries.retain(|d| d != &name);
                                        if cfg.hosts_entries.is_empty() {
                                            s3.log(
                                                crate::log::Level::Skip,
                                                crate::log::Action::Config,
                                                "至少要留一个域名",
                                            );
                                            return;
                                        }
                                        s3.save_config(cfg);
                                    })
                                    .px(px(8.0))
                                    .py(px(2.0)),
                                )
                        }
                    },
                ))
                .child(
                    w::ghost_button("＋ 添加域名").on_press(move || {
                        let s5 = s_add.clone();
                        spawn(async move {
                            let r = nsh_base::alert_dialog()
                                .title("添加域名")
                                .description("只写域名，例如 api2.opencode.ai")
                                .input(nsh_base::AlertDialogInput::new().placeholder("域名"))
                                .action("ok", "添加")
                                .cancel("cancel", "取消")
                                .show()
                                .await;
                            if let Ok(r) = r
                                && r.action.as_deref() == Some("ok")
                            {
                                let mut cfg = s5.config.get();
                                if let Some(v) = r.value {
                                    let d = v.trim().to_ascii_lowercase();
                                    if !d.is_empty() && !cfg.hosts_entries.contains(&d) {
                                        cfg.hosts_entries.push(d);
                                        s5.save_config(cfg);
                                    }
                                }
                            }
                        });
                    }),
                )
                .child(w::footnote("改这里等于改 hosts 里写哪些域名")),
        )
        .border_color(t.border)
}

// ------------------------------------------------------------ 机房

fn colos_section(st: AppState) -> View {
    let s = st.clone();
    let s_hist = st.clone();
    let s_add = st.clone();
    w::card()
        .child(w::section("机房优选（优先级从上到下）"))
        .child(
            view()
                .w_full()
                .gap(px(4.0))
                .child(each(
                    move || s.config.get().colos,
                    |c: &String| c.clone(),
                    {
                        let s2 = st.clone();
                        move |item: ReadSignal<String>, idx: ReadSignal<usize>| {
                            let name = item.get();
                            let pos = idx.get();
                            let s_up = s2.clone();
                            let s_dn = s2.clone();
                            let s_rm = s2.clone();
                            let s_hist2 = s_hist.clone();
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .py(px(4.0))
                                .child(w::footnote(format!("{}", pos + 1)))
                                .child(view().w(px(48.0)).child(w::badge(name.clone(), w::accent())))
                                .child(
                                    view()
                                        .flex_1()
                                        .child(w::footnote(colo_status(&s_hist2, &name))),
                                )
                                .child(
                                    w::ghost_button("↑")
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .on_press(move || {
                                            let mut cfg = s_up.config.get();
                                            if pos > 0 {
                                                cfg.colos.swap(pos, pos - 1);
                                                s_up.save_config(cfg);
                                            }
                                        }),
                                )
                                .child(
                                    w::ghost_button("↓")
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .on_press(move || {
                                            let mut cfg = s_dn.config.get();
                                            if pos + 1 < cfg.colos.len() {
                                                cfg.colos.swap(pos, pos + 1);
                                                s_dn.save_config(cfg);
                                            }
                                        }),
                                )
                                .child(
                                    w::ghost_button("✕")
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .on_press(move || {
                                            let mut cfg = s_rm.config.get();
                                            cfg.colos.retain(|c| c != &name);
                                            s_rm.save_config(cfg);
                                        }),
                                )
                        }
                    },
                ))
                .child(w::ghost_button("＋ 添加机房").on_press(move || {
                    let s6 = s_add.clone();
                    spawn(async move {
                        let r = nsh_base::alert_dialog()
                            .title("添加机房")
                            .description("三字母机房码，例如 KIX / BKK / SYD")
                            .input(nsh_base::AlertDialogInput::new().placeholder("SIN"))
                            .action("ok", "添加")
                            .cancel("cancel", "取消")
                            .show()
                            .await;
                        if let Ok(r) = r
                            && r.action.as_deref() == Some("ok")
                            && let Some(v) = r.value
                        {
                            let code = v.trim().to_ascii_uppercase();
                            if code.len() == 3 && code.chars().all(|c| c.is_ascii_uppercase()) {
                                let mut cfg = s6.config.get();
                                if !cfg.colos.contains(&code) {
                                    cfg.colos.push(code);
                                    s6.save_config(cfg);
                                }
                            }
                        }
                    });
                }))
                .child(w::footnote(
                    "本轮没有任何节点落地的机房会标 ⚠（不是你写错了，是这条线路到不了）",
                )),
        )
}

fn colo_status(st: &AppState, code: &str) -> String {
    match st.summary.get() {
        None => "— 未测试".to_string(),
        Some(s) => match s.colo_hist.iter().find(|(c, _)| c == code) {
            Some((_, n)) => format!("✓ 可达 · {n} 个节点"),
            None => "⚠ 当前线路不可达".to_string(),
        },
    }
}

// ------------------------------------------------------------ 阈值

fn threshold_section(st: AppState) -> View {
    let s = st.clone();
    w::card()
        .child(w::section("切换阈值"))
        .child(w::kv(
            "明显更优才切换",
            move || format!("{:.0}%", s.config.get().switch_ratio * 100.0),
        ))
        .child(w::kv(
            "至少快",
            move || format!("{} ms", s.config.get().switch_min_ms),
        ))
        .child(w::kv(
            "最短切换间隔",
            move || format!("{} 分钟", s.config.get().min_switch_interval_minutes),
        ))
        .child(w::kv(
            "劣化判定",
            move || format!("> {} ms 连续 {} 次", s.config.get().degrade_ms, s.config.get().consecutive_bad),
        ))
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

// ------------------------------------------------------------ 网关

fn gateway_section(st: AppState) -> View {
    let t = theme();
    let animate = st.animates();
    let s = st.clone();
    let s_base = st.clone();
    let s_provider = st.clone();
    let s_url = st.clone();
    let s_key = st.clone();
    let s_on = st.clone();
    w::card()
        .child(w::section("网关（本地供应商）"))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(
                    view()
                        .gap(px(2.0))
                        .child(text("客户端供应商").text_size(px(13.0)))
                        .child(w::footnote("agent 里的模型写作 供应商/组")),
                )
                .child(w::badge(
                    move || s_provider.gateway.get().provider.clone(),
                    w::accent(),
                )),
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
                        .child(text("上游").text_size(px(13.0)))
                        .child(w::footnote(move || s_base.gateway.get().upstream_base.clone())),
                )
                .child(w::badge("OpenCode Go", w::accent())),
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
                        .child(text("上游 key").text_size(px(13.0)))
                        .child(w::footnote(move || mask_key(&s_key.gateway.get().upstream_key))),
                )
                .child(w::ghost_button("填入 key").on_press(move || {
                    let s2 = st.clone();
                    spawn(async move {
                        let r = nsh_base::alert_dialog()
                            .title("上游 key")
                            .description("OpenCode Go 订阅 key（oc_sk_...）")
                            .input(nsh_base::AlertDialogInput::new().placeholder("oc_sk_..."))
                            .action("ok", "保存")
                            .cancel("cancel", "取消")
                            .show()
                            .await;
                        if let Ok(r) = r
                            && r.action.as_deref() == Some("ok")
                            && let Some(v) = r.value
                        {
                            let key = v.trim().to_string();
                            if !key.is_empty() {
                                let mut cfg = s2.gateway.get();
                                cfg.upstream_key = key;
                                s2.save_gateway(cfg);
                            }
                        }
                    });
                })),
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
                        .child(text("启用网关").text_size(px(13.0)))
                        .child(w::footnote("本机 OpenAI 兼容入口")),
                )
                .child({
                    let on = {
                        let s2 = s_on.clone();
                        move || s2.gateway.get().enabled
                    };
                    w::switch_pill(on, animate, move || {
                        let mut cfg = s_on.gateway.get();
                        cfg.enabled = !cfg.enabled;
                        s_on.save_gateway(cfg);
                    })
                }),
        )
        .child(w::kv("监听地址", move || s.gateway.get().listen))
        .child(w::kv("接口地址", move || {
            format!("http://{}/v1", s_url.gateway.get().listen)
        }))
        .child(w::footnote(|| {
            format!("配置文件 {}", GatewayConfig::path().display())
        }))
        .child(w::footnote(
            "代理 proxy.url 仍在 gateway.json 里手填；网关已在运行时，改动需重启应用生效",
        ))
        .border_color(t.border)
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
