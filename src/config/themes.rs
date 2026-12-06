//! Theme constants and helpers delegating to `galaxy-tui-core`.

pub use galaxy_tui_core::{
    DEFAULT_THEME, ParsedColors, ParsedTheme, THEME_NAMES, Theme, ThemeColors, ThemeError,
    builtin_theme, lerp_color, next_theme, parse_hex_color, parse_hex_rgb, prev_theme,
    resolve_theme, theme_names,
};
