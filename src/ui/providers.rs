//! 接入页：把本地网关写进 pi / opencode，一键应用、一键撤销。

use std::path::PathBuf;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::providers::{Target, models::ModelOption};

const ICON_LINK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7.5.5l2-2a5 5 0 0 0-7-7l-1.2 1.2"/><path d="M14 11a5 5 0 0 0-7.5-.5l-2 2a5 5 0 0 0 7 7l1.2-1.2"/></svg>"##;
const ICON_FILE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2.5H6a2 2 0 0 0-2 2v15a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8.5z"/><path d="M14 2.5v6h6M8 13h8M8 17h6"/></svg>"##;
const ICON_LAYERS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m12 2.5 9 5-9 5-9-5z"/><path d="m3 12 9 5 9-5M3 16.5l9 5 9-5"/></svg>"##;
const ICON_STAR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3 6.4 20.2l1.1-6.2L3 9.6l6.2-.9z"/></svg>"##;
const ICON_SCOPE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5h18l-7 8v6l-4 2v-8z"/></svg>"##;
const ICON_PLAY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="m10 8 6 4-6 4z"/></svg>"##;
const ICON_ARCHIVE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7.5h16V21H4zM2.5 3.5h19v4h-19zM9 12h6"/></svg>"##;

pub fn page(st: AppState) -> View {
    view()
        .w_full()
        .flex_1()
        .child(
            scroll().w_full().h_full().child(
                view()
                    .w_full()
                    .p(px(16.0))
                    .gap(px(16.0))
                    .child(connect_section(st.clone()))
                    .child(options_section(st.clone()))
                    .child(apply_section(st)),
            ),
        )
        .border_color(theme().border)
}

// ------------------------------------------------------------ 接入对象

fn connect_section(st: AppState) -> View {
    w::setting_group(
        "接入",
        vec![target_card(st.clone()), files_card(st.clone()), models_card(st)],
    )
}

