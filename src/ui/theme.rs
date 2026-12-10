//! 主题：参考 Argus（Ray-lea/Argus 的 `resources/theme.json`）的明暗色板，
//! 映射到 nsh 的 shadcn 风格 token。
//!
//! 背景保持半透明，好让窗口的 Mica 材质透出来；卡片是 Argus 式的
//! 「一层薄白 / 薄黑」叠加，而不是实色块。根在启动时通过
//! `Root::tokens` 装好，首帧就是这套颜色。

/// Argus 色板 → nsh token。
///
/// 对应关系：accent→primary、on-accent→primary-foreground、ink→foreground、
/// ink-2→muted-foreground、layer→card、flyout→popover、hover→muted、
/// press→secondary、stroke→border、stroke-strong→input、danger→destructive、
/// cpu/mem/io/net/gpu→chart-1..5。
pub const ARGUS_THEME: &str = r##"{
  "cssVars": {
    "theme": {
      "radius": "0.5rem",
      "font-sans": "\"Segoe UI Variable Text\", \"Segoe UI\", \"Microsoft YaHei UI\", sans-serif",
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
    nsh_base::tokens_of(Some(ARGUS_THEME)).expect("内置主题应能解析")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_parses_over_the_defaults() {
        let tokens = nsh_base::tokens_of(Some(ARGUS_THEME)).expect("theme parses");
        for name in ["primary", "card", "border", "muted", "foreground"] {
            assert!(tokens.color(name).is_some(), "{name} missing");
        }
    }

    #[test]
    fn background_stays_translucent_for_mica() {
        let tokens = nsh_base::tokens_of(Some(ARGUS_THEME)).unwrap();
        let bg = tokens.color("background").unwrap();
        assert!(bg.light.a < 1.0, "light background opaque");
        assert!(bg.dark.a < 1.0, "dark background opaque");
    }
}
