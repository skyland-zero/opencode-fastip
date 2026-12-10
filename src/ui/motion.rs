//! 动效 token：时长与曲线集中在这里。
//!
//! 全部动效都尊重两个开关：应用里的「界面动画」配置与系统的减少动效设置
//! （[`reduce_motion`]）。数值参考 Fluent 2 Motion：标准 250ms、进入 150ms、
//! 小变化 100ms，曲线以减速为主。nsh 的 `LayoutCurve` 只提供命名的缓动，
//! 所以用最接近 Fluent 的枚举代替任意 cubic-bezier（见每条注释）。

use nsh_core::element::{LayoutAnimation, LayoutCurve, LayoutTransition, Spring};
use nsh_core::prelude::*;

/// 页面切换的时长（毫秒）：Fluent 的 Normal duration 250。
pub const PAGE_MS: f32 = 250.0;
/// 元素退出比进入快：Fluent 的 Fast duration 150。
pub const EXIT_MS: f32 = 150.0;
/// 列表重排的一格滑动：Fluent 的 Slow duration 300。
pub const FLIP_MS: f32 = 300.0;
/// 选中底色这类小变化：Fluent 的 UltraFast duration 100。
pub const SELECT_MS: f32 = 100.0;
/// 路由飞行包：比页面切换快，缓入缓出让「去 / 回」有节奏。
pub const ROUTE_FLIGHT_MS: f32 = 760.0;
/// 路由空闲呼吸周期：慢，不抢真实事件的注意力。
pub const ROUTE_IDLE_MS: f32 = 2_400.0;
/// 网关收到请求时的脉冲：比飞行包短。
pub const ROUTE_PULSE_MS: f32 = 420.0;

/// 动效是否该播放：应用开关打开且系统没有要求减少动效。
pub fn enabled(config_on: bool) -> bool {
    config_on && !reduce_motion()
}

/// 页面切换：新页淡入、旧页更快淡出、留下的盒子平滑挪位。
///
/// Fluent 的标准曲线 `cubic-bezier(0,0,0,1)` 是强减速，映射到 `EaseOut`。
pub fn page_animation() -> LayoutAnimation {
    LayoutAnimation {
        create: Some(LayoutTransition::new(LayoutCurve::EaseOut, PAGE_MS)),
        update: Some(LayoutTransition::new(LayoutCurve::EaseOut, PAGE_MS)),
        delete: Some(LayoutTransition::new(LayoutCurve::EaseOut, EXIT_MS)),
    }
}

/// 列表重排：只动位置。
///
/// Fluent 的重排曲线 `cubic-bezier(0.1,0.9,0.2,1)` 是先慢后快的流畅曲线，
/// 取 `EaseInEaseOut` 最接近。
pub fn reorder_transition() -> LayoutTransition {
    LayoutTransition::new(LayoutCurve::EaseInEaseOut, FLIP_MS)
}

/// 列表增删改：新行淡入、旧行更快淡出、留下的行滑到新位置。
pub fn list_animation() -> LayoutAnimation {
    LayoutAnimation {
        create: Some(LayoutTransition::new(LayoutCurve::EaseOut, 200.0)),
        update: Some(reorder_transition()),
        delete: Some(LayoutTransition::new(LayoutCurve::EaseOut, EXIT_MS)),
    }
}

/// 折叠区展开的弹簧：Fluent 的高度过渡是 150ms，这里保留 nsh 的临界阻尼弹簧。
pub fn reveal_spring() -> Spring {
    Spring::new(180.0)
}

/// 开关滑块：用于 ToggleSwitch 圆钮位移动画（尊重 reduce motion 时由调用方直接 set）。
pub fn switch_spring() -> Spring {
    Spring::new(280.0).damping_ratio(0.85)
}

/// 选中底色这类小变化。
pub fn select_transition() -> LayoutTransition {
    LayoutTransition::new(LayoutCurve::EaseOut, SELECT_MS)
}

/// 路由飞行包：整段缓入缓出，避免 `EaseOut` 后半程几乎停住的拖拽感。
pub fn route_flight_easing() -> Easing {
    Easing::EaseInOut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_never_animates() {
        assert!(!enabled(false));
    }

    #[test]
    fn page_animation_uses_fluent_timings() {
        let a = page_animation();
        assert_eq!(a.create.unwrap().duration_ms, PAGE_MS);
        assert_eq!(a.update.unwrap().duration_ms, PAGE_MS);
        assert_eq!(a.delete.unwrap().duration_ms, EXIT_MS);
    }

    #[test]
    fn switch_spring_is_configured() {
        let _ = switch_spring();
    }

    #[test]
    fn select_transition_is_short_and_eased() {
        let t = select_transition();
        assert_eq!(t.duration_ms, SELECT_MS);
        assert_eq!(t.curve, LayoutCurve::EaseOut);
    }

    #[test]
    fn route_tokens_keep_real_events_ahead_of_idle() {
        assert!(ROUTE_PULSE_MS < ROUTE_FLIGHT_MS);
        assert!(ROUTE_FLIGHT_MS < ROUTE_IDLE_MS);
        assert_eq!(route_flight_easing(), Easing::EaseInOut);
    }

    #[test]
    fn list_animation_glides_updates_and_fades_edges() {
        let a = list_animation();
        let update = a.update.unwrap();
        assert_eq!(update.duration_ms, FLIP_MS);
        assert_eq!(a.delete.unwrap().duration_ms, EXIT_MS);
        assert_eq!(a.create.unwrap().property, nsh_core::element::LayoutProperty::Opacity);
    }
}
