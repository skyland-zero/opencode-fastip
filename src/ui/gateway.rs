//! 网关页：本地供应商、上游 key、监听、代理与路由组。

use nsh_base::theme;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::gateway::config::{mask_key, mask_proxy, GatewayConfig};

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
                    .gap(px(12.0))
                    .child(gateway_section(st.clone()))
                    .child(groups_section(st)),
            ),
        )
        .border_color(t.border)
}

// ------------------------------------------------------------ 网关

fn gateway_section(st: AppState) -> View {
    let t = theme();
    let animate = st.animates();
    let s = st.clone();
    let s_base = st.clone();
    let s_provider = st.clone();
    let s_url = st.clone();
    let s_proxy = st.clone();
    let s_key = st.clone();
    let s_on = st.clone();
    w::card()
        .child(w::section("网关（本地供应商）"))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(
                    view()
                        .gap(px(2.0))
                        .child(text("客户端供应商").text_size(px(13.0)))
                        .child(w::footnote("agent 里的模型写作 供应商/组")),
                )
                .child(w::badge(
                    move || s_provider.gateway.get().provider.clone(),
                    w::accent(),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(
                    view()
                        .gap(px(2.0))
                        .child(text("上游").text_size(px(13.0)))
                        .child(w::footnote(move || s_base.gateway.get().upstream_base.clone())),
                )
                .child(w::badge("OpenCode Go", w::accent())),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(
                    view()
                        .gap(px(2.0))
                        .child(text("上游 key").text_size(px(13.0)))
                        .child(w::footnote(move || mask_key(&s_key.gateway.get().upstream_key))),
                )
                .child(w::ghost_button("填入 key").on_press(move || {
                    let s2 = st.clone();
                    spawn(async move {
                        let r = nsh_base::alert_dialog()
                            .title("上游 key")
                            .description("OpenCode Go 订阅 key（oc_sk_...）")
                            .input(nsh_base::AlertDialogInput::new().placeholder("oc_sk_..."))
                            .action("ok", "保存")
                            .cancel("cancel", "取消")
                            .show()
                            .await;
                        if let Ok(r) = r
                            && r.action.as_deref() == Some("ok")
                            && let Some(v) = r.value
                        {
                            let key = v.trim().to_string();
                            if !key.is_empty() {
                                let mut cfg = s2.gateway.get();
                                cfg.upstream_key = key;
                                s2.save_gateway(cfg);
                            }
                        }
                    });
                })),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .w_full()
                .child(
                    view()
                        .gap(px(2.0))
                        .child(text("启用网关").text_size(px(13.0)))
                        .child(w::footnote("本机 OpenAI 兼容入口")),
                )
                .child({
                    let on = {
                        let s2 = s_on.clone();
                        move || s2.gateway.get().enabled
                    };
                    w::switch_pill(on, animate, move || {
                        let mut cfg = s_on.gateway.get();
                        cfg.enabled = !cfg.enabled;
                        s_on.save_gateway(cfg);
                    })
                }),
        )
        .child(w::kv("监听地址", move || s.gateway.get().listen))
        .child(w::kv("接口地址", move || {
            format!("http://{}/v1", s_url.gateway.get().listen)
        }))
        .child(w::kv("代理", move || {
            mask_proxy(&s_proxy.gateway.get().proxy.url)
        }))
        .child(w::footnote(|| {
            format!("配置文件 {}", GatewayConfig::path().display())
        }))
        .child(w::footnote(
            "代理 proxy.url 仍在 gateway.json 里手填；网关已在运行时，改动需重启应用生效",
        ))
        .border_color(t.border)
}

// ------------------------------------------------------------ 路由组

fn groups_section(st: AppState) -> View {
    let t = theme();
    let s = st.clone();
    w::card()
        .child(w::section("路由组"))
        .child(each(
            move || s.gateway.get().groups,
            |g: &crate::gateway::config::GroupConfig| g.id.clone(),
            |item, _| {
                let g = item.get();
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .py(px(2.0))
                    .child(
                        view()
                            .gap(px(1.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(w::badge(g.id.clone(), w::accent()))
                                    .child(text(g.name.clone()).text_size(px(13.0))),
                            )
                            .child(w::footnote(g.note.clone())),
                    )
                    .child(w::footnote(format!(
                        "{} · {} 个成员",
                        g.routing.label(),
                        g.members.len()
                    )))
            },
        ))
        .child(w::footnote(
            "组的增删、成员与选路策略仍在 gateway.json 里改",
        ))
        .border_color(t.border)
}
