//! 动效 token：时长与曲线集中在这里。
//!
//! 全部动效都尊重两个开关：应用里的「界面动画」配置与系统的减少动效设置
//! （[`reduce_motion`]）。数值参考 Argus 的动效规范（250ms 页面、220ms 重排、
//! 167/83ms 退出），小窗口里不需要更长的动画。

use nsh_core::element::{LayoutAnimation, LayoutCurve, LayoutTransition, Spring};
use nsh_core::prelude::*;

/// 页面切换的时长（毫秒）。
pub const PAGE_MS: f32 = 250.0;
/// 元素退出比进入快。
pub const EXIT_MS: f32 = 167.0;
/// 列表重排的一格滑动。
pub const FLIP_MS: f32 = 220.0;
/// 选中底色这类小变化。
pub const SELECT_MS: f32 = 150.0;

/// 动效是否该播放：应用开关打开且系统没有要求减少动效。
pub fn enabled(config_on: bool) -> bool {
    config_on && !reduce_motion()
}

/// 页面切换：新页淡入、旧页更快淡出、留下的盒子平滑挪位。
pub fn page_animation() -> LayoutAnimation {
    LayoutAnimation {
        create: Some(LayoutTransition::new(LayoutCurve::EaseOut, PAGE_MS)),
        update: Some(LayoutTransition::new(LayoutCurve::EaseOut, PAGE_MS)),
        delete: Some(LayoutTransition::new(LayoutCurve::EaseOut, EXIT_MS)),
    }
}

/// 列表重排：只动位置。
pub fn reorder_transition() -> LayoutTransition {
    LayoutTransition::new(LayoutCurve::EaseOut, FLIP_MS)
}

/// 列表增删改：新行淡入、旧行更快淡出、留下的行滑到新位置。
pub fn list_animation() -> LayoutAnimation {
    LayoutAnimation {
        create: Some(LayoutTransition::new(LayoutCurve::EaseOut, 200.0)),
        update: Some(reorder_transition()),
        delete: Some(LayoutTransition::new(LayoutCurve::EaseOut, EXIT_MS)),
    }
}

/// 折叠区展开的弹簧：Argus 的高度过渡是 167ms，nsh 默认 180ms 临界阻尼。
pub fn reveal_spring() -> Spring {
    Spring::new(180.0)
}

/// 开关滑块：nsh 自带的“小弹簧”（与 nsh-base 的 Tabs 指示器同一参数）。
pub fn switch_spring() -> LayoutTransition {
    LayoutTransition::spring(Spring::new(280.0).damping_ratio(0.85))
}

/// 选中底色这类小变化。
pub fn select_transition() -> LayoutTransition {
    LayoutTransition::new(LayoutCurve::EaseOut, SELECT_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_config_never_animates() {
        assert!(!enabled(false));
    }

    #[test]
    fn page_animation_uses_argus_timings() {
        let a = page_animation();
        assert_eq!(a.create.unwrap().duration_ms, PAGE_MS);
        assert_eq!(a.update.unwrap().duration_ms, PAGE_MS);
        assert_eq!(a.delete.unwrap().duration_ms, EXIT_MS);
    }

    #[test]
    fn springs_settle_after_their_own_time() {
        let t = switch_spring();
        assert!(t.run_ms() > 0.0);
        assert!(matches!(t.curve, LayoutCurve::Spring(_)));
    }

    #[test]
    fn select_transition_is_short_and_eased() {
        let t = select_transition();
        assert_eq!(t.duration_ms, SELECT_MS);
        assert_eq!(t.curve, LayoutCurve::EaseOut);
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
