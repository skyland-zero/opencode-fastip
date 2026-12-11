//! 通用小部件：卡片、段标题、徽章、按钮。
//!
//! 全部走 `theme()` 语义色，暗色跟随系统自动生效。几何尺寸按 Fluent 2 的
//! 控件规范：控件高 32、圆角 4；卡片圆角 8、内边距 16。

use nsh_base::theme;
use nsh_core::element::{ImageSrc, LayoutCurve, LayoutTransition, StyleRefinement};
use nsh_core::prelude::*;

/// Argus 风格值选择器右侧的箭头（用 `currentColor` 跟随文字色）。
const CHEVRON_RIGHT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"##;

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

/// Argus 风格设置分组：分区标题 + 一行一张卡片（卡片间距 8）。
pub fn setting_group(title: impl IntoReactive<SharedString>, cards: Vec<View>) -> View {
    view()
        .w_full()
        .gap(px(8.0))
        .child(section(title))
        .children(cards)
}

/// 卡片左侧的图标；颜色跟随卡片文字色。
fn setting_icon(icon: &'static str) -> View {
    let t = theme();
    view()
        .w(px(20.0))
        .h(px(20.0))
        .flex_shrink_0()
        .text_color(t.foreground)
        .child(svg(ImageSrc::svg_markup(icon)).w(px(20.0)).h(px(20.0)))
}

/// 设置卡的标题与说明列。
fn setting_text(
    title: impl IntoReactive<SharedString>,
    desc: impl IntoReactive<SharedString>,
) -> View {
    let t = theme();
    view()
        .flex_1()
        .gap(px(2.0))
        .child(
            text(title)
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.foreground),
        )
        .child(footnote(desc))
}

/// Argus 风格的一张设置卡片：左侧图标 + 标题/说明 + 右侧控件。
///
/// `icon` 是一段 SVG（用 `stroke="currentColor"`），颜色跟随主题文字色。
/// 一个设置一张卡；同一个设置的多个控件放进同一个 `control` 容器。
pub fn setting_card(
    icon: &'static str,
    title: impl IntoReactive<SharedString>,
    desc: impl IntoReactive<SharedString>,
    control: impl IntoElement,
) -> View {
    let t = theme();
    view()
        .w_full()
        .min_h(px(68.0))
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(12.0))
        .bg(t.card)
        .rounded(t.radius)
        .border_1()
        .border_color(t.border)
        .child(setting_icon(icon))
        .child(setting_text(title, desc))
        .child(view().flex_shrink_0().child(control))
}

/// Argus 的状态胶囊：一个圆点 + 文字，用于 one-feature-one-card 的状态。
pub fn state_pill(
    label: impl IntoReactive<SharedString>,
    color: impl IntoReactive<AdaptiveColor>,
) -> View {
    let t = theme();
    view()
        .h(px(26.0))
        .px(px(11.0))
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .flex_shrink_0()
        .border_1()
        .border_color(t.border)
        .rounded(px(13.0))
        .bg(t.secondary)
        .child(view().w(px(8.0)).h(px(8.0)).rounded_full().bg(color))
        .child(
            text(label)
                .text_size(px(12.0))
                .text_color(t.foreground)
                .whitespace_nowrap(),
        )
}

