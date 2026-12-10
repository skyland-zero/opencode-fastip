//! 状态页：当前生效 + 三个动作 + 候选表 + 最近切换。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::{fmt_mmss, AppState, Phase, Tab};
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
                .child(current_card(st.clone()))
                .child(candidates_section(s.clone()))
                .child(recent_section(s)),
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

/// 主卡片：当前生效的 IP。
fn current_card(st: AppState) -> View {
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
                .child(w::footnote("按 TLS 升序")),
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
        .child(cell("TLS", 44.0, true))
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
        .py(px(5.0))
        .px(px(4.0))
        .rounded(px(6.0))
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
            text(format!("{}", sample.tls_ms))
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

/// 最近切换（占位：M5 接历史存储）。
fn recent_section(st: AppState) -> View {
    let s = st.clone();
    view()
        .w_full()
        .gap(px(6.0))
        .child(w::section("最近切换"))
        .child(
            w::panel().p(px(10.0)).child(w::footnote(move || {
                let summary = s.summary.get();
                match summary {
                    Some(x) => format!(
                        "{} · 粗筛 {}ms / 精测 {:.1}s",
                        x.one_line(),
                        x.coarse_ms,
                        x.fine_ms as f64 / 1000.0
                    ),
                    None => "还没有检测记录".to_string(),
                }
            })),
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

/// 让 `Tab` 在状态页被引用（避免 unused 警告）。
pub const _TAB_HINT: Tab = Tab::Status;
