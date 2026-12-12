//! 网关页：本地供应商、上游 key、监听、代理与路由组（全部可编辑）。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::gateway::config::{
    generate_key, mask_key, mask_proxy, GatewayConfig, GroupConfig, ProxyMode,
};

// Argus 风格设置卡的图标：stroke="currentColor"，由 setting_card 设成主题文字色。
const ICON_PROVIDER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2.5 3.5 7.2v9.6L12 21.5l8.5-4.7V7.2z"/><path d="m3.5 7.2 8.5 4.7 8.5-4.7M12 21.5V11.9"/></svg>"##;
const ICON_UPSTREAM: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.5 3.7 5.5 3.7 9S14.5 18.5 12 21c-2.5-2.5-3.7-5.5-3.7-9S9.5 5.5 12 3z"/></svg>"##;
const ICON_KEY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="15" r="4"/><path d="m10.8 12.2 8-8M17 6l2 2M14.5 8.5l2 2"/></svg>"##;
const ICON_CLIENT_KEY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="10" width="16" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3M12 14v3"/></svg>"##;
const ICON_POWER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2.5v9M6.3 5.7a9 9 0 1 0 11.4 0"/></svg>"##;
const ICON_LISTEN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="4" width="19" height="13" rx="2"/><path d="M8 21h8M12 17v4M6.5 12.5l2.5-2.5 2.5 2.5 3.5-4 2.5 2.5"/></svg>"##;
const ICON_PROXY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M8.5 6H15a3 3 0 0 1 0 6H9a3 3 0 0 0 0 6h6.5"/></svg>"##;
const ICON_USER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8" r="4"/><path d="M4.5 21a7.5 7.5 0 0 1 15 0"/></svg>"##;
const ICON_SCOPE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 5h18l-7 8v6l-4 2v-8z"/></svg>"##;
const ICON_PROTOCOL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m8 7-5 5 5 5M16 7l5 5-5 5M14 4l-4 16"/></svg>"##;
const ICON_FILE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2.5H6a2 2 0 0 0-2 2v15a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8.5z"/><path d="M14 2.5v6h6M8 13h8M8 17h6"/></svg>"##;
const ICON_LAYERS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m12 2.5 9 5-9 5-9-5z"/><path d="m3 12 9 5 9-5M3 16.5l9 5 9-5"/></svg>"##;
const ICON_LIST: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M8 6h13M8 12h13M8 18h13M3.5 6h.01M3.5 12h.01M3.5 18h.01"/></svg>"##;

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
    let s_gen_key = st.clone();
    let s_on = st.clone();
    let s_scope = st.clone();
    w::setting_group(
        "网关（本地供应商）",
        vec![
            w::setting_card(
                ICON_PROVIDER,
                "客户端供应商",
                "agent 里的模型写作 供应商/组",
                edit_value(
                    st.clone(),
                    "客户端供应商",
                    "agent 里看到的 provider id，小写字母/数字/短横线",
                    "laputa",
                    display_plain,
                    false,
                    false,
                    |c| c.provider.clone(),
                    |cfg, v| cfg.provider = v,
                ),
            ),
            w::setting_card(
                ICON_CLIENT_KEY,
                "客户端 key",
                "opencode 连网关时携带；留空不校验",
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(w::ghost_button("生成").on_press(move || {
                        let mut cfg = s_gen_key.gateway.get();
                        cfg.api_key = generate_key();
                        s_gen_key.save_gateway(cfg);
                    }))
                    .child(edit_value(
                        st.clone(),
                        "客户端 key",
                        "opencode 连网关时要带的 key（留空不校验）；编辑时输入框里是旧 key",
                        "sk-...",
                        mask_key,
                        false,
                        false,
                        |c| c.api_key.clone(),
                        |cfg, v| cfg.api_key = v,
                    )),
            ),
            w::setting_card(
                ICON_UPSTREAM,
                "上游地址",
                "OpenAI 兼容入口，通常以 /v1 结尾",
                edit_value(
                    st.clone(),
                    "上游地址",
                    "OpenAI 兼容入口，通常以 /v1 结尾",
                    "https://opencode.ai/inference/go/v1",
                    display_plain,
                    false,
                    false,
                    |c| c.upstream_base.clone(),
                    |cfg, v| cfg.upstream_base = v,
                ),
            ),
            w::setting_card(
                ICON_KEY,
                "上游 key",
                "OpenCode Go 订阅 key，仅露末 4 位",
                edit_value(
                    st.clone(),
                    "上游 key",
                    "OpenCode Go 订阅 key（oc_sk_...）",
                    "oc_sk_...",
                    mask_key,
                    true,
                    false,
                    |c| c.upstream_key.clone(),
                    |cfg, v| cfg.upstream_key = v,
                ),
            ),
            w::setting_card(
                ICON_PROTOCOL,
                "目录首选协议",
                "仅用于 /v1/models 展示；逗号分隔，实际转发由调用入口决定",
                edit_value(
                    st.clone(),
                    "目录首选协议",
                    "仅用于 /v1/models 展示；实际转发由调用入口决定。逗号分隔：chat-completions, responses, messages",
                    "chat-completions,responses,messages",
                    display_plain,
                    false,
                    false,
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
            w::setting_card(
                ICON_POWER,
                "启用网关",
                "本机 OpenAI 兼容入口，关闭后下游请求不会转发",
                {
                    // 绑真实运行状态而不是配置里的 enabled：没 key/绑定失败时
                    // 配置是开的、网关却没起来，绑 enabled 会显示假开。
                    let on = {
                        let s = s_on.clone();
                        move || s.gateway_running.get()
                    };
                    w::switch_pill(on, st.animates(), move || {
                        let mut cfg = s_on.gateway.get();
                        cfg.enabled = !cfg.enabled;
                        s_on.save_gateway(cfg);
                    })
                },
            ),
            w::setting_card(
                ICON_LISTEN,
                "监听地址",
                "本机入口，改动需重启应用生效",
                edit_value(
                    st.clone(),
                    "监听地址",
                    "本机入口，如 127.0.0.1:8787；改动需重启应用生效",
                    "127.0.0.1:8787",
                    display_plain,
                    false,
                    false,
                    |c| c.listen.clone(),
                    |cfg, v| cfg.listen = v,
                ),
            ),
            w::setting_card(
                ICON_SCOPE,
                "代理范围",
                "仅区域受限模型走代理，或所有模型一律走代理（例外可覆盖）",
                w::segmented(
                    ["仅受限", "所有模型", "不用代理"],
                    {
                        let s = s_scope.clone();
                        move || match s.gateway.get().proxy.limited_regions {
                            ProxyMode::Auto => 0,
                            ProxyMode::Proxy => 1,
                            ProxyMode::Direct => 2,
                        }
                    },
                    move |i| {
                        let mut cfg = s_scope.gateway.get();
                        cfg.proxy.limited_regions =
                            [ProxyMode::Auto, ProxyMode::Proxy, ProxyMode::Direct][i];
                        s_scope.save_gateway(cfg);
                    },
                ),
            ),
            w::setting_card(
                ICON_PROXY,
                "代理地址",
                "上游请求走的代理，留空直连",
                edit_value(
                    st.clone(),
                    "代理地址",
                    "上游请求走的代理：http://127.0.0.1:7892 或 socks5h://host:1080；留空直连",
                    "socks5h://host:1080",
                    mask_proxy,
                    false,
                    true,
                    |c| c.proxy.url.clone(),
                    |cfg, v| cfg.proxy.url = v,
                ),
            ),
            w::setting_card(
                ICON_USER,
                "代理用户名",
                "留空表示不认证；也可把 user:pass@ 写进代理地址",
                edit_value(
                    st.clone(),
                    "代理用户名",
                    "代理认证用户名；留空表示不认证（也可把 user:pass@ 写进代理地址）",
                    "user",
                    display_plain,
                    false,
                    true,
                    |c| c.proxy.username.clone(),
                    |cfg, v| cfg.proxy.username = v,
                ),
            ),
            w::setting_card(
                ICON_CLIENT_KEY,
                "代理密码",
                "留空表示无密码，仅露末 4 位",
                edit_value(
                    st.clone(),
                    "代理密码",
                    "代理认证密码；留空表示无密码",
                    "••••••",
                    mask_key,
                    true,
                    true,
                    |c| c.proxy.password.clone(),
                    |cfg, v| cfg.proxy.password = v,
                ),
            ),
            w::setting_card(
                ICON_FILE,
                "配置文件",
                "gateway.json，可直接编辑；改动会在下次读取时生效",
                view()
                    .w(px(200.0))
                    .child(
                        w::footnote(GatewayConfig::path().display().to_string())
                            .truncate()
                            .tooltip(text(GatewayConfig::path().display().to_string())),
                    ),
            ),
        ],
    )
}

/// 空值显示为「未设置」的展示函数。
fn display_plain(v: &str) -> String {
    if v.trim().is_empty() {
        "未设置".to_string()
    } else {
        v.to_string()
    }
}

/// Argus 风格的值选择按钮：显示当前值（按 `display` 脱敏），点击弹窗编辑。
///
/// `optional` 决定空值是否允许写入（代理账号/密码用 Optional）。
fn edit_value(
    st: AppState,
    title: &'static str,
    desc: &'static str,
    placeholder: &'static str,
    display: fn(&str) -> String,
    secret: bool,
    optional: bool,
    field: fn(&GatewayConfig) -> String,
    apply: fn(&mut GatewayConfig, String),
) -> nsh_base::ButtonElement {
    let s_label = st.clone();
    let value = move || display(&field(&s_label.gateway.get()));
    w::select_button(value, move || {
        let s = st.clone();
        let current = field(&s.gateway.get());
        let action = if optional {
            super::prompt::PromptKind::GatewayOptional(apply)
        } else {
            super::prompt::PromptKind::Gateway(apply)
        };
        super::prompt::open(
            &s,
            super::prompt::Prompt {
                title,
                desc,
                placeholder,
                initial: current,
                secret,
                target: String::new(),
                action,
            },
        );
    })
}

// ------------------------------------------------------------ 代理例外

fn proxy_exceptions_group(st: AppState) -> View {
    let s = st.clone();
    let s_add = st.clone();
    let s_empty = st.clone();
    w::setting_group(
        "代理例外",
        vec![w::setting_with_body(
            ICON_SCOPE,
            "例外规则",
            "例外优先于代理范围：模型 id 或 group/<id>；切换顺序 代理 → 直连 → 删除",
            w::ghost_button("＋ 添加例外")
                .px(px(8.0))
                .py(px(2.0))
                .on_press(move || add_exception(s_add.clone())),
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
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
                        )),
                )
                .child(when(
                    move || s_empty.gateway.get().proxy.models.is_empty(),
                    || w::footnote("还没有例外；点「添加例外」加一条模型 id 或 group/<id>。"),
                )),
        )],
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
    let s_empty = st.clone();
    w::setting_group(
        "路由组",
        vec![w::setting_with_body(
            ICON_LAYERS,
            "组与成员",
            "拖动成员左侧的 ⠿ 排序，松手即写入并热更新到运行中的网关；停用保留位置但不再参与选路",
            w::ghost_button("＋ 添加路由组").on_press(move || {
                add_group(s_add.clone());
            }),
            view()
                .w_full()
                .flex_col()
                .child(each(
                    move || s.gateway.get().groups,
                    |g: &GroupConfig| g.id.clone(),
                    move |item, _| group_row(st.clone(), item),
                ))
                .child(when(
                    move || s_empty.gateway.get().groups.is_empty(),
                    || w::footnote("还没有路由组；先「添加路由组」，再从目录里选成员。"),
                )),
        )],
    )
}

