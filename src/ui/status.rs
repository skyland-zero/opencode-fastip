//! 优选页：动作、当前生效、候选表与优选器设置。

use nsh_base::{progress, theme};
use nsh_core::prelude::*;

use super::state::{fmt_mmss, AppState, Phase};
use super::widgets as w;
use crate::probe::Sample;

/// 候选表最多显示这么多行，其余折成一行提示。
const CANDIDATE_ROWS: usize = 12;

pub fn page(st: AppState) -> View {
    let s = st.clone();
    view().w_full().flex_1().child(
        scroll().w_full().h_full().child(
            view()
                .w_full()
                .p(px(16.0))
                .gap(px(12.0))
                .child(action_row(st.clone()))
                .child(progress_card(st.clone()))
                .child(current_card(st.clone()))
                .child(candidates_section(s.clone()))
                .child(api_section(st.clone()))
                .child(probe_section(st.clone()))
                .child(domains_section(st.clone()))
                .child(colos_section(st.clone()))
                .child(threshold_section(st)),
        ),
    )
}

/// 运行阶段对应的颜色（标题栏、页脚、状态点共用）。
pub fn phase_color(phase: &Phase) -> AdaptiveColor {
    match phase {
        Phase::Idle => w::success(),
        Phase::Probing | Phase::Applying => w::accent(),
        Phase::Paused => w::warning(),
        Phase::Error(_) => w::danger(),
    }
}

/// 检测进度：阶段、当前 IP、完成数、进度条。
fn progress_card(st: AppState) -> View {
    let cond = st.clone();
    view().w_full().child(when(
        move || cond.phase.get().is_busy() && cond.progress.get().is_some(),
        {
            let s_stage = st.clone();
            let s_count = st.clone();
            let s_bar = st.clone();
            let s_ip = st.clone();
            let s_detail = st.clone();
            move || {
                w::card()
                    .child(w::section("检测进度"))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(w::badge(
                                move || {
                                    s_stage
                                        .progress
                                        .get()
                                        .map(|p| p.stage.label().to_string())
                                        .unwrap_or_default()
                                },
                                w::accent(),
                            ))
                            .child(
                                text(move || match s_count.progress.get() {
                                    Some(p) if p.total > 0 => {
                                        format!("{}/{} · {}%", p.done, p.total, p.pct())
                                    }
                                    Some(_) => "准备中".to_string(),
                                    None => String::new(),
                                })
                                .text_size(px(13.0)),
                            ),
                    )
                    .child(
                        progress()
                            .value(move || {
                                s_bar
                                    .progress
                                    .get()
                                    .map(|p| p.pct() as f32)
                                    .unwrap_or(0.0)
                            })
                            .w_full()
                            .track_style(|s| s.h(px(8.0)).rounded_full().overflow_hidden())
                            .track_class("bg-border")
                            .indicator_style(|s| s.h_full().rounded_full())
                            .indicator_class("bg-primary"),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(w::mono(
                                move || {
                                    s_ip
                                        .progress
                                        .get()
                                        .map(|p| if p.ip.is_empty() { "—".to_string() } else { p.ip })
                                        .unwrap_or_default()
                                },
                                13.0,
                            ))
                            .child(w::muted(move || {
                                s_detail
                                    .progress
                                    .get()
                                    .map(|p| {
                                        if p.detail.is_empty() {
                                            format!("{}%", p.pct())
                                        } else {
                                            format!("{}% · {}", p.pct(), p.detail)
                                        }
                                    })
                                    .unwrap_or_default()
                            })),
                    )
            }
        },
    ))
}

/// 前 5 名的真实 API 延迟（`models` + 最终免费模型校验）。
fn api_section(st: AppState) -> View {
    let s = st.clone();
    view().w_full().child(when(
        move || !s.api_rows.get().is_empty(),
        {
            let s = st.clone();
            move || {
                let mut rows = Vec::new();
                for a in s.api_rows.get() {
                    let label = a.ip.clone();
                    let models = a
                        .models_ms
                        .map(|v| format!("{v} ms"))
                        .unwrap_or_else(|| "—".to_string());
                    let chat = a
                        .chat_ms
                        .map(|v| format!("{} · {} ms", a.chat_status.unwrap_or(0), v))
                        .unwrap_or_else(|| "—".to_string());
                    let note = if a.note.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", a.note)
                    };
                    rows.push(w::kv(
                        label,
                        format!("models {models} · chat {chat}{note}"),
                    ));
                }
                w::card()
                    .child(w::section("API 延迟（前 5 名）"))
                    .children(rows)
            }
        },
    ))
}

