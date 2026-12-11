//! 接入页：把本地网关写进 pi / opencode，一键应用、一键撤销。

use std::path::PathBuf;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::providers::{Target, models::ModelOption};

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
                    .child(target_group(st.clone()))
                    .child(models_group(st.clone()))
                    .child(options_group(st.clone()))
                    .child(actions_group(st.clone()))
                    .child(backup_group(st)),
            ),
        )
        .border_color(theme().border)
}

// ------------------------------------------------------------ 接入对象

fn target_group(st: AppState) -> View {
    let s_provider = st.clone();
    let s_gateway = st.clone();
    let s_url = st.clone();
    let s_status = st.clone();
    w::group(
        "接入对象",
        vec![
            w::row(
                "客户端",
                "一次写一个；两个都要就各点一次",
                target_switch(st.clone()),
            ),
            w::row(
                "供应商",
                "网关配置里的 provider id",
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
            ),
            w::row(
                "网关",
                "接入只是写客户端配置，网关本身要能起",
                w::badge(
                    move || {
                        if s_gateway.gateway.get().enabled {
                            "已启用".to_string()
                        } else {
                            "未启用".to_string()
                        }
                    },
                    w::accent(),
                ),
            ),
            w::row("配置文件", "接入前先备份", path_list(st)),
            w::row("当前状态", "", status_line(s_status)),
        ],
    )
}

fn target_switch(st: AppState) -> View {
    let t = theme();
    let (primary, secondary, accent_bg, primary_fg, fg, border) = (
        t.primary,
        t.secondary,
        t.accent,
        t.primary_foreground,
        t.foreground,
        t.border,
    );
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .children(Target::ALL.map(|target| {
            let s = st.clone();
            let active = {
                let s2 = st.clone();
                move || s2.provider_target.get() == target
            };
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
                    text(target.label())
                        .text_size(px(12.0))
                        .text_color(move || if a_fg() { primary_fg } else { fg }),
                )
                .on_press(move || s.provider_target.set(target))
        }))
}

fn path_list(st: AppState) -> View {
    let s = st.clone();
    view().flex_col().items_end().gap(px(2.0)).child(each(
        move || s.provider_status_of(s.provider_target.get()).paths,
        |p: &PathBuf| p.display().to_string(),
        |item, _| w::mono(item.get().display().to_string(), 10.0),
    ))
}

fn status_line(st: AppState) -> View {
    let s_badge = st.clone();
    let s_note = st;
    view()
        .flex_col()
        .items_end()
        .gap(px(2.0))
        .child(w::badge(
            move || {
                let s = s_badge.provider_status_of(s_badge.provider_target.get());
                if s.applied.is_some() {
                    "已接入".to_string()
                } else if s.provider_present {
                    "配置里有，无撤销记录".to_string()
                } else {
                    "未接入".to_string()
                }
            },
            w::accent(),
        ))
        .child(w::footnote(move || {
            let s = s_note.provider_status_of(s_note.provider_target.get());
            match s.applied {
                Some(a) => format!(
                    "{} 个模型 · 更新于 {}",
                    a.models,
                    crate::log::clock_hms(a.updated_ms)
                ),
                None => {
                    if s.provider_present {
                        format!("{} 个模型", s.model_count)
                    } else {
                        String::new()
                    }
                }
            }
        }))
}

// ------------------------------------------------------------ 模型