/// 一个功能一张卡：客户端选择、供应商、网关状态和当前接入状态都在这一张。
fn target_card(st: AppState) -> View {
    let s_state = st.clone();
    let s_tone = st.clone();
    let s_provider = st.clone();
    let s_url = st.clone();
    let s_note = st.clone();
    w::feature_card(
        ICON_LINK,
        "接入对象",
        "一次写一个客户端；两个都要就各点一次",
        move || {
            let s = s_state.provider_status_of(s_state.provider_target.get());
            if s.applied.is_some() {
                "已接入".to_string()
            } else if s.provider_present {
                "配置里有，无撤销记录".to_string()
            } else {
                "未接入".to_string()
            }
        },
        move || {
            let s = s_tone.provider_status_of(s_tone.provider_target.get());
            if s.applied.is_some() {
                w::success()
            } else if s.provider_present {
                w::warning()
            } else {
                theme().muted_foreground
            }
        },
        view()
            .flex_col()
            .gap(px(2.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(w::badge(
                        move || s_provider.gateway.get().provider.clone(),
                        w::accent(),
                    ))
                    .child(w::mono(
                        move || crate::providers::client_base_url(&s_url.gateway.get()),
                        11.0,
                    )),
            )
            .child(w::footnote(move || {
                let gateway = if s_note.gateway_running.get() {
                    "网关已启动"
                } else {
                    "网关未启动"
                };
                let status = s_note.provider_status_of(s_note.provider_target.get());
                match status.applied {
                    Some(a) => format!(
                        "{gateway} · {} 个模型 · 更新于 {}",
                        a.models,
                        crate::log::clock_hms(a.updated_ms)
                    ),
                    None if status.provider_present => {
                        format!("{gateway} · {} 个模型", status.model_count)
                    }
                    None => format!("{gateway} · 还没有接入"),
                }
            })),
        target_switch(st),
    )
}

fn files_card(st: AppState) -> View {
    w::setting_card(
        ICON_FILE,
        "配置文件",
        "接入前会先备份；改动只写这些路径",
        path_list(st),
    )
}

fn target_switch(st: AppState) -> impl IntoElement {
    let t = theme();
    let (primary, secondary, accent_bg, primary_fg, fg, border) = (
        t.primary,
        t.secondary,
        t.accent,
        t.primary_foreground,
        t.foreground,
        t.border,
    );
    nsh_base::toggle_group()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .children(Target::ALL.map(|target| {
            let s = st.clone();
            let active = {
                let s2 = st.clone();
                move || s2.provider_target.get() == target
            };
            let a_fg = active.clone();
            let a_hover = active.clone();
            nsh_base::toggle()
                .pressed(active)
                .on_change(move |next: &bool| {
                    if *next {
                        s.provider_target.set(target);
                    }
                })
                .h(px(32.0))
                .px(px(10.0))
                .flex_row()
                .items_center()
                .justify_center()
                .rounded(w::control_radius())
                .border_1()
                .border_color(border)
                .bg(secondary)
                .pressed_style(move |s| s.bg(primary))
                .hover(move |s| {
                    if a_hover() {
                        s.bg(primary.map(|c| c.darken(0.08)))
                    } else {
                        s.bg(accent_bg)
                    }
                })
                .focus_visible(w::focus_visible_ring)
                .child(
                    text(target.label())
                        .text_size(px(12.0))
                        .text_color(move || if a_fg() { primary_fg } else { fg }),
                )
        }))
}

fn path_list(st: AppState) -> View {
    let s = st.clone();
    view().flex_col().items_end().gap(px(2.0)).child(each(
        move || s.provider_status_of(s.provider_target.get()).paths,
        |p: &PathBuf| p.display().to_string(),
        |item, _| {
            let path = item.get().display().to_string();
            w::mono(path.clone(), 10.0).tooltip(text(path))
        },
    ))
}

// ------------------------------------------------------------ 模型

fn models_card(st: AppState) -> View {
    let s_list = st.clone();
    let s_count = st.clone();
    let s_refresh = st.clone();
    w::setting_with_body(
        ICON_LAYERS,
        "模型（路由组 + 目录）",
        "勾选即启用：组会开启，单模型会加入网关白名单；取消勾选只从当前客户端移除",
        view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(w::footnote(move || {
                let options = s_count.provider_options.get();
                let enabled = options.iter().filter(|o| o.enabled).count();
                format!("{} 个可选 · {} 个已启用", options.len(), enabled)
            }))
            .child(
                w::ghost_button("刷新")
                    .px(px(8.0))
                    .py(px(2.0))
                    .on_press(move || {
                        s_refresh.refresh_provider_models();
                        s_refresh.refresh_provider_status();
                    }),
            ),
        view()
            .w_full()
            .flex_col()
            .child(
                scroll().w_full().max_h(px(300.0)).child(
                    view().w_full().child(each(
                        move || s_list.provider_options.get(),
                        |o: &ModelOption| o.model.id.clone(),
                        move |item, _| model_row(st.clone(), item),
                    )),
                ),
            )
            .child(
                view()
                    .w_full()
                    .py(px(8.0))
                    .child(w::footnote("目录为空时先让网关跑一次。")),
            ),
    )
}

fn model_row(st: AppState, item: ReadSignal<ModelOption>) -> impl IntoElement {
    let border = theme().border;
    let m = item.get().model;
    let id = m.id.clone();
    let tag = if m.is_group() { "组" } else { "模型" };
    let checked = {
        let s = st.clone();
        let item = item.clone();
        move || {
            let option = item.get();
            option.enabled
                && s.integration
                    .get()
                    .get(s.provider_target.get())
                    .is_checked(&option.model)
        }
    };
    let toggle = {
        let s = st.clone();
        let id = id.clone();
        move || s.toggle_provider_option(&id)
    };
    w::check_box(checked, toggle)
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(border)
        .child(w::badge(tag, w::accent()))
        .child(
            view()
                .flex_1()
                .gap(px(1.0))
                .child(w::mono(m.id.clone(), 11.0))
                .child(w::footnote(m.name.clone())),
        )
        .child(w::footnote(move || {
            let option = item.get();
            let s = option.model.summary();
            if option.enabled {
                s
            } else if s.is_empty() {
                "未启用".to_string()
            } else {
                format!("未启用 · {s}")
            }
        }))
}

// ------------------------------------------------------------ 选项

fn options_section(st: AppState) -> View {
    let s_default = st.clone();
    let s_trigger_text = st.clone();
    let s_trigger_color = st.clone();
    let s_scoped = st.clone();
    let s_toggle = st.clone();
    w::setting_group(
        "接入选项",
        vec![
            w::setting_card(
                ICON_STAR,
                "默认模型",
                "接入后客户端启动时用它",
                nsh_base::select()
                    .items({
                        let s = s_default.clone();
                        move || {
                            s.provider_options
                                .get()
                                .into_iter()
                                .filter(|o| o.enabled)
                                .map(|o| {
                                    nsh_base::SelectItem::new(
                                        o.id().to_string(),
                                        o.id().to_string(),
                                    )
                                })
                                .collect::<Vec<_>>()
                        }
                    })
                    .value({
                        let s = s_default.clone();
                        move || {
                            let value = s.provider_default();
                            if value.is_empty() {
                                nsh_base::SelectValue::Controlled(None)
                            } else {
                                nsh_base::SelectValue::Controlled(Some(value.into()))
                            }
                        }
                    })
                    .placeholder("未选择")
                    .trigger(
                        view()
                            .flex_1()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(move || {
                                    let value = s_trigger_text.provider_default();
                                    if value.is_empty() {
                                        "未选择".to_string()
                                    } else {
                                        value
                                    }
                                })
                                .flex_1()
                                .text_size(px(13.0))
                                .text_color(move || {
                                    if s_trigger_color.provider_default().is_empty() {
                                        theme().muted_foreground
                                    } else {
                                        theme().foreground
                                    }
                                })
                                .truncate(),
                            )
                            .child(
                                text("›")
                                    .text_size(px(15.0))
                                    .text_color(theme().muted_foreground),
                            ),
                    )
                    .accessibility_label("默认模型")
                    .w(px(200.0))
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(w::control_radius())
                    .bg(theme().secondary)
                    .border_1()
                    .border_color(theme().border)
                    .text_color(theme().foreground)
                    .on_change({
                        let s = s_default.clone();
                        move |value: &Option<SharedString>| {
                            if let Some(value) = value {
                                s.set_provider_default(value.to_string());
                            }
                        }
                    }),
            ),
            w::setting_card(
                ICON_SCOPE,
                "pi 的 scoped models",
                "开启时把 enabledModels 全部替换为网关勾选的路由组与模型；关闭则保持原样",
                w::switch_pill(
                    move || {
                        s_scoped.provider_target.get() == Target::Pi
                            && s_scoped.integration.get().pi.scoped_models
                    },
                    st.animates(),
                    move || {
                        let on = s_toggle.integration.get().pi.scoped_models;
                        s_toggle.set_provider_scoped(!on);
                    },
                ),
            ),
        ],
    )
}

