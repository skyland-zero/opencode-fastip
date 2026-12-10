//! 通用小部件：卡片、段标题、徽章、按钮。
//!
//! 全部走 `theme()` 语义色，暗色跟随系统自动生效。几何尺寸按 Fluent 2 的
//! 控件规范：控件高 32、圆角 4；卡片圆角 8、内边距 16。

use nsh_base::theme;
use nsh_core::element::StyleRefinement;
use nsh_core::prelude::*;

/// 圆角（用主题的 `radius`，即 Fluent 的卡片圆角 8）。
pub fn radius() -> Points {
    theme().radius
}

/// Fluent 的控件圆角（按钮、输入框、徽章、导航项）。
pub fn control_radius() -> Points {
    px(super::theme::RADIUS_CONTROL)
}

/// 一张卡片：card 底色 + 细边框 + 圆角 + 内边距。
pub fn card() -> View {
    let t = theme();
    view()
        .w_full()
        .p(px(16.0))
        .gap(px(8.0))
        .bg(t.card)
        .rounded(t.radius)
        .border_1()
        .border_color(t.border)
}

/// 不带内边距的卡片（给表格行用）。
pub fn panel() -> View {
    let t = theme();
    view()
        .w_full()
        .bg(t.card)
        .rounded(t.radius)
        .border_1()
        .border_color(t.border)
        .overflow_hidden()
}

/// 分区标题（Fluent 的 section header：14px semibold，主文字色）。
pub fn section(title: impl IntoReactive<SharedString>) -> Text {
    let t = theme();
    text(title)
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.foreground)
}

/// 次要文字。
pub fn muted(content: impl IntoReactive<SharedString>) -> Text {
    let t = theme();
    text(content).text_size(px(13.0)).text_color(t.muted_foreground)
}

/// 12px 脚注。
pub fn footnote(content: impl IntoReactive<SharedString>) -> Text {
    let t = theme();
    text(content).text_size(px(12.0)).text_color(t.muted_foreground)
}

/// 等宽文字（IP、日志）。
pub fn mono(content: impl IntoReactive<SharedString>, size: f32) -> Text {
    let t = theme();
    text(content).text_size(px(size)).font_family(
        t.font_mono
            .clone()
            .unwrap_or_else(|| SharedString::from("Consolas")),
    )
}

/// 一枚小徽章（Fluent Badge：12px）。
pub fn badge(label: impl IntoReactive<SharedString>, color: AdaptiveColor) -> View {
    view()
        .px(px(6.0))
        .py(px(2.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(control_radius())
        .bg(color)
        .child(
            text(label)
                .text_size(px(12.0))
                .text_color(theme().primary_foreground),
        )
}

/// 成功色（主题里的青绿）。
pub fn success() -> AdaptiveColor {
    theme().chart_2
}

/// 警告色（主题里的琥珀）。
pub fn warning() -> AdaptiveColor {
    theme().chart_4
}

/// 危险色。
pub fn danger() -> AdaptiveColor {
    theme().destructive
}

/// 主色。
pub fn accent() -> AdaptiveColor {
    theme().primary
}

/// 弹窗底色：`card` 是给 Mica 用的半透明玻璃层，弹窗里要先垫一层
/// 不透明的背景，否则底层页面会透过来。
pub fn modal_bg() -> AdaptiveColor {
    let t = theme();
    let base = t.background.map(|c| c.alpha(1.0));
    AdaptiveColor {
        light: base.light.blend(t.card.light),
        dark: base.dark.blend(t.card.dark),
    }
}

/// 一行「标签 —— 值」。
pub fn kv(
    label: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
) -> View {
    let t = theme();
    view()
        .flex_row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(text(label).text_size(px(13.0)))
        .child(
            text(value)
                .text_size(px(13.0))
                .text_color(t.muted_foreground),
        )
}

/// 一组设置：卡片外的分组标题 + 一张行间带分隔线的卡片。
pub fn group(title: impl IntoReactive<SharedString>, rows: Vec<View>) -> View {
    let border = theme().border;
    let last = rows.len().saturating_sub(1);
    view()
        .w_full()
        .gap(px(8.0))
        .child(section(title))
        .child(
            panel().children(rows.into_iter().enumerate().map(move |(i, row)| {
                view()
                    .w_full()
                    .px(px(14.0))
                    .when(i < last, |v| v.border_b_1().border_color(border))
                    .child(row)
            })),
        )
}

/// 一行设置：左边标题与说明，右边控件。
pub fn row(
    title: impl IntoReactive<SharedString>,
    desc: impl IntoReactive<SharedString>,
    control: impl IntoElement,
) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .py(px(12.0))
        .child(
            view()
                .flex_1()
                .gap(px(2.0))
                .child(text(title).text_size(px(13.0)))
                .child(footnote(desc)),
        )
        .child(control)
}

/// 一行只有标题与控件。
pub fn row_short(title: impl IntoReactive<SharedString>, control: impl IntoElement) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .py(px(12.0))
        .child(text(title).text_size(px(13.0)))
        .child(control)
}