fn models_group(st: AppState) -> View {
    let s = st.clone();
    let s_add = st.clone();
    let s_empty = st.clone();
    w::setting_group(
        "直连模型",
        vec![w::setting_with_body(
            ICON_LIST,
            "模型白名单",
            "启用的组与模型才会出现在下游（/v1/models）；未启用的直接请求返回 404",
            w::ghost_button("＋ 启用模型")
                .px(px(8.0))
                .py(px(2.0))
                .on_press(move || {
                    super::picker::open_picker(
                        &s_add,
                        super::picker::PickerTarget::DirectModel,
                    )
                }),
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .child(each(
                            move || s.gateway.get().enabled_models,
                            |m: &String| m.clone(),
                            move |item, _| enabled_model_chip(st.clone(), item.get()),
                        )),
                )
                .child(when(
                    move || s_empty.gateway.get().enabled_models.is_empty(),
                    || w::footnote("还没有直接启用的模型；点「启用模型」从目录里选。"),
                )),
        )],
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
        .py(px(10.0))
        .gap(px(4.0))
        .border_b_1()
        .border_color(border)
        .child(
            view()
                .w_full()
                .px(px(6.0))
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
                        .child(w::icon_button("✕").on_press(move || {
                            let mut cfg = s_del.gateway.get();
                            cfg.groups.retain(|x| x.id != id_del);
                            s_del.save_gateway(cfg);
                        })),
                ),
        )
        .child(
            view()
                .w_full()
                .px(px(6.0))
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
    let animate = st.animates();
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
        .child(w::switch_pill(
            move || item.get().1,
            animate,
            move || {
                let mut cfg = s_toggle.gateway.get();
                if let Some(g) = cfg.groups.iter_mut().find(|g| g.id == g_toggle) {
                    let enabled = !g.member_enabled(&m_toggle);
                    g.set_member_enabled(&m_toggle, enabled);
                }
                s_toggle.save_gateway(cfg);
            },
        ))
        .child(w::icon_button("✕").on_press(move || {
            let mut cfg = s_del.gateway.get();
            if let Some(g) = cfg.groups.iter_mut().find(|g| g.id == g_del) {
                g.remove_member(&m_del);
            }
            s_del.save_gateway(cfg);
        }))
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
