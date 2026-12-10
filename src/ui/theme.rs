//! 主题：Fluent 2（WinUI 3）色板，映射到 nsh 的 shadcn 风格 token。
//!
//! 背景保持半透明，好让窗口的 Mica 材质透出来；卡片是 Fluent 的
//! `LayerFillColorDefault`「一层薄白 / 薄黑」叠加，而不是实色块。
//! 根在启动时通过 `Root::tokens` 装好，首帧就是这套颜色。
//!
//! # Fluent 2 语义 → nsh token
//!
//! | Fluent 2 | nsh token |
//! |---|---|
//! | `SolidBackgroundFillColorBase` | `background`（透 Mica） |
//! | `LayerFillColorDefault` | `card` |
//! | `ControlFillColorDefault` / `Secondary` | `muted` / `secondary` |
//! | `TextFillColorPrimary` / `Secondary` | `foreground` / `muted-foreground` |
//! | `AccentFillColorDefault` | `primary` |
//! | `AccentTextFillColorPrimary` | `primary-foreground` |
//! | `ControlStrokeColorDefault` | `border` |
//! | `ControlStrongStrokeColorDefault` | `input` |
//! | `SystemFillColorCritical` | `destructive` |
//!
//! 圆角不是单一值：主题的 `radius` 是卡片/浮层用的 8，控件（按钮、
//! 输入框、徽章）另外用 [`RADIUS_CONTROL`] = 4（见 `widgets.rs`）。

/// Fluent 的控件圆角（按钮、输入框、徽章、导航项）。
pub const RADIUS_CONTROL: f32 = 4.0;
/// Fluent 的卡片圆角。
pub const RADIUS_CARD: f32 = 8.0;
/// Fluent 的浮层圆角（Popover / Tooltip / Dialog）。
pub const RADIUS_OVERLAY: f32 = 8.0;

/// Fluent 2 色板 → nsh token。
pub const FLUENT_THEME: &str = r##"{
  "cssVars": {
    "theme": {
      "radius": "0.5rem",
      "font-sans": "\"Segoe UI Variable Text\", \"Segoe UI\", \"Microsoft YaHei UI\", sans-serif",
      "font-display": "\"Segoe UI Variable Display\", \"Segoe UI\", \"Microsoft YaHei UI\", sans-serif",
      "font-mono": "\"Cascadia Mono\", \"Cascadia Code\", Consolas, monospace"
    },
    "light": {
      "primary": "#0067c0",
      "primary-foreground": "#ffffff",
      "foreground": "#1b1c22",
      "background": "rgb(243 243 243 / 0.3)",
      "card": "rgb(255 255 255 / 0.5)",
      "card-foreground": "#1b1c22",
      "popover": "rgb(250 250 252 / 0.9)",
      "popover-foreground": "#1b1c22",
      "secondary": "rgb(0 0 0 / 0.07)",
      "secondary-foreground": "#1b1c22",
      "muted": "rgb(0 0 0 / 0.04)",
      "muted-foreground": "#5b5f6d",
      "accent": "rgb(0 0 0 / 0.06)",
      "accent-foreground": "#1b1c22",
      "destructive": "#c42b1c",
      "border": "rgb(0 0 0 / 0.075)",
      "input": "rgb(0 0 0 / 0.14)",
      "ring": "#0067c0",
      "chart-1": "#0a8bbd",
      "chart-2": "#6a52ec",
      "chart-3": "#c27a00",
      "chart-4": "#1f9d55",
      "chart-5": "#d6336c"
    },
    "dark": {
      "primary": "#4cc2ff",
      "primary-foreground": "#00213b",
      "foreground": "#f1f2f6",
      "background": "rgb(32 32 32 / 0.3)",
      "card": "rgb(255 255 255 / 0.035)",
      "card-foreground": "#f1f2f6",
      "popover": "rgb(40 41 48 / 0.92)",
      "popover-foreground": "#f1f2f6",
      "secondary": "rgb(255 255 255 / 0.03)",
      "secondary-foreground": "#f1f2f6",
      "muted": "rgb(255 255 255 / 0.045)",
      "muted-foreground": "#a9adbb",
      "accent": "rgb(255 255 255 / 0.08)",
      "accent-foreground": "#f1f2f6",
      "destructive": "#ff6a5c",
      "border": "rgb(255 255 255 / 0.07)",
      "input": "rgb(255 255 255 / 0.12)",
      "ring": "#4cc2ff",
      "chart-1": "#46cff4",
      "chart-2": "#9b8cff",
      "chart-3": "#f4b446",
      "chart-4": "#4fd18b",
      "chart-5": "#ff7aa8"
    }
  }
}"##;

/// 解析好的设计 token：应用启动时装到根上（`Root::tokens`）。
pub fn tokens() -> nsh_core::element::Tokens {
    nsh_base::tokens_of(Some(FLUENT_THEME)).expect("内置主题应能解析")
}

/// 大号标题（如 24px 的 IP）用的字体：Fluent 的 Display 变体。
pub fn display_font() -> nsh_core::prelude::SharedString {
    nsh_core::prelude::SharedString::from("Segoe UI Variable Display")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_parses_over_the_defaults() {
        let tokens = nsh_base::tokens_of(Some(FLUENT_THEME)).expect("theme parses");
        for name in ["primary", "card", "border", "muted", "foreground"] {
            assert!(tokens.color(name).is_some(), "{name} missing");
        }
    }

    #[test]
    fn background_stays_translucent_for_mica() {
        let tokens = nsh_base::tokens_of(Some(FLUENT_THEME)).unwrap();
        let bg = tokens.color("background").unwrap();
        assert!(bg.light.a < 1.0, "light background opaque");
        assert!(bg.dark.a < 1.0, "dark background opaque");
    }

    #[test]
    fn fluent_radius_scale() {
        assert_eq!(RADIUS_CONTROL, 4.0);
        assert_eq!(RADIUS_CARD, 8.0);
        assert_eq!(RADIUS_OVERLAY, 8.0);
        let tokens = nsh_base::tokens_of(Some(FLUENT_THEME)).unwrap();
        assert_eq!(tokens.number("radius"), Some(8.0), "theme radius is the card radius");
    }

    #[test]
    fn text_on_background_meets_contrast() {
        // WCAG AA 4.5:1：文字与半透明背景合成后的对比度。
        let tokens = nsh_base::tokens_of(Some(FLUENT_THEME)).unwrap();
        let bg = tokens.color("background").unwrap();
        let fg = tokens.color("foreground").unwrap();
        // 先按系统底色（浅色 #f3f3f3 / 深色 #202020）合成半透明背景。
        let light_base = nsh_core::element::AdaptiveColor::rgb(0xf3f3f3, 0x202020);
        for (name, fg_c, bg_c, base) in [
            ("light", fg.light, bg.light, light_base.light),
            ("dark", fg.dark, bg.dark, light_base.dark),
        ] {
            let composed = base.blend(bg_c);
            let ratio = contrast(fg_c, composed);
            assert!(ratio >= 4.5, "{name}: foreground contrast {ratio:.2} < 4.5");
        }
    }

    /// WCAG 相对亮度对比度（sRGB）。
    fn contrast(a: nsh_core::Hsla, b: nsh_core::Hsla) -> f32 {
        fn lum(c: nsh_core::Hsla) -> f32 {
            fn ch(v: f32) -> f32 {
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            }
            let rgba: nsh_core::Rgba = c.into();
            0.2126 * ch(rgba.r) + 0.7152 * ch(rgba.g) + 0.0722 * ch(rgba.b)
        }
        let (l1, l2) = (lum(a), lum(b));
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}
