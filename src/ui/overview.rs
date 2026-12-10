//! 概览页：路由动画、当前生效、快捷动作、最近日志。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use nsh_base::theme;
use nsh_core::canvas::{CanvasGradient, LineCap};
use nsh_core::element::CanvasArg;
use nsh_core::prelude::*;
use nsh_core::{Color, SvgPaint};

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
                .child(usage_card(st.clone()))
                .child(metrics_card(st.clone()))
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
    /// 曲线采样数：位置与切线角共用，保证光斑朝向和轨迹对齐。
    const SAMPLES: usize = 24;

    fn ts() -> Vec<f32> {
        (0..=Self::SAMPLES)
            .map(|i| i as f32 / Self::SAMPLES as f32)
            .collect()
    }

    /// 曲线上 `t`（0..1）处的点。
    fn point(&self, t: f32) -> (f32, f32) {
        cubic(self.p0, self.p1, self.p2, self.p3, t.clamp(0.0, 1.0))
    }

    /// 按 `node`（0..1）在曲线上插值出的 x、y（原生动画节点，不逐帧重算）。
    fn interpolated(&self, node: &AnimatedNode) -> (AnimatedNode, AnimatedNode) {
        let ts = Self::ts();
        let pts: Vec<(f32, f32)> = ts.iter().map(|t| self.point(*t)).collect();
        let xs: Vec<f32> = pts.iter().map(|p| p.0).collect();
        let ys: Vec<f32> = pts.iter().map(|p| p.1).collect();
        (node.interpolate(&ts, &xs), node.interpolate(&ts, &ys))
    }

    /// 曲线上 `t` 处的切线向量（三次贝塞尔的导数）。
    fn tangent(&self, t: f32) -> (f32, f32) {
        let u = 1.0 - t;
        (
            3.0 * u * u * (self.p1.0 - self.p0.0)
                + 6.0 * u * t * (self.p2.0 - self.p1.0)
                + 3.0 * t * t * (self.p3.0 - self.p2.0),
            3.0 * u * u * (self.p1.1 - self.p0.1)
                + 6.0 * u * t * (self.p2.1 - self.p1.1)
                + 3.0 * t * t * (self.p3.1 - self.p2.1),
        )
    }

    /// 切线方向角（弧度）：导数的 `atan2`，交给 nsh 原生插值，
    /// 画布只需 `rotate`，不用逐帧算三角函数。
    fn angle_interpolated(&self, node: &AnimatedNode) -> AnimatedNode {
        let ts = Self::ts();
        let angles: Vec<f32> = ts
            .iter()
            .map(|t| {
                let (dx, dy) = self.tangent(*t);
                dy.atan2(dx)
            })
            .collect();
        node.interpolate(&ts, &angles)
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
    let s_fly = st.clone();
    let s_color = color.clone();
    let dot = st.route_t;
    canvas(move || {
        let (w, h) = s_size.route_canvas.get();
        let mut p = Painter::new();
        if w < 80.0 || h <= 0.0 {
            return p;
        }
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

        // 静态底轨：细、淡、不流动。动的是包，不是轨道。
        p = p
            .line_width(1.0)
            .line_dash(&[Points(2.0), Points(4.0)])
            .global_alpha(0.18);
        for (i, agent) in agents.iter().take(shown).enumerate() {
            let off = (i as f32 - (n - 1.0) * 0.5) * 12.0;
            let la = leg_a(w, h, off);
            p = p
                .stroke_style(resolve(agent_color(agent)))
                .begin_path()
                .move_to(la.p0.0, la.p0.1)
                .bezier_curve_to(pt(la.p1), pt(la.p2), pt(la.p3))
                .stroke();
        }
        p = p
            .stroke_style_from_view(SvgPaint::CurrentColor)
            .global_alpha(0.24);
        p = p
            .begin_path()
            .move_to(b.p0.0, b.p0.1)
            .bezier_curve_to(pt(b.p1), pt(b.p2), pt(b.p3))
            .stroke();

        // hub 呼吸光晕：常驻但很淡；有包在飞时进一步压低，真事件优先。
        let running = s_fly.gateway.get().enabled && crate::gateway::started();
        let mut quiet = s_fly.route_flights[0].animated_node().mul(0.0).add(1.0);
        for slot in 0..s_fly.route_flights.len() {
            let prog = s_fly.route_flights[slot].animated_node();
            let busy = prog.interpolate(&[0.0, 0.03, 0.97, 1.0], &[0.0, 1.0, 1.0, 0.0]);
            quiet = quiet.mul(&busy.mul(-1.0).add(1.0));
        }
        let breathe = if running {
            dot.interpolate(&[0.0, 0.5, 1.0], &[0.0, 1.0, 0.0])
                .mul(&quiet)
        } else {
            dot.mul(0.0).add(0.35)
        };
        let (cx, cy) = (w * 0.5, h * 0.5);
        let hub: Hsla = resolve(s_color()).into();
        let halo = CanvasGradient::radial(
            point(px(cx), px(cy)),
            px(0.0),
            point(px(cx), px(cy)),
            px(24.0),
        )
        .add_color_stop(percentage(0.0), hub.alpha(0.20))
        .add_color_stop(percentage(1.0), hub.alpha(0.0));
        p = p
            .fill_style(halo)
            .global_alpha(&breathe)
            .begin_path()
            .arc(cx, cy, 24.0, 0.0, std::f32::consts::TAU)
            .fill();
        p = p
            .fill_style_from_view(SvgPaint::CurrentColor)
            .global_alpha(1.0);

        // 事件飞行包：固定 3 个槽位。流光拖尾 + 沿切线拉长的流星头；相位保持不变：
        // 0..0.45 去网关，之后成功去上游、失败退回成员侧再重试。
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

            // 出站：agent → 网关。
            let out_p = prog.interpolate(&[0.0, 0.45], &[0.0, 1.0]);
            let out_env = prog.interpolate(&[0.0, 0.05, 0.4, 0.45], &[0.0, 1.0, 1.0, 0.0]);
            let (x, y) = lane.interpolated(&out_p);
            let angle = lane.angle_interpolated(&out_p);
            p = trail(p, &lane, &out_p, tint, &out_env);
            p = comet(p, &x, &y, &angle, 3.4, tint, &out_env);

            if s_fly.flight_failed(slot) {
                // 失败：成员 → 网关（空心环，用 destructive 区分）。
                let back = prog.interpolate(&[0.45, 0.7], &[1.0, 0.0]);
                let back_env = prog.interpolate(&[0.45, 0.5, 0.65, 0.7], &[0.0, 1.0, 1.0, 0.0]);
                let (x, y) = b.interpolated(&back);
                p = ring(p, &x, &y, 3.2, resolve(theme().destructive), &back_env);
                if s_fly.flight_retried(slot) {
                    // 改试下一个：网关 → 下一跳。
                    let again = prog.interpolate(&[0.7, 0.95], &[0.0, 1.0]);
                    let again_env =
                        prog.interpolate(&[0.7, 0.75, 0.9, 0.95], &[0.0, 1.0, 1.0, 0.0]);
                    let (x, y) = b.interpolated(&again);
                    let angle = b.angle_interpolated(&again);
                    p = trail(p, &b, &again, tint, &again_env);
                    p = comet(p, &x, &y, &angle, 2.8, tint, &again_env);
                }
            } else {
                // 成功：网关 → 上游（流星 + 拖尾）。
                let fwd = prog.interpolate(&[0.45, 0.95], &[0.0, 1.0]);
                let fwd_env = prog.interpolate(&[0.45, 0.5, 0.9, 0.95], &[0.0, 1.0, 1.0, 0.0]);
                let (x, y) = b.interpolated(&fwd);
                let angle = b.angle_interpolated(&fwd);
                p = trail(p, &b, &fwd, tint, &fwd_env);
                p = comet(p, &x, &y, &angle, 3.4, tint, &fwd_env);
            }
            p = p
                .fill_style_from_view(SvgPaint::CurrentColor)
                .stroke_style_from_view(SvgPaint::CurrentColor)
                .global_alpha(1.0);
        }

        // hub 收到新请求时的一圈脉冲（比飞行包短、更淡）。
        if running {
            let pulse = s_fly.route_pulse.animated_node();
            let pulse_alpha = pulse.mul(-1.0).add(1.0).mul(0.45);
            let pulse_r = pulse.mul(12.0).add(10.0);
            p = p
                .stroke_style_from_view(SvgPaint::CurrentColor)
                .line_width(1.5)
                .global_alpha(&pulse_alpha)
                .begin_path()
                .arc(cx, cy, &pulse_r, 0.0, std::f32::consts::TAU)
                .stroke();
            p = p
                .stroke_style_from_view(SvgPaint::CurrentColor)
                .global_alpha(1.0);
        }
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

/// 拖尾占一段腿的比例，以及分段数。
const TRAIL_SPAN: f32 = 0.12;
const TRAIL_STEPS: usize = 6;

/// 沿曲线移动的流光拖尾：越靠近头部越亮，整体由 `env` 控制淡入淡出。
fn trail(
    mut p: Painter,
    leg: &Leg,
    t_head: &AnimatedNode,
    tint: Color,
    env: &AnimatedNode,
) -> Painter {
    p = p
        .stroke_style(tint)
        .line_width(2.2)
        .line_cap(LineCap::Round);
    for k in 0..TRAIL_STEPS {
        let from = (k as f32 + 1.0) / TRAIL_STEPS as f32;
        let to = k as f32 / TRAIL_STEPS as f32;
        let t0 = t_head.sub(TRAIL_SPAN * from).diff_clamp(0.0, 1.0);
        let t1 = t_head.sub(TRAIL_SPAN * to).diff_clamp(0.0, 1.0);
        let (x0, y0) = leg.interpolated(&t0);
        let (x1, y1) = leg.interpolated(&t1);
        let fade = 1.0 - to;
        p = p
            .global_alpha(&env.mul(fade * fade * 0.65))
            .begin_path()
            .move_to(&x0, &y0)
            .line_to(&x1, &y1)
            .stroke();
    }
    p
}

/// 流星头：沿切线拉长的光斑。变换用 save/restore 包住，辉光不会串到别处。
fn comet(
    mut p: Painter,
    x: &AnimatedNode,
    y: &AnimatedNode,
    angle: &AnimatedNode,
    r: f32,
    tint: Color,
    alpha: &AnimatedNode,
) -> Painter {
    p = p
        .fill_style(tint)
        .global_alpha(alpha)
        .save()
        .shadow(tint, px(5.0), point(px(0.0), px(0.0)))
        .translate(x, y)
        .rotate(angle)
        .begin_path()
        .ellipse(
            point(px(0.0), px(0.0)),
            size(px(r * 2.2), px(r * 0.7)),
            radians(0.0),
            radians(0.0),
            radians(std::f32::consts::TAU),
            false,
        )
        .fill()
        .restore();
    p
}

/// 失败回退的空心环（无朝向，不随切线旋转）。
fn ring(
    mut p: Painter,
    x: &AnimatedNode,
    y: &AnimatedNode,
    r: f32,
    tint: Color,
    alpha: &AnimatedNode,
) -> Painter {
    p = p
        .stroke_style(tint)
        .line_width(1.5)
        .global_alpha(alpha)
        .begin_path()
        .arc(x, y, r, 0.0, std::f32::consts::TAU)
        .stroke();
    p
}

// (metrics types referenced with full paths below)

// ------------------------------------------------------------ 模型用量 / TPS

fn metrics_card(st: AppState) -> View {
    let s_sum = st.clone();
    let s_chart = st.clone();
    let s_chart2 = st.clone();
    let s_table = st.clone();
    w::card()
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_between()
                .items_center()
                .child(w::section("模型用量 / TPS"))
                .child(metrics_window_switch(st.clone())),
        )
        .child(w::footnote(move || metrics_summary_line(&s_sum)))
        .child(metrics_token_chart(s_chart))
        .child(metrics_tps_chart(s_chart2))
        .child(metrics_model_table(s_table))
        .child(w::footnote("仅统计网关转发成功请求；token 以模型返回 usage 为准。"))
}

fn metrics_window_switch(st: AppState) -> View {
    let mut row = view().flex_row().gap(px(4.0));
    for win in crate::gateway::metrics::UsageWindow::ALL {
        let st = st.clone();
        let label = win.label();
        let is = {
            let st = st.clone();
            move || st.gateway_metrics_window.get() == win
        };
        row = row.child(
            w::ghost_button(label)
                .px(px(8.0))
                .py(px(4.0))
                .text_size(px(11.0))
                .text_color({
                    let is = is.clone();
                    move || if is() { theme().primary } else { theme().muted_foreground }
                })
                .on_press(move || st.gateway_metrics_window.set(win)),
        );
    }
    row
}

fn metrics_filtered(st: &AppState) -> (crate::gateway::metrics::UsageWindow, Vec<crate::gateway::metrics::UsageRecord>) {
    let window = st.gateway_metrics_window.get();
    let now = crate::log::now_ms();
    let all = st.gateway_metrics.get();
    let recs: Vec<crate::gateway::metrics::UsageRecord> = all
        .into_iter()
        .filter(|r| r.ts_ms >= crate::gateway::metrics::window_start(window, now) && r.ts_ms <= now)
        .collect();
    (window, recs)
}

fn metrics_summary_line(st: &AppState) -> String {
    let (_w, recs) = metrics_filtered(st);
    let refs: Vec<&crate::gateway::metrics::UsageRecord> = recs.iter().collect();
    let s = crate::gateway::metrics::summarize(&refs);
    let tps = s.avg_tps.map(|v| format!("{v:.1} tok/s")).unwrap_or_else(|| "-".to_string());
    let ttft = s.avg_ttft_ms.map(|v| format!("{v} ms")).unwrap_or_else(|| "-".to_string());
    format!(
        "请求 {} · 输入 {} · 输出 {} · 总计 {} · 平均 TPS {} · 平均 TTFT {}",
        s.requests,
        fmt_tokens(s.prompt_tokens),
        fmt_tokens(s.completion_tokens),
        fmt_tokens(s.total_tokens),
        tps,
        ttft
    )
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn metrics_token_chart(st: AppState) -> View {
    let s = st.clone();
    let muted = theme().muted_foreground;
    view().w_full().gap(px(4.0))
        .child(text("Token 用量（柱：输入/输出）").text_size(px(11.0)).text_color(muted))
        .child(
            canvas(move || {
                let (window, recs) = metrics_filtered(&s);
                let refs: Vec<&crate::gateway::metrics::UsageRecord> = recs.iter().collect();
                let buckets = crate::gateway::metrics::bucket_records(&refs, window, crate::log::now_ms());
                draw_token_bars(&buckets, theme().primary, theme().chart_2, theme().border)
            })
            .w_full()
            .h(px(120.0)),
        )
}

fn metrics_tps_chart(st: AppState) -> View {
    let s = st.clone();
    let muted = theme().muted_foreground;
    view().w_full().gap(px(4.0))
        .child(text("TPS（折线）").text_size(px(11.0)).text_color(muted))
        .child(
            canvas(move || {
                let (window, recs) = metrics_filtered(&s);
                let refs: Vec<&crate::gateway::metrics::UsageRecord> = recs.iter().collect();
                let buckets = crate::gateway::metrics::bucket_records(&refs, window, crate::log::now_ms());
                draw_tps_line(&buckets, theme().chart_1, theme().border)
            })
            .w_full()
            .h(px(100.0)),
        )
}

fn draw_token_bars(buckets: &[crate::gateway::metrics::Bucket], input: AdaptiveColor, output: AdaptiveColor, border: AdaptiveColor) -> Painter {
    let mut p = Painter::new();
    let w = 360.0f32; let h = 110.0f32;
    let max_v = buckets.iter().map(|b| b.prompt_tokens + b.completion_tokens).max().unwrap_or(1).max(1) as f32;
    let n = buckets.len().max(1) as f32;
    let gap = 2.0;
    let bw = ((w - 20.0) / n - gap).max(2.0);
    p = p.stroke_style(resolve(border)).line_width(1.0).global_alpha(0.5)
        .begin_path().move_to(10.0, h-10.0).line_to(w-10.0, h-10.0).stroke().global_alpha(1.0);
    for (i, b) in buckets.iter().enumerate() {
        let x = 10.0 + i as f32 * (bw + gap);
        let total = (b.prompt_tokens + b.completion_tokens) as f32;
        let ih = (b.prompt_tokens as f32 / max_v) * (h - 20.0);
        let oh = (b.completion_tokens as f32 / max_v) * (h - 20.0);
        if total <= 0.0 { continue; }
        let y0 = h - 10.0 - ih;
        p = p.fill_style(resolve(input)).begin_path()
            .move_to(x, y0).line_to(x + bw, y0).line_to(x + bw, y0 + ih).line_to(x, y0 + ih).close_path().fill();
        let y1 = y0 - oh;
        p = p.fill_style(resolve(output)).begin_path()
            .move_to(x, y1).line_to(x + bw, y1).line_to(x + bw, y1 + oh).line_to(x, y1 + oh).close_path().fill();
    }
    p
}

fn draw_tps_line(buckets: &[crate::gateway::metrics::Bucket], color: AdaptiveColor, border: AdaptiveColor) -> Painter {
    let mut p = Painter::new();
    let w = 360.0f32; let h = 90.0f32;
    let max_v = buckets.iter().filter_map(|b| b.avg_tps()).fold(0.0f64, f64::max).max(1.0) as f32;
    let n = buckets.len().max(1);
    p = p.stroke_style(resolve(border)).line_width(1.0).global_alpha(0.5)
        .begin_path().move_to(10.0, h-10.0).line_to(w-10.0, h-10.0).stroke().global_alpha(1.0);
    let mut started = false;
    p = p.stroke_style(resolve(color)).line_width(1.5).global_alpha(1.0).begin_path();
    for (i, b) in buckets.iter().enumerate() {
        let Some(v) = b.avg_tps() else { continue; };
        let x = 10.0 + (i as f32 / (n.saturating_sub(1).max(1) as f32)) * (w - 20.0);
        let y = (h - 10.0) - (v as f32 / max_v) * (h - 20.0);
        if !started { p = p.move_to(x, y); started = true; } else { p = p.line_to(x, y); }
    }
    if started { p = p.stroke(); }
    p
}

fn metrics_model_table(st: AppState) -> View {
    let s = st.clone();
    let muted = theme().muted_foreground;
    view().w_full().gap(px(4.0))
        .child(text("按模型统计").text_size(px(11.0)).text_color(muted))
        .child(each(
            move || {
                let (_w, recs) = metrics_filtered(&s);
                let refs: Vec<&crate::gateway::metrics::UsageRecord> = recs.iter().collect();
                let mut rows = crate::gateway::metrics::aggregate_by_model(&refs);
                rows.truncate(8);
                rows
            },
            |m: &crate::gateway::metrics::ModelStats| m.model.clone(),
            move |item, _| model_stat_row(item.get()),
        ))
}

fn model_stat_row(m: crate::gateway::metrics::ModelStats) -> View {
    let muted = theme().muted_foreground;
    let fg = theme().foreground;
    let tps = m.avg_tps.map(|v| format!("{v:.1} tok/s")).unwrap_or_else(|| "-".into());
    let ttft = m.avg_ttft_ms.map(|v| format!("{v}ms")).unwrap_or_else(|| "-".into());
    view().w_full().py(px(4.0)).gap(px(2.0))
        .child(
            view().w_full().flex_row().justify_between().items_center()
                .child(text(m.model.clone()).text_size(px(12.0)).text_color(fg).truncate())
                .child(text(format!("{} 次 · {tps}", m.requests)).text_size(px(10.0)).text_color(muted))
        )
        .child(
            w::footnote(format!(
                "入 {} / 出 {} / 总 {} · TTFT {}",
                fmt_tokens(m.prompt_tokens), fmt_tokens(m.completion_tokens), fmt_tokens(m.total_tokens), ttft
            ))
        )
}

// ------------------------------------------------------------ Go 额度

fn usage_card(st: AppState) -> View {
    let s_title = st.clone();
    let s_btn = st.clone();
    let s_empty = st.clone();
    let s_loading = st.clone();
    let s_err = st.clone();
    let s_data = st.clone();
    let s_meters = st.clone();
    w::card()
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_between()
                .items_center()
                .child(w::section("Go 额度"))
                .child(
                    view()
                        .flex_row()
                        .gap(px(8.0))
                        .items_center()
                        .child(w::footnote(move || usage_status_line(&s_title)))
                        .child(
                            w::ghost_button("刷新")
                                .px(px(8.0))
                                .py(px(4.0))
                                .text_size(px(11.0))
                                .on_press(move || s_btn.refresh_gateway_usage(true)),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .gap(px(8.0))
                .child(when(
                    move || s_empty.gateway.get().upstream_key.trim().is_empty(),
                    move || w::footnote("未配置上游 key（网关设置里填写后可查询）"),
                ))
                .child(when(
                    move || {
                        !s_loading.gateway.get().upstream_key.trim().is_empty()
                            && s_loading.gateway_usage.get().is_none()
                            && s_loading.gateway_usage_loading.get()
                    },
                    move || w::footnote("正在查询额度..."),
                ))
                .child(when(
                    move || {
                        !s_err.gateway.get().upstream_key.trim().is_empty()
                            && s_err.gateway_usage.get().is_none()
                            && !s_err.gateway_usage_loading.get()
                    },
                    move || {
                        let s = s_err.clone();
                        w::footnote(move || {
                            s.gateway_usage_error
                                .get()
                                .unwrap_or_else(|| "暂无额度数据".to_string())
                        })
                    },
                ))
                .child(when(
                    move || s_data.gateway_usage.get().is_some(),
                    move || usage_meters(s_meters.clone()),
                )),
        )
}

fn usage_status_line(st: &AppState) -> String {
    if st.gateway_usage_loading.get() {
        return "刷新中".to_string();
    }
    if let Some(err) = st.gateway_usage_error.get() {
        let short = if err.chars().count() > 28 {
            let mut s: String = err.chars().take(28).collect();
            s.push('…');
            s
        } else {
            err
        };
        return format!("失败：{short}");
    }
    if let Some(u) = st.gateway_usage.get() {
        return format!("更新于 {}", fmt_age(u.fetched_at_ms));
    }
    String::new()
}

fn usage_meters(st: AppState) -> View {
    let s1 = st.clone();
    let s2 = st.clone();
    let s3 = st.clone();
    view()
        .w_full()
        .gap(px(8.0))
        .child(usage_meter_row("5 小时", move || {
            s1.gateway_usage.get().map(|u| u.rolling)
        }))
        .child(usage_meter_row("本周", move || {
            s2.gateway_usage.get().map(|u| u.weekly)
        }))
        .child(usage_meter_row("本月", move || {
            s3.gateway_usage.get().map(|u| u.monthly)
        }))
        .child({
            let s = st.clone();
            let muted = theme().muted_foreground;
            w::footnote(move || {
                s.gateway_usage_error
                    .get()
                    .map(|e| format!("上次刷新失败：{e}"))
                    .unwrap_or_default()
            })
            .text_color(muted)
        })
}

fn usage_meter_row(
    label: &'static str,
    meter: impl Fn() -> Option<crate::gateway::usage::UsageMeter> + Clone + 'static,
) -> View {
    let t = theme();
    let muted = t.muted_foreground;
    let fg = t.foreground;
    let border = t.border;
    let m1 = meter.clone();
    let m2 = meter.clone();
    let m3 = meter.clone();
    let m4 = meter.clone();
    view()
        .w_full()
        .gap(px(4.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_between()
                .items_center()
                .child(text(label).text_size(px(12.0)).text_color(fg))
                .child(
                    text(move || {
                        m1().map(|m| {
                            let status = if m.is_rate_limited() { " · 已限额" } else { "" };
                            format!("{}%{status}", m.percent)
                        })
                        .unwrap_or_else(|| "--".to_string())
                    })
                    .text_size(px(11.0))
                    .text_color(move || {
                        match m2() {
                            Some(m) if m.is_rate_limited() || m.percent >= 90 => w::danger(),
                            Some(m) if m.percent >= 70 => w::warning(),
                            _ => muted,
                        }
                    }),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(border)
                .overflow_hidden()
                .child(
                    view()
                        .h_full()
                        .rounded(px(3.0))
                        .bg(move || match m3() {
                            Some(m) if m.is_rate_limited() || m.percent >= 90 => w::danger(),
                            Some(m) if m.percent >= 70 => w::warning(),
                            _ => w::success(),
                        })
                        .w(move || {
                            let pct = m4().map(|m| m.percent).unwrap_or(0) as f32;
                            // 以 320px 为基准宽度渲染条形；容器会裁剪。
                            px((320.0 * (pct / 100.0)).max(0.0))
                        }),
                ),
        )
        .child(
            text(move || {
                meter()
                    .map(|m| format!("重置：{}", fmt_reset_at(&m.resets_at)))
                    .unwrap_or_default()
            })
            .text_size(px(10.0))
            .text_color(muted),
        )
}

fn fmt_age(ts_ms: u64) -> String {
    let now = crate::log::now_ms();
    let secs = now.saturating_sub(ts_ms) / 1000;
    if secs < 5 {
        "刚刚".to_string()
    } else if secs < 60 {
        format!("{secs} 秒前")
    } else if secs < 3600 {
        format!("{} 分钟前", secs / 60)
    } else {
        format!("{} 小时前", secs / 3600)
    }
}

/// 把 ISO8601 重置时间格式化为本地可读文本；失败则原样/占位。
fn fmt_reset_at(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return "未知".to_string();
    }
    // 解析 RFC3339/ISO8601（UTC）
    let Some(ts_ms) = parse_iso8601_ms(raw) else {
        return raw.to_string();
    };
    let now = crate::log::now_ms();
    let diff = ts_ms as i64 - now as i64;
    let abs = diff.unsigned_abs();
    let rel = if abs < 60_000 {
        "即将重置".to_string()
    } else if abs < 3_600_000 {
        format!("{} 分钟后", abs / 60_000)
    } else if abs < 86_400_000 {
        let h = abs / 3_600_000;
        let m = (abs % 3_600_000) / 60_000;
        if m == 0 { format!("{h} 小时后") } else { format!("{h} 小时 {m} 分钟后") }
    } else {
        let d = abs / 86_400_000;
        let h = (abs % 86_400_000) / 3_600_000;
        if h == 0 { format!("{d} 天后") } else { format!("{d} 天 {h} 小时后") }
    };
    if diff < 0 {
        format!("{rel}（已过期）")
    } else {
        // 同时给出本地时间
        if let Some(local) = fmt_local_hm(ts_ms) {
            format!("{local}（{rel}）")
        } else {
            rel
        }
    }
}

fn parse_iso8601_ms(s: &str) -> Option<u64> {
    // 支持 2026-11-21T15:00:00.000Z / +00:00 / 无毫秒
    let s = s.trim();
    let (date, time_tz) = s.split_once('T')?;
    let mut dp = date.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let mo: i64 = dp.next()?.parse().ok()?;
    let d: i64 = dp.next()?.parse().ok()?;
    if dp.next().is_some() { return None; }

    let (time_part, tz_part) = if let Some(t) = time_tz.strip_suffix('Z') {
        (t, 0i64)
    } else if let Some(pos) = time_tz.rfind('+') {
        (&time_tz[..pos], parse_tz_offset(&time_tz[pos..])?)
    } else if let Some(pos) = time_tz.rfind('-') {
        // 时间里的 - 也可能出现，只有 HH:MM:SS 后面的才是时区
        if pos > 7 {
            (&time_tz[..pos], parse_tz_offset(&time_tz[pos..])?)
        } else {
            (time_tz, 0)
        }
    } else {
        (time_tz, 0)
    };
    let time_part = time_part.split('.').next().unwrap_or(time_part);
    let mut tp = time_part.split(':');
    let h: i64 = tp.next()?.parse().ok()?;
    let mi: i64 = tp.next()?.parse().ok()?;
    let sec: i64 = tp.next().unwrap_or("0").parse().ok()?;
    if tp.next().is_some() { return None; }

    let days = days_from_civil(y, mo, d)?;
    let utc_secs = days * 86_400 + h * 3_600 + mi * 60 + sec - tz_part;
    if utc_secs < 0 { return None; }
    Some((utc_secs as u64) * 1000)
}

fn parse_tz_offset(s: &str) -> Option<i64> {
    let sign = if s.starts_with('-') { -1i64 } else { 1i64 };
    let s = s.trim_start_matches(['+', '-']);
    let mut p = s.split(':');
    let h: i64 = p.next()?.parse().ok()?;
    let m: i64 = p.next().unwrap_or("0").parse().ok()?;
    Some(sign * (h * 3600 + m * 60))
}

fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) { return None; }
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

fn fmt_local_hm(_ts_ms: u64) -> Option<String> {
    None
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

    #[test]
    fn tangents_point_forward_without_flipping() {
        // 流星沿切线旋转：两条腿的 dx 必须始终为正，否则角度插值会跨 ±π 翻转。
        for leg in legs(600.0, 56.0) {
            for i in 0..=Leg::SAMPLES {
                let (dx, dy) = leg.tangent(i as f32 / Leg::SAMPLES as f32);
                assert!(
                    dx > 0.0 && dy.is_finite(),
                    "tangent went backwards: {dx}, {dy}"
                );
                assert!(dy.atan2(dx).abs() < std::f32::consts::FRAC_PI_2);
            }
        }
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