// ------------------------------------------------------------ 应用与备份

fn apply_section(st: AppState) -> View {
    w::setting_group(
        "应用与备份",
        vec![actions_card(st.clone()), backup_card(st)],
    )
}

/// 应用与撤销是一个功能：状态、结果和两个操作都在同一张卡里。
fn actions_card(st: AppState) -> View {
    let s_state = st.clone();
    let s_tone = st.clone();
    let s_apply = st.clone();
    let s_undo = st.clone();
    let s_notice_text = st.clone();
    let s_notice_tone = st.clone();
    w::feature_card(
        ICON_PLAY,
        "应用与撤销",
        "只写自己管理的字段；冲突时可跳过或整份恢复",
        move || {
            let s = s_state.provider_status_of(s_state.provider_target.get());
            if s.applied.is_some() {
                "已接入".to_string()
            } else if s.provider_present {
                "有配置".to_string()
            } else {
                "未接入".to_string()
            }
        },
        move || {
            let s = s_tone.provider_status_of(s_tone.provider_target.get());
            if s.applied.is_some() {
                w::success()
            } else if s.provider_present {
                w::warning()
            } else {
                theme().muted_foreground
            }
        },
        text(move || match s_notice_text.provider_notice.get() {
            Some(n) => n.text,
            None => "点「应用」后，结果会显示在这里".to_string(),
        })
        .text_size(px(12.0))
        .text_color(move || match s_notice_tone.provider_notice.get() {
            Some(n) if !n.ok => w::warning(),
            _ => theme().muted_foreground,
        }),
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(w::primary_button("应用").on_press(move || s_apply.apply_provider()))
            .child(w::ghost_button("撤销").on_press(move || s_undo.undo_provider())),
    )
}

/// 备份是一张功能卡：有没有记录、最近一次是什么时候、备份目录在哪。
fn backup_card(st: AppState) -> View {
    let s_state = st.clone();
    let s_tone = st.clone();
    let s_entry = st;
    w::feature_card(
        ICON_ARCHIVE,
        "备份",
        "重复应用不新建记录，撤销仍回到第一次接入前",
        move || {
            if s_state
                .provider_status_of(s_state.provider_target.get())
                .applied
                .is_some()
            {
                "有记录".to_string()
            } else {
                "无记录".to_string()
            }
        },
        move || {
            if s_tone
                .provider_status_of(s_tone.provider_target.get())
                .applied
                .is_some()
            {
                w::success()
            } else {
                theme().muted_foreground
            }
        },
        w::mono(
            move || match s_entry.provider_status_of(s_entry.provider_target.get()).applied {
                Some(a) => format!(
                    "{} 起 · 更新 {}",
                    crate::log::clock_hms(a.at_ms),
                    crate::log::clock_hms(a.updated_ms)
                ),
                None => "还没有接入记录".to_string(),
            },
            11.0,
        ),
        w::ghost_button("打开目录").on_press(move || {
            let _ = open_path(crate::config::Config::data_dir().join("provider-backups"));
        }),
    )
}
