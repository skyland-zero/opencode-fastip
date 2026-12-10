//! 概览页：路由动画、当前生效、快捷动作、最近日志。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use nsh_base::theme;
use nsh_core::SvgPaint;
use nsh_core::element::CanvasArg;
use nsh_core::prelude::*;

use super::state::AppState;
use super::widgets as w;
use crate::log::LogLine;

pub fn page(st: AppState) -> View {
    view().w_full().flex_1().child(
        scroll().w_full().h_full().child(
            view()
                .w_full()
                .p(px(16.0))
                .gap(px(12.0))
                .child(routing_card(st.clone()))
                .child(super::status::current_card(st.clone()))
                .child(recent_logs(st)),
        ),
    )
}

// ------------------------------------------------------------ 路由动画

/// 一段三次贝塞尔连线。
#[derive(Clone, Copy)]
struct Leg {
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
}

impl Leg {
    /// 曲线上 `t`（0..1）处的点。
    fn point(&self, t: f32) -> (f32, f32) {
        cubic(self.p0, self.p1, self.p2, self.p3, t.clamp(0.0, 1.0))
    }

    /// 按 `node`（0..1）在曲线上插值出的 x、y（原生动画节点，不逐帧重算）。
    fn interpolated(&self, node: &AnimatedNode) -> (AnimatedNode, AnimatedNode) {
        const N: usize = 24;
        let ts: Vec<f32> = (0..=N).map(|i| i as f32 / N as f32).collect();
        let pts: Vec<(f32, f32)> = ts.iter().map(|t| self.point(*t)).collect();
        let xs: Vec<f32> = pts.iter().map(|p| p.0).collect();
        let ys: Vec<f32> = pts.iter().map(|p| p.1).collect();
        (node.interpolate(&ts, &xs), node.interpolate(&ts, &ys))
    }
}

/// 三次贝塞尔在 `t` 处的坐标。
fn cubic(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        p0.0 * a + p1.0 * b + p2.0 * c + p3.0 * d,
        p0.1 * a + p1.1 * b + p2.1 * c + p3.1 * d,
    )
}

/// agent → 网关的一条连线；`offset` 是这条来源的竖直偏移（多个 agent 分行）。
fn leg_a(w: f32, h: f32, offset: f32) -> Leg {
    let y = h * 0.5 + offset;
    let bow = (h * 0.25).max(8.0);
    Leg {
        p0: (36.0, y),
        p1: (w * 0.24, y - bow),
        p2: (w * 0.32, y - bow),
        p3: (w * 0.5 - 24.0, h * 0.5),
    }
}

/// 网关 → 上游的一条连线（下拱）。
fn leg_b(w: f32, h: f32) -> Leg {
    let y = h * 0.5;
    let bow = (h * 0.25).max(8.0);
    Leg {
        p0: (w * 0.5 + 24.0, y),
        p1: (w * 0.68, y + bow),
        p2: (w * 0.76, y + bow),
        p3: (w - 42.0, y),
    }
}

/// 中线上的两条连线（测试用）。
#[cfg(test)]
fn legs(w: f32, h: f32) -> [Leg; 2] {
    [leg_a(w, h, 0.0), leg_b(w, h)]
}

fn routing_card(st: AppState) -> View {
    let t = theme();
    let (primary, border, fg, muted, danger) = (
        t.primary,
        t.border,
        t.foreground,
        t.muted_foreground,
        t.destructive,
    );
    let s_flow = st.clone();
    let s_agent = st.clone();
    let s_model = st.clone();
    let s_recent = st.clone();
    let s_last = st.clone();
    let s_last_color = st.clone();
    let s_hub = st.clone();
    let status = {
        let s = st.clone();
        move || {
            let listen = s.gateway.get().listen;
            if s.gateway.get().enabled && crate::gateway::started() {
                format!("{listen} · 运行中")
            } else {
                format!("{listen} · 未运行")
            }
        }
    };
    // 运行中时用最近一个 agent 的颜色，空闲时用边框色。
    let color = move || {
        if s_flow.gateway.get().enabled && crate::gateway::started() {
            latest_event(&s_flow)
                .map(|e| agent_color(&e.agent))
                .unwrap_or(primary)
        } else {
            border
        }
    };
    w::card()
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_between()
                .items_center()
                .child(w::section("路由"))
                .child(w::footnote(move || {
                    if s_hub.gateway.get().enabled && crate::gateway::started() {
                        format!("{} 次", s_hub.route_events.get().len())
                    } else {
                        String::new()
                    }
                })),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_between()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(move || latest_agent(&s_agent))
                        .text_size(px(11.0))
                        .truncate()
                        .text_color(move || agent_color(&latest_agent_id(&s_recent))),
                )
                .child(
                    text(move || hub_label(&s_hub))
                        .text_size(px(11.0))
                        .text_color(fg),
                )
                .child(
                    text(move || latest_target(&s_model))
                        .text_size(px(11.0))
                        .truncate()
                        .text_color(muted),
                ),
        )
        .child(routing_canvas(st.clone(), color))
        .child(members_row(st.clone()))
        .child(agents_row(st.clone()))
        .child(
            w::footnote(move || latest_line(&s_last).unwrap_or_else(status))
                .text_color(move || {
                    match latest_event(&s_last_color) {
                        Some(e) if e.status == 0 || e.status >= 400 => danger,
                        _ => muted,
                    }
                }),
        )
        .child(recent_routes(st))
}

