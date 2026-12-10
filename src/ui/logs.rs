//! 日志页：筛选 + 等宽输出 + 导出/清空。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::log::{Action, Level, LogLine};

pub fn page(st: AppState) -> View {
    let t = theme();
    view()
        .w_full()
        .flex_1()
        .gap(px(8.0))
        .child(toolbar(st.clone()))
        .child(
            w::panel()
                .flex_1()
                .child(
                    scroll().w_full().h_full().child(
                        view()
                            .w_full()
                            .p(px(10.0))
                            .gap(px(1.0))
                            .child(each(
                                {
                                    let s = st.clone();
                                    move || s.logs.get()
                                },
                                |l: &LogLine| format!("{}-{}", l.ts, l.text),
                                |item, _| line_view(item.get()),
                            ))
                            .child({
                                let s = st.clone();
                                w::footnote(move || {
                                    if s.logs.get().is_empty() {
                                        "暂无日志".to_string()
                                    } else {
                                        String::new()
                                    }
                                })
                            }),
                    ),
                )
                .border_color(t.border),
        )
}

fn line_view(l: LogLine) -> View {
    let color = match l.level {
        Level::Info => theme().foreground,
        Level::Skip => theme().muted_foreground,
        Level::Apply => w::success(),
        Level::Error => w::danger(),
    };
    view().w_full().child(
        text(l.format())
            .text_size(px(12.0))
            .text_color(color)
            .font_family(
                theme()
                    .font_mono
                    .clone()
                    .unwrap_or_else(|| SharedString::from("Consolas")),
            ),
    )
}

fn toolbar(st: AppState) -> View {
    let s_level = st.clone();
    let s_action = st.clone();
    let s_export = st.clone();
    let s_clear = st.clone();

    view()
        .w_full()
        .px(px(16.0))
        .pt(px(12.0))
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(w::footnote("级别"))
                .children(std::iter::once(("全部", None)).chain(
                    Level::ALL
                        .iter()
                        .map(|l| (l.label(), Some(*l))),
                ).map(|(label, lv)| {
                    let s = s_level.clone();
                    let active = {
                        let s2 = s_level.clone();
                        move || s2.log_level.get() == lv
                    };
                    filter_chip(label.to_string(), active, move || {
                        s.log_level.set(lv);
                        s.refresh_logs();
                    })
                })),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(w::footnote("动作"))
                .children(std::iter::once(("全部", None)).chain(
                    Action::ALL.iter().map(|a| (a.label(), Some(*a))),
                ).map(|(label, ac)| {
                    let s = s_action.clone();
                    let active = {
                        let s2 = s_action.clone();
                        move || s2.log_action.get() == ac
                    };
                    filter_chip(label.to_string(), active, move || {
                        s.log_action.set(ac);
                        s.refresh_logs();
                    })
                })),
        )
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(w::ghost_button("导出").on_press(move || {
                    match s_export.export_logs() {
                        Ok(p) => {
                            s_export.log(
                                Level::Info,
                                Action::System,
                                format!("已导出 {}", p.display()),
                            );
                            let _ = open_path(p);
                        }
                        Err(e) => s_export.log(Level::Error, Action::System, format!("导出失败: {e}")),
                    }
                }))
                .child(w::ghost_button("清空").on_press(move || {
                    s_clear.clear_logs();
                })),
        )
}

fn filter_chip(
    label: String,
    active: impl Fn() -> bool + Clone + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let t = theme();
    let (secondary, accent_bg, muted, border, fg) =
        (t.secondary, t.accent, t.muted, t.border, t.foreground);
    let a_bg = active.clone();
    let a_hover = active;
    nsh_base::button()
        .h(px(28.0))
        .px(px(8.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(w::control_radius())
        .border_1()
        .border_color(border)
        .bg(move || if a_bg() { accent_bg } else { secondary })
        .hover(move |s| s.bg(if a_hover() { accent_bg } else { muted }))
        .focus_visible(w::focus_visible_ring)
        .child(text(label).text_size(px(12.0)).text_color(fg))
        .on_press(move || on_press())
}
