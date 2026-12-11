//! 模型选择器：从订阅目录（catalog.json）里选模型加进路由组。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::gateway::catalog::Catalog;

/// 选择器的目标：给路由组加成员，或启用直连模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerTarget {
    Group(String),
    DirectModel,
}

/// 打开选择器：从订阅目录缓存里取可选模型。
pub fn open_picker(st: &AppState, target: PickerTarget) {
    let models = Catalog::load_cached()
        .map(|c| c.models)
        .unwrap_or_default();
    st.picker_models.set(models);
    st.picker_target.set(Some(target));
}

/// 把模型加进当前选择器对应的组。
fn add_member_to(st: &AppState, member: &str) {
    let Some(PickerTarget::Group(group)) = st.picker_target.get() else {
        return;
    };
    let mut cfg = st.gateway.get();
    if let Some(g) = cfg.groups.iter_mut().find(|g| g.id == group) {
        if !g.add_member(member.to_string()) {
            return;
        }
    }
    st.save_gateway(cfg);
}

/// 弹出的模型选择器（`picker_target` 为 `Some` 时显示）。
pub fn model_picker(st: AppState) -> impl IntoElement {
    let s = st.clone();
    when(
        move || s.picker_target.get().is_some(),
        {
            let st = st.clone();
            move || {
                let t = theme();
                let direct = st.picker_target.get() == Some(PickerTarget::DirectModel);
                let s_list = st.clone();
                let s_close = st.clone();
                let s_cancel = st.clone();
                let s_manual = st.clone();
                view()
                    .absolute()
                    .inset_0()
                    .bg(AdaptiveColor::rgb(0x000000, 0x000000).opacity(0.4))
                    .child(
                        nsh_base::dialog()
                            .items_center()
                            .justify_center()
                            .child(
                        view()
                            .w(px(380.0))
                            .p(px(16.0))
                            .gap(px(10.0))
                            .bg(w::modal_bg())
                            .rounded(t.radius)
                            .border_1()
                            .border_color(t.border)
                            .shadow_xl()
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(text(
                                        if direct { "启用直连模型" } else { "选择模型" },
                                    ).text_size(px(14.0)))
                                    .child(
                                        w::ghost_button("✕")
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .on_press(move || s_close.picker_target.set(None)),
                                    ),
                            )
                            .child(w::footnote(if direct {
                                "点一下启用/停用；列表来自订阅目录（catalog.json）"
                            } else {
                                "来自订阅目录（catalog.json）；没有目录时先让网关跑一次"
                            }))
                            .child(
                                nsh_base::command()
                                    .items({
                                        let s = s_list.clone();
                                        move || {
                                            let direct = s.picker_target.get()
                                                == Some(PickerTarget::DirectModel);
                                            s.picker_models
                                                .get()
                                                .into_iter()
                                                .map(|m| {
                                                    let checked = direct
                                                        && s.gateway
                                                            .get()
                                                            .enabled_models
                                                            .iter()
                                                            .any(|x| x == &m.id);
                                                    nsh_base::CommandItem::new(
                                                        m.id.clone(),
                                                        m.id,
                                                    )
                                                    .keywords([m.name])
                                                    .checked(checked)
                                                })
                                                .collect::<Vec<_>>()
                                        }
                                    })
                                    .auto_focus(true)
                                    .placeholder("搜索模型…")
                                    .accessibility_label("模型")
                                    .list_style(|s| s.max_h(px(320.0)))
                                    .item_class("rounded px-2 py-1 hover:bg-muted focus:bg-muted")
                                    .render_item(|e: &nsh_base::CommandEntry| {
                                        view()
                                            .w_full()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                view()
                                                    .flex_1()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(w::mono(e.label.clone(), 12.0))
                                                    .child(w::footnote(
                                                        e.keywords
                                                            .first()
                                                            .cloned()
                                                            .unwrap_or_default(),
                                                    )),
                                            )
                                            .child(
                                                text(if e.checked { "✓" } else { "" })
                                                    .text_size(px(11.0))
                                                    .text_color(theme().primary),
                                            )
                                    })
                                    .empty(w::footnote(
                                        "目录为空：先填好上游 key 并让网关跑一次",
                                    ))
                                    .on_select({
                                        let s = st.clone();
                                        move |id: &SharedString| match s.picker_target.get() {
                                            Some(PickerTarget::Group(_)) => {
                                                add_member_to(&s, id.as_str());
                                                s.picker_target.set(None);
                                            }
                                            Some(PickerTarget::DirectModel) => {
                                                s.toggle_gateway_model(id.as_str());
                                            }
                                            None => {}
                                        }
                                    })
                                    .on_cancel({
                                        let s = st.clone();
                                        move || s.picker_target.set(None)
                                    }),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .justify_end()
                                    .gap(px(6.0))
                                    .child(w::ghost_button("取消").on_press(move || {
                                        s_cancel.picker_target.set(None);
                                    }))
                                    .child(w::ghost_button("手动输入…").on_press(move || {
                                        let target = s_manual.picker_target.get();
                                        s_manual.picker_target.set(None);
                                        let (title, desc, placeholder, action, group) = match target
                                        {
                                            Some(PickerTarget::Group(g)) => (
                                                "添加成员",
                                                "模型 id、free:* 或 *deepseek* 这样的模式",
                                                "free:*",
                                                super::prompt::PromptKind::AddMember,
                                                g,
                                            ),
                                            _ => (
                                                "启用模型",
                                                "上游模型 id（不在目录里也可以）",
                                                "gpt-6-luna",
                                                super::prompt::PromptKind::EnableModel,
                                                String::new(),
                                            ),
                                        };
                                        super::prompt::open(
                                            &s_manual,
                                            super::prompt::Prompt {
                                                title,
                                                desc,
                                                placeholder,
                                                initial: String::new(),
                                                secret: false,
                                                target: group,
                                                action,
                                            },
                                        );
                                    })),
                            ),
                    )
                    )
            }
        },
    )
}
