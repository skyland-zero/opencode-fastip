//! 网关页：本地供应商、上游 key、监听、代理与路由组（全部可编辑）。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::gateway::config::{
    generate_key, mask_key, mask_proxy, GatewayConfig, GroupConfig, ProxyMode,
};

pub fn page(st: AppState) -> View {
    let t = theme();
    view()
        .w_full()
        .flex_1()
        .child(
            scroll().w_full().h_full().child(
                view()
                    .w_full()
                    .p(px(16.0))
                    .gap(px(16.0))
                    .child(gateway_group(st.clone()))
                    .child(proxy_exceptions_group(st.clone()))
                    .child(groups_group(st.clone()))
                    .child(models_group(st.clone())),
            ),
        )
        .child(super::picker::model_picker(st))
        .border_color(t.border)
}

// ------------------------------------------------------------ 网关

fn gateway_group(st: AppState) -> View {
    let s_provider = st.clone();
    let s_base = st.clone();
    let s_key = st.clone();
    let s_api_key = st.clone();
    let s_gen_key = st.clone();
    let s_on = st.clone();
    let s_listen = st.clone();
    let s_proxy = st.clone();
    let s_user = st.clone();
    let s_pass = st.clone();
    let s_scope = st.clone();
    let s_proto = st.clone();
    w::group(
        "网关（本地供应商）",
        vec![
            w::row(
                "客户端供应商",
                "agent 里的模型写作 供应商/组",
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(w::badge(
                        move || s_provider.gateway.get().provider.clone(),
                        w::accent(),
                    ))
                    .child(edit_text(
                        st.clone(),
                        "客户端供应商",
                        "agent 里看到的 provider id，小写字母/数字/短横线",
                        "laputa",
                        |c| c.provider.clone(),
                        |cfg, v| cfg.provider = v,
                    )),
            ),
            w::row(
                "上游",
                move || s_base.gateway.get().upstream_base.clone(),
                edit_text(
                    st.clone(),
                    "上游地址",
                    "OpenAI 兼容入口，通常以 /v1 结尾",
                    "https://opencode.ai/inference/go/v1",
                    |c| c.upstream_base.clone(),
                    |cfg, v| cfg.upstream_base = v,
                ),
            ),
            w::row(
                "上游 key",
                move || mask_key(&s_key.gateway.get().upstream_key),
                w::ghost_button("填入 key").on_press({
                    let s = st.clone();
                    move || {
                        super::prompt::open(
                            &s,
                            super::prompt::Prompt {
                                title: "上游 key",
                                desc: "OpenCode Go 订阅 key（oc_sk_...）",
                                placeholder: "oc_sk_...",
                                initial: String::new(),
                                secret: true,
                                target: String::new(),
                                action: super::prompt::PromptKind::Gateway(|cfg, v| {
                                    cfg.upstream_key = v
                                }),
                            },
                        );
                    }
                }),
            ),
            w::row(
                "客户端 key",
                move || mask_key(&s_api_key.gateway.get().api_key),
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(w::ghost_button("生成").on_press(move || {
                        let mut cfg = s_gen_key.gateway.get();
                        cfg.api_key = generate_key();
                        s_gen_key.save_gateway(cfg);
                    }))
                    .child(edit_text(
                        st.clone(),
                        "客户端 key",
                        "opencode 连网关时要带的 key（留空不校验）；编辑时输入框里是旧 key",
                        "sk-...",
                        |c| c.api_key.clone(),
                        |cfg, v| cfg.api_key = v,
                    )),
            ),
            w::row(
                "启用网关",
                "本机 OpenAI 兼容入口",
                {
                    let on = {
                        let s = s_on.clone();
                        move || s.gateway.get().enabled
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let mut cfg = s_on.gateway.get();
                        cfg.enabled = !cfg.enabled;
                        s_on.save_gateway(cfg);
                    })
                },
            ),
            w::row(
                "监听地址",
                move || s_listen.gateway.get().listen,
                edit_text(
                    st.clone(),
                    "监听地址",
                    "本机入口，如 127.0.0.1:8787；改动需重启应用生效",
                    "127.0.0.1:8787",
                    |c| c.listen.clone(),
                    |cfg, v| cfg.listen = v,
                ),
            ),
            w::row(
                "代理",
                move || mask_proxy(&s_proxy.gateway.get().proxy.url),
                edit_optional(
                    st.clone(),
                    "代理地址",
                    "上游请求走的代理：http://127.0.0.1:7892 或 socks5h://host:1080；留空直连",
                    "socks5h://host:1080",
                    false,
                    |c| c.proxy.url.clone(),
                    |cfg, v| cfg.proxy.url = v,
                ),
            ),
            w::row(
                "代理用户名",
                move || {
                    let u = s_user.gateway.get().proxy.username;
                    if u.trim().is_empty() {
                        "未设置".to_string()
                    } else {
                        u
                    }
                },
                edit_optional(
                    st.clone(),
                    "代理用户名",
                    "代理认证用户名；留空表示不认证（也可把 user:pass@ 写进代理地址）",
                    "user",
                    false,
                    |c| c.proxy.username.clone(),
                    |cfg, v| cfg.proxy.username = v,
                ),
            ),
            w::row(
                "代理密码",
                move || mask_key(&s_pass.gateway.get().proxy.password),
                edit_optional(
                    st.clone(),
                    "代理密码",
                    "代理认证密码；留空表示无密码",
                    "••••••",
                    true,
                    |c| c.proxy.password.clone(),
                    |cfg, v| cfg.proxy.password = v,
                ),
            ),
            w::row(
                "代理范围",
                "仅区域受限模型按目录标记走代理；所有模型则一律走代理（可用例外覆盖）",
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(w::badge(
                        move || s_scope.gateway.get().proxy.limited_regions.label(),
                        w::accent(),
                    ))
                    .child(w::ghost_button("切换").on_press(move || {
                        let mut cfg = s_scope.gateway.get();
                        cfg.proxy.limited_regions = cfg.proxy.limited_regions.next();
                        s_scope.save_gateway(cfg);
                    })),
            ),
            w::row(
                "目录首选协议",
                move || s_proto.gateway.get().protocol_priority.join(" → "),
                edit_text(
                    st.clone(),
                    "目录首选协议",
                    "仅用于 /v1/models 展示；实际转发由调用入口决定。逗号分隔：chat-completions, responses, messages",
                    "chat-completions,responses,messages",
                    |c| c.protocol_priority.join(","),
                    |cfg, v| {
                        cfg.protocol_priority = v
                            .split(',')
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect()
                    },
                ),
            ),
            w::row(
                "配置文件",
                move || GatewayConfig::path().display().to_string(),
                view(),
            ),
        ],
    )
}

