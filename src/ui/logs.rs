//! 日志页：筛选 + 等宽输出 + 导出/清空。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::log::{Action, Level};

pub fn page(st: AppState) -> View {
    let t = theme();
    let s_hl = st.clone();
    provide_context(nsh_base::CodeHighlighter::new(
        move |_code: &nsh_base::text_view::CodeBlock| {
            let mut out = Vec::new();
            let mut at = 0usize;
            for line in s_hl.logs.get() {
                let text = line.format();
                let len = text.len();
                let color = match line.level {
                    Level::Info => theme().foreground,
                    Level::Skip => theme().muted_foreground,
                    Level::Apply => w::success(),
                    Level::Error => w::danger(),
                };
                let mut style = nsh_core::element::StyleRefinement::default();
                style = style.text_color(color);
                out.push((at..at + len, style));
                at += len + 1;
            }
            out
        },
    ));
    let s_doc = st.clone();
    let s_empty = st.clone();
    view()
        .w_full()
        .flex_1()
        .gap(px(8.0))
        .child(toolbar(st))
        .child(
            w::panel()
                .flex_1()
                .child(
                    scroll().w_full().h_full().child(
                        nsh_base::text_view()
                            .w_full()
                            .selectable(true)
                            .code_block_language_label(false)
                            .code_block_actions(Vec::new())
                            .document(move || {
                                let lines = s_doc.logs.get();
                                let code = lines
                                    .iter()
                                    .map(|l| l.format())
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                nsh_base::text_view::Document::new(vec![
                                    nsh_base::text_view::Block::CodeBlock(
                                        nsh_base::text_view::CodeBlock::new(None, code),
                                    ),
                                ])
                            }),
                    ),
                )
                .border_color(t.border),
        )
        .child(w::footnote(move || {
            if s_empty.logs.get().is_empty() {
                "暂无日志".to_string()
            } else {
                String::new()
            }
        }))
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
                .child(
                    nsh_base::toggle_group()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(4.0))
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
                ),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .child(w::footnote("动作"))
                .child(
                    nsh_base::toggle_group()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(4.0))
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
                ),
        )
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(w::ghost_button("导出").on_press(move || {
                    match s_export.export_logs() {
                        Ok(p) => {
                            let text = format!("已导出 {}", p.display());
                            s_export.log(Level::Info, Action::System, text.clone());
                            s_export.show_toast(text);
                            let _ = open_path(p);
                        }
                        Err(e) => {
                            let text = format!("导出失败: {e}");
                            s_export.log(Level::Error, Action::System, text.clone());
                            s_export.show_toast(text);
                        }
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
) -> nsh_base::ToggleElement {
    let t = theme();
    let (secondary, accent_bg, muted, border, fg) =
        (t.secondary, t.accent, t.muted, t.border, t.foreground);
    let a_hover = active.clone();
    nsh_base::toggle()
        .pressed(active)
        .on_change(move |next: &bool| {
            if *next {
                on_press();
            }
        })
        .h(px(28.0))
        .px(px(8.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(w::control_radius())
        .border_1()
        .border_color(border)
        .bg(secondary)
        .pressed_style(move |s| s.bg(accent_bg))
        .hover(move |s| s.bg(if a_hover() { accent_bg } else { muted }))
        .focus_visible(w::focus_visible_ring)
        .child(text(label).text_size(px(12.0)).text_color(fg))
}