/// Argus 的 FeatureCard：一个功能一张卡。
///
/// 上半是图标 + 标题/说明 + 状态胶囊；分隔线下面是这个功能的状态说明
/// 与操作。`note` 和 `controls` 都放在下半行，操作靠右。
pub fn feature_card(
    icon: &'static str,
    title: impl IntoReactive<SharedString>,
    desc: impl IntoReactive<SharedString>,
    state: impl IntoReactive<SharedString>,
    tone: impl IntoReactive<AdaptiveColor>,
    note: impl IntoElement,
    controls: impl IntoElement,
) -> View {
    let t = theme();
    view()
        .w_full()
        .flex_col()
        .bg(t.card)
        .rounded(t.radius)
        .border_1()
        .border_color(t.border)
        .overflow_hidden()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .px(px(16.0))
                .py(px(14.0))
                .child(setting_icon(icon))
                .child(setting_text(title, desc))
                .child(state_pill(state, tone)),
        )
        .child(
            view()
                .w_full()
                .min_h(px(52.0))
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .pl(px(52.0))
                .pr(px(16.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(t.border)
                .child(view().flex_1().child(note))
                .child(view().flex_shrink_0().child(controls)),
        )
}

/// Argus 的 setting-with-body：一个设置 + 下方一块 body。
///
/// body 与标题文字对齐（图标 20 + 间距 16），用来放列表、chips、参数表；
/// 头部仍然是一设置一卡的头。
pub fn setting_with_body(
    icon: &'static str,
    title: impl IntoReactive<SharedString>,
    desc: impl IntoReactive<SharedString>,
    control: impl IntoElement,
    body: impl IntoElement,
) -> View {
    let t = theme();
    view()
        .w_full()
        .flex_col()
        .bg(t.card)
        .rounded(t.radius)
        .border_1()
        .border_color(t.border)
        .overflow_hidden()
        .child(
            view()
                .w_full()
                .min_h(px(68.0))
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .px(px(16.0))
                .py(px(12.0))
                .child(setting_icon(icon))
                .child(setting_text(title, desc))
                .child(view().flex_shrink_0().child(control)),
        )
        .child(
            view()
                .w_full()
                .pt(px(4.0))
                .pl(px(36.0))
                .pr(px(16.0))
                .pb(px(12.0))
                .child(body),
        )
}

/// Argus 风格的「当前值 + 右箭头」按钮：显示当前值，点击打开编辑弹窗。
pub fn select_button(
    value: impl IntoReactive<SharedString>,
    on_press: impl Fn() + Clone + 'static,
) -> nsh_base::ButtonElement {
    let t = theme();
    let (bg, border, hover_bg, press_bg) = (t.secondary, t.border, t.accent, t.muted);
    nsh_base::button()
        .w(px(200.0))
        .h(px(32.0))
        .px(px(10.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .rounded(control_radius())
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_bg).border_color(border))
        .active(move |s| s.bg(press_bg).border_color(border))
        .focus_visible(focus_visible_ring)
        .on_press(move || on_press())
        .child(
            text(value)
                .text_size(px(13.0))
                .text_color(t.foreground)
                .flex_1()
                .truncate(),
        )
        .child(
            svg(ImageSrc::svg_markup(CHEVRON_RIGHT))
                .w(px(12.0))
                .h(px(12.0))
                .flex_shrink_0()
                .text_color(t.muted_foreground),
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

/// 24×24 的紧凑图标按钮（行内删除、关闭）：比 32 高的标准按钮更适合表格行。
pub fn icon_button(label: impl IntoReactive<SharedString>) -> nsh_base::ButtonElement {
    let t = theme();
    let (bg, border, hover_bg, press_bg, fg) =
        (t.secondary, t.border, t.accent, t.muted, t.foreground);
    nsh_base::button()
        .w(px(24.0))
        .h(px(24.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(control_radius())
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_bg).border_color(border))
        .active(move |s| s.bg(press_bg).border_color(border))
        .focus_visible(focus_visible_ring)
        .child(text(label).text_size(px(12.0)).text_color(fg))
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

/// Argus 风格分段控件：浅灰容器里三段等宽，选中项是白底描边 + 轻阴影。
///
/// 行为交给 `ToggleGroup` + `Toggle`（焦点、键盘、选中状态），
/// 外面这层白底指示块仍是应用自己的样式。
///
/// `labels` 与下标一一对应，`selected` 返回当前下标，`on_select` 收到点击的下标。
pub fn segmented(
    labels: [&'static str; 3],
    selected: impl Fn() -> usize + Clone + 'static,
    on_select: impl Fn(usize) + Clone + 'static,
) -> impl IntoElement {
    let t = theme();
    let refs: Vec<ElementRef> = (0..labels.len()).map(|_| element_ref()).collect();
    let s_sel = selected.clone();
    let ind_refs = refs.clone();
    let mut row = nsh_base::toggle_group()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(8.0))
        .bg(t.secondary)
        .child(
            view()
                .absolute()
                .pointer_events(PointerEvents::None)
                .follow(move || {
                    let i = s_sel();
                    ind_refs.get(i).cloned()
                })
                .follow_transition(move || {
                    Some(LayoutTransition::new(LayoutCurve::EaseOut, 200.0))
                })
                .w(px(80.0))
                .h(px(28.0))
                .rounded(px(6.0))
                .bg(t.card.map(|c| c.alpha(1.0)))
                .border_1()
                .border_color(t.input)
                .shadow_sm(),
        );
    for (i, label) in labels.into_iter().enumerate() {
        let r = refs[i].clone();
        let is_on = selected.clone();
        let is_on_color = selected.clone();
        let press = on_select.clone();
        row = row.child(
            nsh_base::toggle()
                .element_ref(&r)
                .pressed(move || is_on() == i)
                .on_change(move |next: &bool| {
                    if *next {
                        press(i);
                    }
                })
                .w(px(80.0))
                .h(px(28.0))
                .flex_row()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .focus_visible(focus_visible_ring)
                .child(
                    text(label).text_size(px(13.0)).text_color(move || {
                        if is_on_color() == i {
                            theme().foreground
                        } else {
                            theme().muted_foreground
                        }
                    }),
                ),
        );
    }
    row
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

/// 一个开关：行为交给 `nsh/base` 的 `Switch`（checked 状态、键盘、读屏），
/// 外观仍按 Fluent ToggleSwitch 画：轨道 40×20、圆钮 12。
///
/// `animate` 决定圆钮是否走过渡（调用方已把系统“减少动效”算进去）。
pub fn switch_pill(
    checked: impl Fn() -> bool + Clone + 'static,
    animate: bool,
    on_toggle: impl Fn() + 'static,
) -> impl IntoElement {
    let t = theme();
    let (primary, border) = (t.primary, t.input);
    let on_bg = checked.clone();
    let on_change = checked.clone();
    let thumb_class: SharedString = if animate {
        "w-3 h-3 rounded-full bg-foreground checked:bg-primary-foreground transition-transform duration-200 checked:translate-x-5".into()
    } else {
        "w-3 h-3 rounded-full bg-foreground checked:bg-primary-foreground checked:translate-x-5".into()
    };
    nsh_base::switch()
        .checked(checked)
        .on_change(move |next: &bool| {
            if *next != on_change() {
                on_toggle();
            }
        })
        .w(px(40.0))
        .h(px(20.0))
        .focus_visible(focus_visible_ring)
        .track_style(move |s| {
            s.w_full()
                .h_full()
                .rounded_full()
                .p(px(4.0))
                .bg(move || if on_bg() { primary } else { border })
        })
        .thumb_class(thumb_class)
}

/// 一个复选框：行为交给 `nsh/base` 的 `Checkbox`，外观按 Fluent 16px 方框。
pub fn check_box(
    checked: impl Fn() -> bool + Clone + 'static,
    on_change: impl Fn() + 'static,
) -> nsh_base::CheckboxElement {
    let on_mark = checked.clone();
    nsh_base::checkbox()
        .checked(checked)
        .on_change(move |_: &bool| on_change())
        .indicator_style(|s| {
            s.w(px(16.0))
                .h(px(16.0))
                .rounded(px(4.0))
                .border_1()
                .items_center()
                .justify_center()
        })
        .indicator_class("border-input checked:bg-primary checked:border-primary")
        .indicator(
            text("✓")
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme().primary_foreground)
                .style_when(move || !on_mark(), |s| s.opacity(0.0)),
        )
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
