//! 概览页：路由动画、当前生效、快捷动作、最近日志。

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
                .child(super::status::action_row(st.clone()))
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

/// 两条连线：agent → 网关、网关 → 上游。上拱、下拱各一条。
fn legs(w: f32, h: f32) -> [Leg; 2] {
    let y = h * 0.5;
    let bow = (h * 0.45).max(10.0);
    [
        Leg {
            p0: (36.0, y),
            p1: (w * 0.24, y - bow),
            p2: (w * 0.32, y - bow),
            p3: (w * 0.5 - 24.0, y),
        },
        Leg {
            p0: (w * 0.5 + 24.0, y),
            p1: (w * 0.68, y + bow),
            p2: (w * 0.76, y + bow),
            p3: (w - 42.0, y),
        },
    ]
}

fn routing_card(st: AppState) -> View {
    let t = theme();
    let (primary, border, fg) = (t.primary, t.border, t.foreground);
    let s_flow = st.clone();
    let status = {
        let s = st.clone();
        move || {
            if s.gateway.get().enabled && crate::gateway::started() {
                format!("{} · 运行中", s.gateway.get().listen)
            } else {
                format!("{} · 未运行", s.gateway.get().listen)
            }
        }
    };
    let color = move || {
        if s_flow.gateway.get().enabled && crate::gateway::started() {
            primary
        } else {
            border
        }
    };
    w::card()
        .child(w::section("路由"))
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_between()
                .child(label("agent"))
                .child(label("laputa").text_color(fg))
                .child(label("OpenCode Go")),
        )
        .child(routing_canvas(st, color))
        .child(w::footnote(status))
}

fn label(label: &'static str) -> Text {
    text(label).text_size(px(11.0))
}

fn routing_canvas(
    st: AppState,
    color: impl Fn() -> AdaptiveColor + Clone + 'static,
) -> impl IntoElement {
    let s_size = st.clone();
    let s_flow = st.clone();
    let dot = st.route_t;
    canvas(move || {
        let (w, h) = s_size.route_canvas.get();
        let mut p = Painter::new();
        if w < 80.0 || h <= 0.0 {
            return p;
        }
        let [a, b] = legs(w, h);
        p = p
            .line_width(1.5)
            .line_dash(&[Points(3.0), Points(3.0)])
            .line_dash_offset(&dot.mul(6.0))
            .stroke_style_from_view(SvgPaint::CurrentColor)
            .global_alpha(0.4)
            .begin_path()
            .move_to(a.p0.0, a.p0.1)
            .bezier_curve_to(pt(a.p1), pt(a.p2), pt(a.p3))
            .stroke()
            .begin_path()
            .move_to(b.p0.0, b.p0.1)
            .bezier_curve_to(pt(b.p1), pt(b.p2), pt(b.p3))
            .stroke();
        if s_flow.gateway.get().enabled && crate::gateway::started() {
            p = p.global_alpha(1.0).fill_style_from_view(SvgPaint::CurrentColor);
            let t1 = dot.animated_node();
            let t2 = t1.add(0.5).modulo(1.0);
            for (leg, node) in [(a, t1), (b, t2)] {
                let (x, y) = leg.interpolated(&node);
                p = p
                    .begin_path()
                    .arc(&x, &y, 2.5, 0.0, std::f32::consts::TAU)
                    .fill();
            }
        }
        p
    })
    .w_full()
    .h(px(44.0))
    .text_color(color)
    .on_layout(move |b: &Bounds<Points>| {
        s_size.route_canvas.set((b.size.width.0, b.size.height.0))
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