/// 一个「编辑」按钮：弹窗输入文本，确定后写入网关配置。
fn edit_text(
    st: AppState,
    title: &'static str,
    desc: &'static str,
    placeholder: &'static str,
    field: fn(&GatewayConfig) -> String,
    apply: fn(&mut GatewayConfig, String),
) -> nsh_base::ButtonElement {
    w::ghost_button("编辑").on_press(move || {
        let s = st.clone();
        let current = field(&s.gateway.get());
        super::prompt::open(
            &s,
            super::prompt::Prompt {
                title,
                desc,
                placeholder,
                initial: current,
                secret: false,
                target: String::new(),
                action: super::prompt::PromptKind::Gateway(apply),
            },
        );
    })
}

/// 可清空的字段（代理账号/密码）：允许输入空值，密码可掩码。
fn edit_optional(
    st: AppState,
    title: &'static str,
    desc: &'static str,
    placeholder: &'static str,
    secret: bool,
    field: fn(&GatewayConfig) -> String,
    apply: fn(&mut GatewayConfig, String),
) -> nsh_base::ButtonElement {
    w::ghost_button("编辑").on_press(move || {
        let s = st.clone();
        let current = field(&s.gateway.get());
        super::prompt::open(
            &s,
            super::prompt::Prompt {
                title,
                desc,
                placeholder,
                initial: current,
                secret,
                target: String::new(),
                action: super::prompt::PromptKind::GatewayOptional(apply),
            },
        );
    })
}

