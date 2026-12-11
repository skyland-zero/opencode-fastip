//! 应用内文本输入弹窗。
//!
//! Windows（以及 Linux/终端）的系统 alert 没有文本输入框，所以 key、域名、
//! 组 id 这些需要输入的地方都走这个自绘弹窗。

use nsh_base::theme;
use nsh_core::element::input;
use nsh_core::prelude::*;

use super::gateway::add_member;
use super::state::AppState;
use super::widgets as w;
use crate::gateway::config::{GatewayConfig, GroupConfig};

/// 弹窗要做什么（确定后执行）。
#[derive(Clone, Copy)]
pub enum PromptKind {
    /// 改网关配置里的一个字段（不允许清空）。
    Gateway(fn(&mut GatewayConfig, String)),
    /// 改网关配置里的可选字段（允许清空，如代理账号密码）。
    GatewayOptional(fn(&mut GatewayConfig, String)),
    /// 给 hosts 增加一个目标域名。
    AddDomain,
    /// 给机房优选增加一个机房码。
    AddColo,
    /// 给路由组加成员（`target` 是组 id）。
    AddMember,
    /// 启用一个直连模型。
    EnableModel,
    /// 新建路由组：先问 id。
    AddGroupId,
    /// 新建路由组：再问成员（`target` 是组 id）。
    AddGroupMember,
}

/// 两种动作只要类型相同就算相等（函数指针地址不保证唯一，不比它）。
impl PartialEq for PromptKind {
    fn eq(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// 一次文本输入。
#[derive(Clone, PartialEq)]
pub struct Prompt {
    pub title: &'static str,
    pub desc: &'static str,
    pub placeholder: &'static str,
    /// 输入框的初始文本。
    pub initial: String,
    /// 输入内容保密（key）。
    pub secret: bool,
    /// 动作需要的上下文（组 id）。
    pub target: String,
    pub action: PromptKind,
}

/// 打开弹窗。
pub fn open(st: &AppState, p: Prompt) {
    st.prompt_text.set(p.initial.clone());
    st.prompt.set(Some(p));
}

/// 确定：按动作写回配置。
fn submit(st: &AppState) {
    let Some(p) = st.prompt.get() else {
        return;
    };
    let value = st.prompt_text.get().trim().to_string();
    st.prompt.set(None);
    match p.action {
        PromptKind::Gateway(apply) => {
            if value.is_empty() {
                return;
            }
            let mut cfg = st.gateway.get();
            apply(&mut cfg, value);
            st.save_gateway(cfg);
        }
        PromptKind::GatewayOptional(apply) => {
            let mut cfg = st.gateway.get();
            apply(&mut cfg, value);
            st.save_gateway(cfg);
        }
        PromptKind::AddDomain => {
            let d = value.to_ascii_lowercase();
            if !hosts_core::is_pinned_domain(&d) {
                st.log(
                    crate::log::Level::Skip,
                    crate::log::Action::Config,
                    format!("域名 {d} 不在固定策略内（只允许 opencode.ai 及子域）"),
                );
                return;
            }
            let mut cfg = st.config.get();
            if !cfg.hosts_entries.contains(&d) {
                cfg.hosts_entries.push(d);
                st.save_config(cfg);
            }
        }
        PromptKind::AddColo => {
            let code = value.to_ascii_uppercase();
            if code.len() == 3 && code.chars().all(|c| c.is_ascii_uppercase()) {
                let mut cfg = st.config.get();
                if !cfg.colos.contains(&code) {
                    cfg.colos.push(code);
                    st.save_config(cfg);
                }
            }
        }
        PromptKind::AddMember => add_member(st.clone(), p.target, value),
        PromptKind::EnableModel => {
            let mut cfg = st.gateway.get();
            if !cfg.enabled_models.contains(&value) {
                cfg.enabled_models.push(value);
            }
            st.save_gateway(cfg);
        }
        PromptKind::AddGroupId => {
            let slug = GroupConfig::slug(&value);
            if slug.is_empty() {
                return;
            }
            open(
                st,
                Prompt {
                    title: "组里放什么",
                    desc: "成员：模型 id、free:* 或 *deepseek* 这样的模式",
                    placeholder: "free:*",
                    initial: String::new(),
                    secret: false,
                    target: slug,
                    action: PromptKind::AddGroupMember,
                },
            );
        }
        PromptKind::AddGroupMember => {
            let mut cfg = st.gateway.get();
            if let Some(g) = cfg.groups.iter_mut().find(|g| g.id == p.target) {
                g.add_member(value);
            } else {
                cfg.groups.push(GroupConfig {
                    id: p.target.clone(),
                    name: p.target,
                    members: vec![value],
                    ..Default::default()
                });
            }
            st.save_gateway(cfg);
        }
    }
}

/// 文本输入弹窗（`prompt` 为 `Some` 时显示）。
pub fn prompt_modal(st: AppState) -> impl IntoElement {
    let s = st.clone();
    when(
        move || s.prompt.get().is_some(),
        {
            let st = st.clone();
            move || {
                let Some(p) = st.prompt.get() else {
                    return view();
                };
                let t = theme();
                let ring = t.ring;
                let s_input = st.clone();
                let s_change = st.clone();
                let s_submit = st.clone();
                let s_submit_key = st.clone();
                let s_cancel = st.clone();
                view()
                    .absolute()
                    .inset_0()
                    .bg(AdaptiveColor::rgb(0x000000, 0x000000).opacity(0.4))
                    .child(
                        nsh_base::dialog()
                            .items_center()
                            .justify_center()
                            .auto_focus(true)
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
                                    .child(text(p.title).text_size(px(14.0)))
                                    .child(w::footnote(p.desc))
                                    .child(
                                        input()
                                            .w_full()
                                            .px(px(10.0))
                                            .py(px(6.0))
                                            .rounded(px(6.0))
                                            .border_1()
                                            .border_color(t.border)
                                            .bg(t.background)
                                            .focus(move |s| s.border_color(ring))
                                            .focus_visible(move |s| {
                                                s.ring(px(2.0)).ring_color(ring.opacity(0.35))
                                            })
                                            .value(move || s_input.prompt_text.get())
                                            .placeholder(p.placeholder)
                                            .masked(p.secret)
                                            .auto_focus(true)
                                            .on_change(move |v: &str| {
                                                s_change.prompt_text.set(v.to_string());
                                            })
                                            .on_submit(move |_: &str| {
                                                submit(&s_submit_key);
                                            }),
                                    )
                                    .child(
                                        view()
                                            .w_full()
                                            .flex_row()
                                            .justify_end()
                                            .gap(px(6.0))
                                            .child(w::ghost_button("取消").on_press(move || {
                                                s_cancel.prompt.set(None);
                                            }))
                                            .child(w::primary_button("保存").on_press(move || {
                                                submit(&s_submit);
                                            })),
                                    ),
                            ),
                    )
            }
        },
    )
}
