//! 通用小部件：卡片、段标题、徽章、按钮。
//!
//! 全部走 `theme()` 语义色，暗色跟随系统自动生效。

use nsh_base::theme;
use nsh_core::prelude::*;

/// 圆角（用主题的 `radius`）。
pub fn radius() -> Points {
    theme().radius
}

/// 一张卡片：card 底色 + 细边框 + 圆角 + 内边距。
pub fn card() -> View {
    let t = theme();
    view()
        .w_full()
        .p(px(14.0))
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

/// 分区标题。
pub fn section(title: impl IntoReactive<SharedString>) -> Text {
    let t = theme();
    text(title)
        .text_size(px(13.0))
        .text_color(t.muted_foreground)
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

/// 一枚小徽章。
pub fn badge(label: impl IntoReactive<SharedString>, color: AdaptiveColor) -> View {
    view()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(color)
        .child(
            text(label)
                .text_size(px(11.0))
                .text_color(theme().background),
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

/// 分隔线。
pub fn divider() -> View {
    view().w_full().h(px(1.0)).bg(theme().border)
}

/// 主按钮（实心）。
pub fn primary_button(label: impl IntoReactive<SharedString>) -> nsh_base::ButtonElement {
    let t = theme();
    nsh_base::button()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(t.radius)
        .bg(t.primary)
        .child(
            text(label)
                .text_size(px(13.0))
                .text_color(t.primary_foreground),
        )
}

/// 次按钮（描边）。
pub fn ghost_button(label: impl IntoReactive<SharedString>) -> nsh_base::ButtonElement {
    let t = theme();
    nsh_base::button()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(t.radius)
        .border_1()
        .border_color(t.border)
        .child(text(label).text_size(px(13.0)))
}

/// 一个开关（自绘：`nsh/base` 的 `Switch` 没有自己的外观，
/// 需要额外写一套 track/thumb 样式，这里直接做一个药丸按钮）。
pub fn switch_pill(
    checked: impl Fn() -> bool + Clone + 'static,
    on_toggle: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let t = theme();
    let (primary, border, bg) = (t.primary, t.border, t.background);
    let on_bg = checked.clone();
    let on_pad = checked.clone();
    let on_knob = checked.clone();
    nsh_base::button()
        .w(px(40.0))
        .h(px(22.0))
        .py(px(3.0))
        .rounded_full()
        .pl(move || if on_pad() { px(21.0) } else { px(3.0) })
        .bg(move || if on_bg() { primary } else { border })
        .child(
            view()
                .w(px(16.0))
                .h(px(16.0))
                .rounded_full()
                .bg(move || if on_knob() { bg } else { theme().card }),
        )
        .on_press(move || on_toggle())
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