fn models_group(st: AppState) -> View {
    let s_list = st.clone();
    let s_count = st.clone();
    let s_refresh = st.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(w::section("模型（路由组 + 目录）"))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(w::footnote(move || {
                            let options = s_count.provider_options.get();
                            let enabled = options.iter().filter(|o| o.enabled).count();
                            format!("{} 个可选 · {} 个已启用", options.len(), enabled)
                        }))
                        .child(w::ghost_button("刷新").px(px(8.0)).py(px(2.0)).on_press(
                            move || {
                                s_refresh.refresh_provider_models();
                                s_refresh.refresh_provider_status();
                            },
                        )),
                ),
        )
        .child(
            w::panel()
                .child(
                    scroll().w_full().max_h(px(300.0)).child(view().w_full().child(each(
                        move || s_list.provider_options.get(),
                        |o: &ModelOption| o.model.id.clone(),
                        move |item, _| model_row(st.clone(), item),
                    ))),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(14.0))
                        .py(px(8.0))
                        .child(w::footnote(
                            "勾选即启用：组会开启，单模型会加入网关白名单；取消勾选只从当前客户端移除。目录为空时先让网关跑一次。",
                        )),
                ),
        )
}

fn model_row(st: AppState, item: ReadSignal<ModelOption>) -> View {
    let border = theme().border;
    let s_check = st.clone();
    let s_press = st;
    let m = item.get().model;
    let id = m.id.clone();
    let tag = if m.is_group() { "组" } else { "模型" };
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(border)
        .child(
            w::ghost_button(move || {
                let option = item.get();
                if option.enabled
                    && s_check
                        .integration
                        .get()
                        .get(s_check.provider_target.get())
                        .is_checked(&option.model)
                {
                    "☑"
                } else {
                    "☐"
                }
            })
            .px(px(6.0))
            .py(px(0.0))
            .on_press(move || s_press.toggle_provider_option(&id)),
        )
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

fn options_group(st: AppState) -> View {
    let s_default = st.clone();
    let s_cycle = st.clone();
    let s_scoped = st.clone();
    let s_toggle = st.clone();
    w::group(
        "接入选项",
        vec![
            w::row(
                "默认模型",
                "接入后客户端启动时用它",
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(w::mono(move || s_default.provider_default(), 11.0))
                    .child(
                        w::ghost_button("切换")
                            .px(px(8.0))
                            .py(px(2.0))
                            .on_press(move || s_cycle.cycle_provider_default()),
                    ),
            ),
            w::row(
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

// ------------------------------------------------------------ 操作

fn actions_group(st: AppState) -> View {
    let s_apply = st.clone();
    let s_notice = st.clone();
    let s_undo = st;
    w::group(
        "操作",
        vec![
            w::row(
                "一键应用",
                "pi 里打开 /model 重载；opencode 重启后生效",
                w::primary_button("应用").on_press(move || s_apply.apply_provider()),
            ),
            w::row(
                "一键撤销",
                "只撤自己写的字段；冲突时可跳过或整份恢复",
                w::ghost_button("撤销").on_press(move || s_undo.undo_provider()),
            ),
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(move || match s_notice.provider_notice.get() {
                        Some(n) => n.text,
                        None => "点「应用」后，结果会显示在这里".to_string(),
                    })
                    .text_size(px(12.0))
                    .text_color({
                        let s = s_notice.clone();
                        move || match s.provider_notice.get() {
                            Some(n) if !n.ok => w::warning(),
                            _ => theme().muted_foreground,
                        }
                    }),
                ),
        ],
    )
}

// ------------------------------------------------------------ 备份

fn backup_group(st: AppState) -> View {
    let s_entry = st;
    w::group(
        "备份",
        vec![
            w::row(
                "当前接入记录",
                "重复应用不新建记录，撤销仍回到第一次接入前",
                w::mono(
                    move || match s_entry.provider_status_of(s_entry.provider_target.get()).applied {
                        Some(a) => format!(
                            "{} 起 · 更新 {}",
                            crate::log::clock_hms(a.at_ms),
                            crate::log::clock_hms(a.updated_ms)
                        ),
                        None => "无".to_string(),
                    },
                    10.0,
                ),
            ),
            w::row_short(
                "备份目录",
                w::ghost_button("打开").on_press(move || {
                    let _ = open_path(
                        crate::config::Config::data_dir().join("provider-backups"),
                    );
                }),
            ),
        ],
    )
}