/// 主卡片：当前生效的 IP。
pub fn current_card(st: AppState) -> View {
    let t = theme();
    let mono_font = t
        .font_mono
        .clone()
        .unwrap_or_else(|| SharedString::from("Consolas"));
    let s = st.clone();
    let s2 = st.clone();
    let s3 = st.clone();

    w::card()
        .child(w::section("当前生效"))
        .child(
            view()
                .flex_row()
                .items_end()
                .justify_between()
                .w_full()
                .child(
                    text(move || {
                        s.current
                            .get()
                            .map(|c| c.ip)
                            .unwrap_or_else(|| "—".to_string())
                    })
                    .text_size(px(24.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_family(mono_font),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(when(
                            move || s2.current.get().and_then(|c| c.colo).is_some(),
                            {
                                let s4 = st.clone();
                                move || {
                                    w::badge(
                                        move || s4.current.get().map(|c| c.colo_label()).unwrap_or_default(),
                                        w::accent(),
                                    )
                                }
                            },
                        ))
                        .child(
                            text(move || {
                                s2.current
                                    .get()
                                    .map(|c| c.tls_label())
                                    .unwrap_or_else(|| "—".to_string())
                            })
                            .text_size(px(13.0))
                            .text_color(t.muted_foreground),
                        ),
                ),
        )
        .child(w::muted(move || s3.config.get().hosts_entries.join(" · ")))
        .child(w::footnote(move || {
            let n = s3.candidates.get().len();
            let proxy = s3.proxy.get();
            match proxy {
                Some(p) => format!("候选 {n} · 出口 {p} · 检测到代理"),
                None => format!("候选 {n}"),
            }
        }))
        .child(proxy_banner(st.clone()))
}

/// 代理警告条（只有检测到代理时才显示）。
fn proxy_banner(st: AppState) -> impl IntoElement {
    let t = theme();
    let (muted, fg) = (t.muted, t.foreground);
    let s = st.clone();
    view().w_full().child(when(
        move || s.proxy.get().is_some(),
        {
            let s = st.clone();
            move || {
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .bg(muted)
                    .border_1()
                    .border_color(w::warning())
                    .child(
                        text(move || {
                            format!(
                                "⚠ 检测到代理/VPN（出口 {}），hosts 优选基本无效",
                                s.proxy.get().unwrap_or_default()
                            )
                        })
                        .text_size(px(12.0))
                        .text_color(fg),
                    )
            }
        },
    ))
}

/// 三个动作按钮。
fn action_row(st: AppState) -> View {
    view()
        .w_full()
        .flex_row()
        .gap(px(8.0))
        .child({
            let s = st.clone();
            w::primary_button(move || {
                if s.phase.get() == Phase::Probing {
                    "检测中…".to_string()
                } else {
                    "立即检测".to_string()
                }
            })
            .flex_1()
            .disabled({
                let s = st.clone();
                move || s.phase.get().is_busy()
            })
            .on_press({
                let s = st.clone();
                move || s.probe_now(true)
            })
        })
        .child({
            let s = st.clone();
            w::ghost_button("立即应用")
                .flex_1()
                .disabled({
                    let s = st.clone();
                    move || s.phase.get().is_busy()
                })
                .on_press(move || s.apply_best_now())
        })
        .child({
            let s = st.clone();
            w::ghost_button(move || {
                if s.phase.get() == Phase::Paused {
                    "恢复".to_string()
                } else {
                    "暂停".to_string()
                }
            })
            .flex_1()
            .on_press(move || {
                if s.phase.get() == Phase::Paused {
                    s.resume();
                } else {
                    s.set_pause(super::state::pause_one_hour(crate::log::now_ms()));
                }
            })
        })
}

/// 候选表（内部滚动）。
fn candidates_section(st: AppState) -> View {
    let t = theme();
    let s = st.clone();
    let s2 = st.clone();
    let s3 = st.clone();

    view()
        .w_full()
        .gap(px(6.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(w::section(move || format!("候选 ({})", s.candidates.get().len())))
                .child(w::footnote(
                    "按综合分升序（网络30% · API30% · 模型40%）",
                )),
        )
        .child(
            w::panel()
                .h(px(190.0))
                .child(
                    scroll().w_full().h_full().child(
                        view()
                            .w_full()
                            .p(px(8.0))
                            .gap(px(2.0))
                            .child(header_row())
                            .child(each(
                                move || {
                                    let mut v = s2.candidates.get();
                                    v.truncate(CANDIDATE_ROWS);
                                    v
                                },
                                |x: &Sample| x.ip.clone(),
                                {
                                    let s4 = s3.clone();
                                    move |item, _i| {
                                        let cur = {
                                            let s5 = s4.clone();
                                            move || s5.current.get().map(|c| c.ip)
                                        };
                                        row(item.get(), cur())
                                    }
                                },
                            ))
                            .child(w::footnote(move || {
                                let total = s3.candidates.get().len();
                                if total > CANDIDATE_ROWS {
                                    format!("还有 {} 个未显示", total - CANDIDATE_ROWS)
                                } else {
                                    String::new()
                                }
                            })),
                    ),
                )
                .border_color(t.border),
        )
}

fn header_row() -> View {
    let t = theme();
    let cell = |label: &'static str, width: f32, align_right: bool| {
        let mut v = view().w(px(width)).child(
            text(label)
                .text_size(px(11.0))
                .text_color(t.muted_foreground),
        );
        if align_right {
            v = v.items_end();
        }
        v
    };
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .pb(px(4.0))
        .child(cell("", 16.0, false))
        .child(view().flex_1().child(
            text("IP").text_size(px(11.0)).text_color(t.muted_foreground),
        ))
        .child(cell("机房", 44.0, false))
        .child(cell("TCP", 44.0, true))
        .child(cell("综合", 44.0, true))
        .child(cell("", 40.0, false))
}

fn row(sample: Sample, current_ip: Option<String>) -> View {
    let t = theme();
    let is_current = current_ip.as_deref() == Some(sample.ip.as_str());
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .py(px(6.0))
        .px(px(4.0))
        .rounded(w::control_radius())
        .when(is_current, |v| v.bg(t.muted))
        .child(view().w(px(16.0)).child(w::dot(
            if is_current { w::success() } else { t.border },
            is_current,
        )))
        .child(view().flex_1().child(w::mono(sample.ip.clone(), 12.0)))
        .child(view().w(px(44.0)).child(w::badge(sample.colo.clone(), w::accent())))
        .child(
            view().w(px(44.0)).items_end().child(
                text(format!("{}", sample.tcp_ms))
                    .text_size(px(12.0))
                    .text_color(t.muted_foreground),
            ),
        )
        .child(view().w(px(44.0)).items_end().child(
            text(format!("{}", sample.rank_ms()))
                .text_size(px(12.0))
                .text_color(if is_current {
                    w::success()
                } else {
                    t.foreground
                }),
        ))
        .child(
            view().w(px(40.0)).child(w::footnote(if is_current {
                "生效"
            } else {
                ""
            })),
        )
}

/// 检测与守护策略。
fn probe_section(st: AppState) -> View {
    let s = st.clone();
    let s2 = st.clone();
    w::group(
        "检测",
        vec![
            w::row("检测周期", "自动检测并应用的间隔", {
                let s3 = s2.clone();
                view()
                    .flex_row()
                    .gap(px(6.0))
                    .children([10u32, 30, 60].map(|m| {
                        let s4 = s3.clone();
                        let active = {
                            let s5 = s3.clone();
                            move || s5.config.get().interval_minutes == m
                        };
                        interval_button(m, active, move || {
                            let mut cfg = s4.config.get();
                            cfg.interval_minutes = m;
                            s4.save_config(cfg);
                        })
                    }))
            }),
            w::row("守护模式", "自动应用最优结果", {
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
            w::row("手动应用前确认", "自动定时路径不弹确认", {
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
        ],
    )
}

fn interval_button(
    minutes: u32,
    active: impl Fn() -> bool + Clone + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let t = theme();
    let (primary, secondary, accent_bg, primary_fg, fg, border) = (
        t.primary,
        t.secondary,
        t.accent,
        t.primary_foreground,
        t.foreground,
        t.border,
    );
    let a_bg = active.clone();
    let a_fg = active.clone();
    let a_hover = active.clone();
    nsh_base::button()
        .h(px(32.0))
        .px(px(10.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(w::control_radius())
        .border_1()
        .border_color(border)
        .bg(move || if a_bg() { primary } else { secondary })
        .hover(move |s| {
            if a_hover() {
                s.bg(primary.map(|c| c.darken(0.08)))
            } else {
                s.bg(accent_bg)
            }
        })
        .focus_visible(w::focus_visible_ring)
        .child(
            text(format!("{minutes} 分"))
                .text_size(px(12.0))
                .text_color(move || if a_fg() { primary_fg } else { fg }),
        )
        .on_press(move || on_press())
}

// ------------------------------------------------------------ 域名

fn domains_section(st: AppState) -> View {
    let border = theme().border;
    let s = st.clone();
    let s_add = st.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(w::section("目标域名"))
        .child(
            w::panel()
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
                                .px(px(14.0))
                                .border_b_1()
                                .border_color(border)
                                .child(w::row_short(
                                    name.clone(),
                                    w::ghost_button("✕")
                                        .on_press(move || {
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
                                ))
                        }
                    },
                ))
                .child(view().w_full().px(px(14.0)).py(px(8.0)).child(
                    w::ghost_button("＋ 添加域名").on_press(move || {
                        super::prompt::open(
                            &s_add,
                            super::prompt::Prompt {
                                title: "添加域名",
                                desc: "只写域名，例如 api2.opencode.ai",
                                placeholder: "域名",
                                initial: String::new(),
                                secret: false,
                                target: String::new(),
                                action: super::prompt::PromptKind::AddDomain,
                            },
                        );
                    }),
                )),
        )
        .child(w::footnote("改这里等于改 hosts 里写哪些域名"))
}

// ------------------------------------------------------------ 机房

fn colos_section(st: AppState) -> View {
    let border = theme().border;
    let s = st.clone();
    let s_hist = st.clone();
    let s_add = st.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(w::section("机房优选（优先级从上到下）"))
        .child(
            w::panel()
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
                                .px(px(14.0))
                                .border_b_1()
                                .border_color(border)
                                .child(w::row(
                                    format!("{}. {}", pos + 1, name),
                                    colo_status(&s_hist2, &name),
                                    view()
                                        .flex_row()
                                        .gap(px(4.0))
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
                                        ),
                                ))
                        }
                    },
                ))
                .child(view().w_full().px(px(14.0)).py(px(8.0)).child(
                    w::ghost_button("＋ 添加机房").on_press(move || {
                        super::prompt::open(
                            &s_add,
                            super::prompt::Prompt {
                                title: "添加机房",
                                desc: "三字母机房码，例如 KIX / BKK / SYD",
                                placeholder: "SIN",
                                initial: String::new(),
                                secret: false,
                                target: String::new(),
                                action: super::prompt::PromptKind::AddColo,
                            },
                        );
                    }),
                )),
        )
        .child(w::footnote(
            "本轮没有任何节点落地的机房会标 ⚠（不是你写错了，是这条线路到不了）",
        ))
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
    let s1 = st.clone();
    let s2 = st.clone();
    let s3 = st.clone();
    let s4 = st.clone();
    w::group(
        "切换阈值",
        vec![
            w::value_row("明显更优才切换", move || {
                format!("{:.0}%", s1.config.get().switch_ratio * 100.0)
            }),
            w::value_row("至少快", move || {
                format!("{} ms", s2.config.get().switch_min_ms)
            }),
            w::value_row("最短切换间隔", move || {
                format!("{} 分钟", s3.config.get().min_switch_interval_minutes)
            }),
            w::value_row("劣化判定", move || {
                format!(
                    "> {} ms 连续 {} 次",
                    s4.config.get().degrade_ms,
                    s4.config.get().consecutive_bad
                )
            }),
        ],
    )
}

/// 页脚状态栏：运行阶段与倒计时 + 提权状态 + 版本（所有页面共用）。
pub fn footer(st: AppState) -> View {
    let t = theme();
    let muted = t.muted_foreground;
    let s = st.clone();
    let s2 = st.clone();
    let breath = st.breath;
    view()
        .w_full()
        .px(px(16.0))
        .py(px(6.0))
        .flex_row()
        .items_center()
        .justify_between()
        .border_t_1()
        .border_color(t.border)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded_full()
                        .bind_opacity(&breath)
                        .bg(move || phase_color(&s.phase.get())),
                )
                .child(
                    text(move || {
                        let phase = s.phase.get();
                        let left = s.countdown.get();
                        match phase {
                            Phase::Paused => format!("已暂停 · 剩余 {}", fmt_mmss(left)),
                            Phase::Probing | Phase::Applying => "进行中…".to_string(),
                            _ => format!("下次检测 {}", fmt_mmss(left)),
                        }
                    })
                    .text_size(px(12.0))
                    .text_color(muted),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(move || {
                        if s2.task_ready.get() {
                            "提权 ✓".to_string()
                        } else {
                            "提权 ⚠".to_string()
                        }
                    })
                    .text_size(px(12.0))
                    .text_color(move || {
                        if s2.task_ready.get() {
                            muted
                        } else {
                            w::warning()
                        }
                    }),
                )
                .child(
                    text(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .text_size(px(12.0))
                        .text_color(muted),
                ),
        )
}