// ------------------------------------------------------------ 代理例外

fn proxy_exceptions_group(st: AppState) -> View {
    let s = st.clone();
    let s_add = st.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(w::section("代理例外"))
        .child(
            w::panel()
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .child(each(
                            move || {
                                s.gateway
                                    .get()
                                    .proxy
                                    .models
                                    .into_iter()
                                    .collect::<Vec<_>>()
                            },
                            |(k, _): &(String, ProxyMode)| k.clone(),
                            move |item, _| exception_chip(st.clone(), item.get()),
                        ))
                        .child(
                            w::ghost_button("＋ 添加例外")
                                .px(px(8.0))
                                .py(px(2.0))
                                .on_press(move || add_exception(s_add.clone())),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(14.0))
                        .py(px(8.0))
                        .child(w::footnote(
                            "例外优先于代理范围：模型 id 或 group/<id>；切换顺序 代理 → 直连 → 删除",
                        )),
                ),
        )
}

fn exception_chip(st: AppState, entry: (String, ProxyMode)) -> View {
    let (key, mode) = entry;
    let s_cycle = st.clone();
    let s_del = st.clone();
    let k_cycle = key.clone();
    let k_del = key.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(theme().muted)
        .child(w::mono(format!("{key} · {}", mode.label()), 11.0))
        .child(
            w::ghost_button("切换")
                .px(px(4.0))
                .py(px(0.0))
                .on_press(move || {
                    let mut cfg = s_cycle.gateway.get();
                    if let Some(m) = cfg.proxy.models.get_mut(&k_cycle) {
                        let next = m.next();
                        if next == ProxyMode::Auto {
                            cfg.proxy.models.remove(&k_cycle);
                        } else {
                            *m = next;
                        }
                        s_cycle.save_gateway(cfg);
                    }
                }),
        )
        .child(
            w::ghost_button("✕")
                .px(px(4.0))
                .py(px(0.0))
                .on_press(move || {
                    let mut cfg = s_del.gateway.get();
                    cfg.proxy.models.remove(&k_del);
                    s_del.save_gateway(cfg);
                }),
        )
}

fn add_exception(st: AppState) {
    super::prompt::open(
        &st,
        super::prompt::Prompt {
            title: "代理例外",
            desc: "模型 id 或 group/<id>；优先于代理范围设置",
            placeholder: "group/deepseek",
            initial: String::new(),
            secret: false,
            target: String::new(),
            action: super::prompt::PromptKind::Gateway(|cfg, v| {
                cfg.proxy.models.insert(v, ProxyMode::Proxy);
            }),
        },
    );
}

// ------------------------------------------------------------ 路由组

fn groups_group(st: AppState) -> View {
    let s = st.clone();
    let s_add = st.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(w::section("路由组"))
        .child(
            w::panel()
                .child(each(
                    move || s.gateway.get().groups,
                    |g: &GroupConfig| g.id.clone(),
                    move |item, _| group_row(st.clone(), item),
                ))
                .child(
                    view()
                        .w_full()
                        .px(px(14.0))
                        .py(px(8.0))
                        .child(w::ghost_button("＋ 添加路由组").on_press(move || {
                            add_group(s_add.clone());
                        })),
                ),
        )
        .child(w::footnote(
            "拖动成员左侧的 ⠿ 排序，松手即写入并热更新到运行中的网关；停用保留位置但不再参与选路；也仍可直接编辑 gateway.json",
        ))
}