fn latest_event(st: &AppState) -> Option<crate::gateway::server::RouteEvent> {
    st.route_events.with(|v| v.last().cloned())
}

fn latest_agent(st: &AppState) -> String {
    latest_event(st)
        .map(|e| e.agent_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "agent".to_string())
}

fn latest_agent_id(st: &AppState) -> String {
    latest_event(st).map(|e| e.agent).unwrap_or_default()
}

fn latest_target(st: &AppState) -> String {
    latest_event(st)
        .map(|e| short_model(&e.final_model))
        .unwrap_or_else(|| "OpenCode Go".to_string())
}

fn latest_line(st: &AppState) -> Option<String> {
    let e = latest_event(st)?;
    let code = if e.status == 0 {
        "ERR".to_string()
    } else {
        e.status.to_string()
    };
    Some(format!(
        "{} · {} · {} · {}ms · {}",
        e.agent_name,
        route_via(&e),
        hop_chain(&e),
        e.ms,
        code
    ))
}

/// 成员节点上的一项。
#[derive(Clone, PartialEq)]
struct MemberChip {
    id: String,
    note: String,
    state: TryState,
    /// 是不是最终回答的模型。
    final_model: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TryState {
    Answered,
    Failed,
    Untried,
}

/// 最近一次请求的候选成员及各自的结局（没试过的保留为候选）。
fn member_states(e: &crate::gateway::server::RouteEvent) -> Vec<MemberChip> {
    e.members
        .iter()
        .map(|m| {
            let tr = e.tries.iter().rev().find(|t| &t.member == m);
            let (state, note) = match tr {
                Some(t) if t.status > 0 && t.status < 400 => {
                    (TryState::Answered, t.status.to_string())
                }
                Some(t) if t.status == 0 => (TryState::Failed, "ERR".to_string()),
                Some(t) => (TryState::Failed, t.status.to_string()),
                None => (TryState::Untried, "–".to_string()),
            };
            MemberChip {
                id: short_model(m),
                note,
                state,
                final_model: m == &e.final_model,
            }
        })
        .collect()
}

/// 一行成员节点：试过的标状态，最终模型高亮。
fn members_row(st: AppState) -> View {
    let s = st.clone();
    let t = theme();
    let (fg, muted, border) = (t.foreground, t.muted_foreground, t.border);
    let (ok, bad, accent) = (w::success(), w::danger(), w::accent());
    view().w_full().flex_row().gap(px(6.0)).items_center().flex_wrap().child(
        each(
            move || {
                latest_event(&s)
                    .map(|e| member_states(&e))
                    .unwrap_or_default()
            },
            |c: &MemberChip| format!("{}-{}-{}", c.id, c.note, c.final_model),
            move |item, _| {
                let (fg, muted, border) = (fg, muted, border);
                let (ok, bad, accent) = (ok, bad, accent);
                view()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(move || {
                        if item.get().final_model {
                            accent
                        } else {
                            border
                        }
                    })
                    .bg(move || {
                        if item.get().final_model {
                            accent.map(|c| c.alpha(0.10))
                        } else {
                            nsh_core::Hsla::transparent_black().into()
                        }
                    })
                    .flex_row()
                    .gap(px(4.0))
                    .items_center()
                    .child(
                        view()
                            .w(px(5.0))
                            .h(px(5.0))
                            .rounded(px(2.5))
                            .bg(move || match item.get().state {
                                TryState::Answered => ok,
                                TryState::Failed => bad,
                                TryState::Untried => muted,
                            }),
                    )
                    .child(
                        text(move || item.get().id)
                            .text_size(px(11.0))
                            .text_color(fg),
                    )
                    .child(
                        text(move || item.get().note)
                            .text_size(px(10.0))
                            .text_color(move || match item.get().state {
                                TryState::Answered => ok,
                                TryState::Failed => bad,
                                TryState::Untried => muted,
                            }),
                    )
            },
        ),
    )
}

/// 来源图例上的一项。
#[derive(Clone, PartialEq)]
struct AgentChip {
    id: String,
    name: String,
    model: String,
}

/// 最近出现过的 agent（去重，最新在前，最多 3 个），每个带它最近一次请求的模型。
fn recent_agents(st: &AppState) -> Vec<AgentChip> {
    collect_agents(&st.route_events.get())
}

fn collect_agents(
    events: &[crate::gateway::server::RouteEvent],
) -> Vec<AgentChip> {
    let mut out: Vec<AgentChip> = Vec::new();
    for e in events.iter().rev() {
        if out.iter().any(|c| c.id == e.agent) {
            continue;
        }
        out.push(AgentChip {
            id: e.agent.clone(),
            name: e.agent_name.clone(),
            model: short_model(&e.final_model),
        });
        if out.len() == 3 {
            break;
        }
    }
    if out.is_empty() {
        out.push(AgentChip {
            id: String::new(),
            name: "agent".into(),
            model: "暂无请求".into(),
        });
    }
    out
}

/// 一行来源图例：颜色点 + agent 名 + 它最近请求的模型。
fn agents_row(st: AppState) -> View {
    let s = st.clone();
    let muted = theme().muted_foreground;
    view()
        .w_full()
        .flex_row()
        .gap(px(12.0))
        .items_center()
        .flex_wrap()
        .child(each(
            move || recent_agents(&s),
            |c: &AgentChip| format!("{}-{}", c.id, c.model),
            move |item, _| {
                let muted = muted;
                view()
                    .flex_row()
                    .gap(px(4.0))
                    .items_center()
                    .child(
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(move || agent_color(&item.get().id)),
                    )
                    .child(
                        text(move || item.get().name)
                            .text_size(px(11.0))
                            .text_color(muted),
                    )
                    .child(
                        text(move || format!("· {}", item.get().model))
                            .text_size(px(11.0))
                            .text_color(muted),
                    )
            },
        ))
}

fn short_model(id: &str) -> String {
    // 去掉常见前缀，舞台上只留可读名字。
    id.rsplit('/').next().unwrap_or(id).to_string()
}

fn agent_color(agent: &str) -> AdaptiveColor {
    let t = theme();
    if agent.is_empty() || agent == "other" {
        return t.muted_foreground;
    }
    // 稳定哈希到少量主题友好的强调色。
    let mut h = DefaultHasher::new();
    agent.hash(&mut h);
    let n = (h.finish() % 4) as u8;
    match n {
        0 => t.primary,
        1 => t.chart_2,
        2 => t.chart_4,
        _ => t.chart_1,
    }
}

/// 一次请求的跳链：`glm-5.3 429 → deepseek 200`。
fn hop_chain(e: &crate::gateway::server::RouteEvent) -> String {
    if e.tries.is_empty() {
        return short_model(&e.final_model);
    }
    e.tries
        .iter()
        .map(|t| {
            let code = if t.status == 0 {
                "ERR".to_string()
            } else {
                t.status.to_string()
            };
            format!("{} {code}", short_model(&t.member))
        })
        .collect::<Vec<_>>()
        .join(" → ")
}

/// 请求面向的组/模型（带策略）。
fn route_via(e: &crate::gateway::server::RouteEvent) -> String {
    match (&e.group, &e.routing) {
        (Some(g), Some(r)) => format!("group/{g} · {r}"),
        (Some(g), None) => format!("group/{g}"),
        _ => short_model(&e.asked),
    }
}

fn recent_routes(st: AppState) -> View {
    let s = st.clone();
    let (muted, bad) = (theme().muted_foreground, w::danger());
    view().w_full().gap(px(4.0)).child(each(
        move || {
            let mut v = s.route_events.get();
            v.reverse();
            v.truncate(4);
            v
        },
        |e: &crate::gateway::server::RouteEvent| format!("{}-{}", e.seq, e.ts_ms),
        move |item, _| {
            let (muted, bad) = (muted, bad);
            view()
                .w_full()
                .flex_row()
                .gap(px(6.0))
                .items_center()
                .child(
                    view()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded(px(2.5))
                        .bg(move || agent_color(&item.get().agent)),
                )
                .child(
                    text(move || item.get().agent_name)
                        .text_size(px(11.0))
                        .text_color(muted),
                )
                .child(
                    text(move || route_via(&item.get()))
                        .text_size(px(11.0))
                        .text_color(muted),
                )
                .child(
                    text(move || hop_chain(&item.get()))
                        .text_size(px(11.0))
                        .text_color(move || {
                            let e = item.get();
                            if e.status == 0 || e.status >= 400 {
                                bad
                            } else {
                                muted
                            }
                        })
                        .truncate(),
                )
                .child(
                    text(move || format!("{}ms", item.get().ms))
                        .text_size(px(10.0))
                        .text_color(muted),
                )
        },
    ))
}

/// hub（laputa）上写什么：有组时带组 id。
fn hub_label(st: &AppState) -> String {
    match latest_event(st).and_then(|e| e.group) {
        Some(g) => format!("laputa · group/{g}"),
        None => "laputa".to_string(),
    }
}

fn routing_canvas(
    st: AppState,
    color: impl Fn() -> AdaptiveColor + Clone + 'static,
) -> impl IntoElement {
    let s_size = st.clone();
    let s_flow = st.clone();
    let s_fly = st.clone();
    let dot = st.route_t;
    canvas(move || {
        let (w, h) = s_size.route_canvas.get();
        let mut p = Painter::new();
        if w < 80.0 || h <= 0.0 {
            return p;
        }
        let a = leg_a(w, h, 0.0);
        let b = leg_b(w, h);
        // 每个 agent 一条来源线，按最近出现顺序分行。
        let events = s_fly.route_events.get();
        let mut agents: Vec<String> = Vec::new();
        for e in events.iter().rev() {
            if !agents.contains(&e.agent) {
                agents.push(e.agent.clone());
            }
            if agents.len() == 3 {
                break;
            }
        }
        if agents.is_empty() {
            agents.push(String::new());
        }
        // 窄窗口只留一条线。
        let shown = if w < 300.0 { 1 } else { agents.len() };
        let n = shown as f32;
        p = p
            .line_width(1.5)
            .line_dash(&[Points(3.0), Points(3.0)])
            .line_dash_offset(&dot.mul(6.0))
            .stroke_style_from_view(SvgPaint::CurrentColor)
            .global_alpha(0.4);
        for (i, agent) in agents.iter().take(shown).enumerate() {
            let off = (i as f32 - (n - 1.0) * 0.5) * 12.0;
            let la = leg_a(w, h, off);
            // 每条来源线用它自己的 agent 颜色。
            p = p
                .stroke_style(resolve(agent_color(agent)))
                .begin_path()
                .move_to(la.p0.0, la.p0.1)
                .bezier_curve_to(pt(la.p1), pt(la.p2), pt(la.p3))
                .stroke();
        }
        p = p.stroke_style_from_view(SvgPaint::CurrentColor);
        p = p
            .begin_path()
            .move_to(b.p0.0, b.p0.1)
            .bezier_curve_to(pt(b.p1), pt(b.p2), pt(b.p3))
            .stroke();
        if s_flow.gateway.get().enabled && crate::gateway::started() {
            // 空闲循环：比事件飞行包淡，不抢注意力。
            p = p
                .global_alpha(0.35)
                .fill_style_from_view(SvgPaint::CurrentColor)
                .stroke_style_from_view(SvgPaint::CurrentColor)
                .line_width(1.5);
            let t1 = dot.animated_node();
            let t2 = t1.add(0.5).modulo(1.0);
            // 请求：实心点，沿第一条连线飞向网关。
            let (x, y) = a.interpolated(&t1);
            p = p
                .begin_path()
                .arc(&x, &y, 2.5, 0.0, std::f32::consts::TAU)
                .fill();
            // 回答：空心环，从网关回到上游。
            let (x, y) = b.interpolated(&t2);
            p = p
                .begin_path()
                .arc(&x, &y, 3.0, 0.0, std::f32::consts::TAU)
                .stroke();
        }
        // 事件飞行包：固定 3 个槽位。
        // 0..0.45 去网关；之后看结果：成功去上游；失败从成员退回网关，
        // 改试过下一个再飞一次。
        for slot in 0..3 {
            let prog = s_fly.route_flights[slot].animated_node();
            // 包的颜色跟着它的 agent。
            let tint = resolve(agent_color(&s_fly.flight_agent(slot)));
            let lane = leg_a(
                w,
                h,
                if w < 300.0 {
                    0.0
                } else {
                    s_fly.flight_offset(slot)
                },
            );
            p = p
                .fill_style(tint)
                .stroke_style(tint)
                .line_width(1.5);

            // 出站：agent → 网关。
            let out_p = prog.interpolate(&[0.0, 0.45], &[0.0, 1.0]);
            let out_a = prog.interpolate(&[0.0, 0.05, 0.4, 0.45], &[0.0, 1.0, 1.0, 0.0]);
            let (x, y) = lane.interpolated(&out_p);
            p = p
                .global_alpha(&out_a)
                .begin_path()
                .arc(&x, &y, 2.5, 0.0, std::f32::consts::TAU)
                .fill();

            if s_fly.flight_failed(slot) {
                // 失败：成员 → 网关（空心环）。
                let back = prog.interpolate(&[0.45, 0.7], &[1.0, 0.0]);
                let back_a = prog.interpolate(&[0.45, 0.5, 0.65, 0.7], &[0.0, 1.0, 1.0, 0.0]);
                let (x, y) = b.interpolated(&back);
                p = p
                    .global_alpha(&back_a)
                    .begin_path()
                    .arc(&x, &y, 3.0, 0.0, std::f32::consts::TAU)
                    .stroke();
                if s_fly.flight_retried(slot) {
                    // 改试下一个：网关 → 下一跳。
                    let again = prog.interpolate(&[0.7, 0.95], &[0.0, 1.0]);
                    let again_a = prog.interpolate(&[0.7, 0.75, 0.9, 0.95], &[0.0, 1.0, 1.0, 0.0]);
                    let (x, y) = b.interpolated(&again);
                    p = p
                        .global_alpha(&again_a)
                        .begin_path()
                        .arc(&x, &y, 2.5, 0.0, std::f32::consts::TAU)
                        .fill();
                }
            } else {
                // 成功：网关 → 上游（实心点）。
                let fwd = prog.interpolate(&[0.45, 0.95], &[0.0, 1.0]);
                let fwd_a = prog.interpolate(&[0.45, 0.5, 0.9, 0.95], &[0.0, 1.0, 1.0, 0.0]);
                let (x, y) = b.interpolated(&fwd);
                p = p
                    .global_alpha(&fwd_a)
                    .begin_path()
                    .arc(&x, &y, 3.0, 0.0, std::f32::consts::TAU)
                    .fill();
            }
            p = p
                .fill_style_from_view(SvgPaint::CurrentColor)
                .stroke_style_from_view(SvgPaint::CurrentColor);
        }
        // hub 收到新请求时的一圈脉冲。
        let pulse = s_fly.route_pulse.animated_node();
        let pulse_alpha = pulse.mul(-1.0).add(1.0);
        let pulse_r = pulse.mul(12.0).add(10.0);
        p = p
            .global_alpha(&pulse_alpha)
            .begin_path()
            .arc(
                w * 0.5,
                h * 0.5,
                &pulse_r,
                0.0,
                std::f32::consts::TAU,
            )
            .stroke();
        p
    })
    .w_full()
    .h(px(56.0))
    .text_color(color)
    .on_layout(move |b: &Bounds<Points>| {
        s_size.route_canvas.set((b.size.width.0, b.size.height.0))
    })
}

/// 当前明暗下的具体颜色（画布要显式颜色才能按 agent 上色）。
fn resolve(c: AdaptiveColor) -> nsh_core::Color {
    nsh_core::Color::from(if nsh_core::element::dark() {
        c.dark
    } else {
        c.light
    })
}

/// `(x, y)` 作为画布参数点。
fn pt(p: (f32, f32)) -> Point<CanvasArg> {
    Point {
        x: p.0.into(),
        y: p.1.into(),
    }
}

// ------------------------------------------------------------ 最近日志

fn recent_logs(st: AppState) -> View {
    let s = st.clone();
    let muted = theme().muted_foreground;
    view()
        .w_full()
        .gap(px(6.0))
        .child(w::section("最近日志"))
        .child(
            w::panel()
                .p(px(10.0))
                .gap(px(3.0))
                .child(each(
                    move || {
                        let mut v = s.logs.get();
                        v.reverse();
                        v.truncate(4);
                        v
                    },
                    |l: &LogLine| format!("{}-{}", l.ts, l.text),
                    move |item, _| {
                        text(item.get().format())
                            .text_size(px(11.0))
                            .text_color(muted)
                    },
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
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_hits_its_ends() {
        let (p0, p1, p2, p3) = ((0.0, 0.0), (10.0, 20.0), (30.0, 20.0), (40.0, 0.0));
        assert_eq!(cubic(p0, p1, p2, p3, 0.0), p0);
        assert_eq!(cubic(p0, p1, p2, p3, 1.0), p3);
    }

    fn ev(agent: &str, name: &str, model: &str, seq: u64) -> crate::gateway::server::RouteEvent {
        crate::gateway::server::RouteEvent {
            seq,
            ts_ms: seq,
            agent: agent.into(),
            agent_name: name.into(),
            session: "s".into(),
            asked: "group/g".into(),
            group: Some("g".into()),
            routing: Some("按顺序".into()),
            members: vec![model.into()],
            tries: Vec::new(),
            final_model: model.into(),
            status: 200,
            ms: 1,
        }
    }

    #[test]
    fn member_states_mark_tried_and_final() {
        let mut e = ev("pi", "Pi", "m2", 1);
        e.members = vec!["m1".into(), "m2".into(), "m3".into()];
        e.tries = vec![
            crate::gateway::server::RouteTry {
                member: "m1".into(),
                status: 429,
                ms: 3,
                error: "rate limited".into(),
            },
            crate::gateway::server::RouteTry {
                member: "m2".into(),
                status: 200,
                ms: 5,
                error: String::new(),
            },
        ];
        let got = member_states(&e);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].state, TryState::Failed);
        assert_eq!(got[0].note, "429");
        assert!(got[1].final_model);
        assert_eq!(got[1].state, TryState::Answered);
        assert_eq!(got[2].state, TryState::Untried);
        assert_eq!(got[2].note, "–");
    }

    #[test]
    fn hop_chain_lists_every_try_with_its_status() {
        let mut e = ev("pi", "Pi", "m2", 1);
        e.tries = vec![
            crate::gateway::server::RouteTry {
                member: "m1".into(),
                status: 429,
                ms: 3,
                error: String::new(),
            },
            crate::gateway::server::RouteTry {
                member: "m2".into(),
                status: 200,
                ms: 5,
                error: String::new(),
            },
        ];
        assert_eq!(hop_chain(&e), "m1 429 → m2 200");
        // 没记录的请求只显示最终模型
        e.tries.clear();
        assert_eq!(hop_chain(&e), "m2");
    }

    #[test]
    fn route_via_carries_the_group_and_its_routing() {
        let e = ev("pi", "Pi", "m", 1);
        assert_eq!(route_via(&e), "group/g · 按顺序");
        let mut direct = e.clone();
        direct.group = None;
        direct.routing = None;
        direct.asked = "deepseek-v4.1-flash".into();
        assert_eq!(route_via(&direct), "deepseek-v4.1-flash");
    }

    #[test]
    fn agents_are_deduped_newest_first_and_capped() {
        let events = vec![
            ev("pi", "Pi", "a", 1),
            ev("opencode", "OpenCode", "b", 2),
            ev("pi", "Pi", "c", 3),
            ev("cursor", "Cursor", "d", 4),
            ev("claude", "Claude Code", "e", 5),
        ];
        let got = collect_agents(&events);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].id, "claude");
        assert_eq!(got[1].id, "cursor");
        assert_eq!(got[2].id, "pi");
        assert_eq!(got[2].model, "c", "pi 的最近一条模型");
    }

    #[test]
    fn no_events_shows_placeholder() {
        let got = collect_agents(&[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "agent");
        assert_eq!(got[0].model, "暂无请求");
    }

    #[test]
    fn agent_lanes_stay_inside_the_canvas() {
        let (w, h) = (380.0, 56.0);
        for off in [-12.0, 0.0, 12.0] {
            let leg = leg_a(w, h, off);
            for i in 0..=20 {
                let (x, y) = leg.point(i as f32 / 20.0);
                assert!(x >= 0.0 && x <= w, "x={x}");
                assert!(y >= 0.0 && y <= h, "off={off} y={y}");
            }
        }
    }

    #[test]
    fn legs_stay_inside_the_canvas() {
        let (w, h) = (380.0, 44.0);
        for leg in legs(w, h) {
            for i in 0..=20 {
                let (x, y) = leg.point(i as f32 / 20.0);
                assert!(x >= 0.0 && x <= w, "x={x}");
                assert!(y >= 0.0 && y <= h, "y={y}");
            }
        }
    }
}