/// 一行只读值（标签在左、值在右）。
pub fn value_row(
    label: impl IntoReactive<SharedString>,
    value: impl IntoReactive<SharedString>,
) -> View {
    let muted = theme().muted_foreground;
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .py(px(10.0))
        .child(text(label).text_size(px(13.0)))
        .child(text(value).text_size(px(13.0)).text_color(muted))
}

/// 分隔线。
pub fn divider() -> View {
    view().w_full().h(px(1.0)).bg(theme().border)
}

/// 主按钮（Fluent Accent 样式：高 32、圆角 4）。
pub fn primary_button(label: impl IntoReactive<SharedString>) -> nsh_base::ButtonElement {
    let t = theme();
    let (hover, press) = (
        t.primary.map(|c| c.darken(0.08)),
        t.primary.map(|c| c.darken(0.16)),
    );
    nsh_base::button()
        .h(px(32.0))
        .px(px(12.0))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .rounded(control_radius())
        .bg(t.primary)
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(press))
        .focus_visible(focus_visible_ring)
        .child(
            text(label)
                .text_size(px(14.0))
                .text_color(t.primary_foreground),
        )
}

/// 次按钮（Fluent Standard 样式：填充 + 描边，高 32、圆角 4）。
pub fn ghost_button(label: impl IntoReactive<SharedString>) -> nsh_base::ButtonElement {
    let t = theme();
    let (bg, border, hover_bg, press_bg, fg) = (t.secondary, t.border, t.accent, t.muted, t.foreground);
    nsh_base::button()
        .h(px(32.0))
        .px(px(12.0))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .rounded(control_radius())
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_bg).border_color(border))
        .active(move |s| s.bg(press_bg).border_color(border))
        .focus_visible(focus_visible_ring)
        .child(text(label).text_size(px(14.0)).text_color(fg))
}

/// 无边框按钮（Fluent Subtle 样式）：平时透明，hover 才出底色。
pub fn subtle_button(label: impl IntoReactive<SharedString>) -> nsh_base::ButtonElement {
    let t = theme();
    let (hover_bg, press_bg, fg) = (t.muted, t.secondary, t.foreground);
    nsh_base::button()
        .h(px(32.0))
        .px(px(8.0))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .rounded(control_radius())
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .focus_visible(focus_visible_ring)
        .child(text(label).text_size(px(14.0)).text_color(fg))
}

/// Fluent 风格的键盘焦点视觉：1px 主文字色外描边，向外偏移 2px。
///
/// 外圈超出边界时，nsh 会自动把它画到内侧（被裁剪时 `draw_inside`），
/// 所以滚动容器里的控件也不会丢焦点。
pub fn focus_visible_ring(s: StyleRefinement) -> StyleRefinement {
    s.outline(px(1.0))
        .outline_color(theme().foreground)
        .outline_offset(px(2.0))
}

/// 一个开关（自绘：`nsh/base` 的 `Switch` 没有自己的外观，
/// 需要额外写一套 track/thumb 样式，这里直接做一个药丸按钮）。
///
/// Fluent ToggleSwitch 的规格：轨道 40×20、圆钮 12。
///
/// `animate` 决定滑块是否用弹簧滑动（仍会尊重系统的减少动效）。
pub fn switch_pill(
    checked: impl Fn() -> bool + Clone + 'static,
    animate: bool,
    on_toggle: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let t = theme();
    let (primary, border, knob_on, knob_off) =
        (t.primary, t.input, t.primary_foreground, t.foreground);
    let travel = 20.0;
    let slide = animated_value(if checked() { travel } else { 0.0 });
    let on_bg = checked.clone();
    let on_knob = checked.clone();
    let on_press = checked.clone();
    nsh_base::button()
        .w(px(40.0))
        .h(px(20.0))
        .py(px(4.0))
        .pl(px(4.0))
        .rounded_full()
        .bg(move || if on_bg() { primary } else { border })
        .focus_visible(focus_visible_ring)
        .child(
            view()
                .w(px(12.0))
                .h(px(12.0))
                .rounded_full()
                .bind_translate_x(&slide)
                .bg(move || if on_knob() { knob_on } else { knob_off }),
        )
        .on_press(move || {
            let target = if on_press() { 0.0 } else { travel };
            if animate && !reduce_motion() {
                slide.spring(target, super::motion::switch_spring());
            } else {
                slide.set(target);
            }
            on_toggle();
        })
}

/// 一个状态圆点。
pub fn dot(color: AdaptiveColor, filled: bool) -> View {
    let t = theme();
    view()
        .w(px(8.0))
        .h(px(8.0))
        .rounded_full()
        .bg(if filled { color } else { t.border })
        .border_1()
        .border_color(color)
}