fn models_group(st: AppState) -> View {
    let s = st.clone();
    let s_add = st.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(w::section("直连模型"))
        .child(
            w::panel()
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .child(each(
                            move || s.gateway.get().enabled_models,
                            |m: &String| m.clone(),
                            move |item, _| enabled_model_chip(st.clone(), item.get()),
                        ))
                        .child(
                            w::ghost_button("＋ 启用模型")
                                .px(px(8.0))
                                .py(px(2.0))
                                .on_press(move || {
                                    super::picker::open_picker(
                                        &s_add,
                                        super::picker::PickerTarget::DirectModel,
                                    )
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(14.0))
                        .py(px(8.0))
                        .child(w::footnote(
                            "启用的组与模型才会出现在下游（/v1/models）；接入页会列出目录全部模型，勾选未启用项时自动加进这里；未启用的直接请求返回 404",
                        )),
                ),
        )
}

fn enabled_model_chip(st: AppState, id: String) -> View {
    let muted = theme().muted;
    let s = st.clone();
    let id2 = id.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(muted)
        .child(w::mono(id, 11.0))
        .child(
            w::ghost_button("✕")
                .px(px(4.0))
                .py(px(0.0))
                .on_press(move || {
                    let mut cfg = s.gateway.get();
                    cfg.enabled_models.retain(|x| x != &id2);
                    s.save_gateway(cfg);
                }),
        )
}

fn group_row(st: AppState, g: ReadSignal<GroupConfig>) -> View {
    let border = theme().border;
    let animate = st.animates();
    let id = g.get().id.clone();
    let s_cycle = st.clone();
    let s_del = st.clone();
    let s_addm = st.clone();
    let s_on = st.clone();
    let s_toggle = st.clone();
    let id_cycle = id.clone();
    let id_del = id.clone();
    let id_addm = id.clone();
    let id_on = id.clone();
    let id_toggle = id.clone();
    view()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .gap(px(4.0))
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(w::badge(id.clone(), w::accent()))
                        .child(text(move || g.get().name.clone()).text_size(px(13.0))),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(w::switch_pill(
                            move || {
                                s_on.gateway
                                    .get()
                                    .groups
                                    .iter()
                                    .find(|x| x.id == id_on)
                                    .map(|x| x.enabled)
                                    .unwrap_or(false)
                            },
                            animate,
                            move || {
                                let mut cfg = s_toggle.gateway.get();
                                if let Some(x) = cfg.groups.iter_mut().find(|x| x.id == id_toggle) {
                                    x.enabled = !x.enabled;
                                }
                                s_toggle.save_gateway(cfg);
                            },
                        ))
                        .child(
                            w::ghost_button("✕")
                                .px(px(8.0))
                                .py(px(2.0))
                                .on_press(move || {
                                    let mut cfg = s_del.gateway.get();
                                    cfg.groups.retain(|x| x.id != id_del);
                                    s_del.save_gateway(cfg);
                                }),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(w::footnote("策略"))
                .child(w::footnote(move || g.get().routing.label()))
                .child(
                    w::ghost_button("切换")
                        .px(px(8.0))
                        .py(px(2.0))
                        .on_press(move || {
                            let mut cfg = s_cycle.gateway.get();
                            if let Some(x) = cfg.groups.iter_mut().find(|x| x.id == id_cycle) {
                                x.routing = x.routing.next();
                            }
                            s_cycle.save_gateway(cfg);
                        }),
                )
                .child(w::footnote(move || format!("{} 个成员", g.get().members.len()))),
        )
        .child(
            view()
                .w_full()
                .gap(px(2.0))
                .child(each(
                    move || {
                        let g = g.get();
                        g.members
                            .iter()
                            .map(|m| (m.clone(), g.member_enabled(m)))
                            .collect::<Vec<_>>()
                    },
                    |(m, _): &(String, bool)| m.clone(),
                    {
                        let st = st.clone();
                        move |item, index| member_row(st.clone(), id.clone(), item, index)
                    },
                ))
                .child(
                    w::ghost_button("＋ 成员")
                        .px(px(8.0))
                        .py(px(2.0))
                        .on_press(move || {
                            super::picker::open_picker(
                                &s_addm,
                                super::picker::PickerTarget::Group(id_addm.clone()),
                            )
                        }),
                ),
        )
}

/// 一行成员：`⠿` 是拖拽把手，整行跟随拖动，松手后落到目标位置。
///
/// 行高固定，松手时用纵向位移 / 行高算目标下标；停用只改标记、不动位置。
const MEMBER_ROW_H: f32 = 28.0;

fn member_row(
    st: AppState,
    group: String,
    item: ReadSignal<(String, bool)>,
    index: ReadSignal<usize>,
) -> View {
    let member = item.get().0;
    let drag_y = animated_value(0.0);
    let s_drag = st.clone();
    let s_toggle = st.clone();
    let s_del = st.clone();
    let g_drag = group.clone();
    let g_toggle = group.clone();
    let g_del = group;
    let m_toggle = member.clone();
    let m_del = member.clone();
    view()
        .w_full()
        .h(px(MEMBER_ROW_H))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(6.0))
        .rounded(px(4.0))
        .bg(move || if item.get().1 { theme().muted } else { theme().border })
        // 第二个参数才是纵向值：传错轴就只会识别水平拖拽。
        .pan_values(None, Some(&drag_y))
        .bind_translate_y(&drag_y)
        .on_pan_end(move |e: &PanEvent| {
            // 先归位：排序后这里会被重建，没排序则弹回原处。
            drag_y.set(0.0);
            let from = index.get();
            let shift = (e.translation.y.0 / MEMBER_ROW_H).round() as isize;
            let to = (from as isize + shift).max(0) as usize;
            if to == from {
                return;
            }
            let mut cfg = s_drag.gateway.get();
            let moved = cfg
                .groups
                .iter_mut()
                .find(|g| g.id == g_drag)
                .is_some_and(|g| g.move_member(from, to));
            if moved {
                s_drag.save_gateway(cfg);
            }
        })
        .child(w::footnote("⠿"))
        .child(
            w::mono(move || item.get().0, 11.0)
                .flex_1()
                .text_color(move || {
                    if item.get().1 {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .child(
            text(move || if item.get().1 { "" } else { "停用" })
                .text_size(px(10.0))
                .text_color(theme().destructive),
        )
        .child(
            w::ghost_button(move || -> &'static str {
                if item.get().1 { "停用" } else { "启用" }
            })
            .px(px(4.0))
            .py(px(0.0))
            .on_press(move || {
                let mut cfg = s_toggle.gateway.get();
                if let Some(g) = cfg.groups.iter_mut().find(|g| g.id == g_toggle) {
                    let enabled = !g.member_enabled(&m_toggle);
                    g.set_member_enabled(&m_toggle, enabled);
                }
                s_toggle.save_gateway(cfg);
            }),
        )
        .child(
            w::ghost_button("✕")
                .px(px(4.0))
                .py(px(0.0))
                .on_press(move || {
                    let mut cfg = s_del.gateway.get();
                    if let Some(g) = cfg.groups.iter_mut().find(|g| g.id == g_del) {
                        g.remove_member(&m_del);
                    }
                    s_del.save_gateway(cfg);
                }),
        )
}

// ------------------------------------------------------------ 组编辑

fn add_group(st: AppState) {
    super::prompt::open(
        &st,
        super::prompt::Prompt {
            title: "添加路由组",
            desc: "组 id，例如 free / deepseek",
            placeholder: "free",
            initial: String::new(),
            secret: false,
            target: String::new(),
            action: super::prompt::PromptKind::AddGroupId,
        },
    );
}

pub(super) fn add_member(st: AppState, group: String, member: String) {
    let mut cfg = st.gateway.get();
    if let Some(g) = cfg.groups.iter_mut().find(|g| g.id == group) {
        if !g.add_member(member) {
            return;
        }
    }
    st.save_gateway(cfg);
}
