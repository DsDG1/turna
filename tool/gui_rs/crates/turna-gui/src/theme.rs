//! Turna Desktop IDE Design System: semantic palettes, typography ramp, spacing grid,
//! elevation, and CJK + Monospace font bootstrap.
//!
//! Aligned with `tool/gui/src/theme_tokens.py` (ADR 0033).

use std::fs;
use std::path::Path;

use egui::epaint::Shadow;
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    Style, TextStyle, Vec2, Visuals,
};

// ---------------------------------------------------------------------------
// Canonical Turna Brand Colors (ADR 0033 — synced with Flutter lib/core/theme.dart)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub const BRAND_NAVY: Color32 = Color32::from_rgb(0x19, 0x32, 0x4A);
pub const BRAND_TEAL: Color32 = Color32::from_rgb(0x1F, 0x72, 0x7E);
pub const BRAND_TEAL_LIGHT: Color32 = Color32::from_rgb(0x2F, 0x7F, 0x8E);
pub const BRAND_TEAL_DARK: Color32 = Color32::from_rgb(0x14, 0x5A, 0x64);
#[allow(dead_code)]
pub const BRAND_SKY: Color32 = Color32::from_rgb(0x4A, 0x95, 0xA8);
pub const BRAND_REED: Color32 = Color32::from_rgb(0x78, 0xC7, 0xB8);
#[allow(dead_code)]
pub const BRAND_CLAY: Color32 = Color32::from_rgb(0xB8, 0x5C, 0x3F);
#[allow(dead_code)]
pub const BRAND_SAND: Color32 = Color32::from_rgb(0xEA, 0xD9, 0xB8);

pub const DANGER_RED: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
pub const WARN_AMBER: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
pub const SUCCESS_GREEN: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
    HighContrastDark,
    HighContrastLight,
}

impl ThemeMode {
    pub fn as_id(self) -> &'static str {
        match self {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
            ThemeMode::HighContrastDark => "hc_dark",
            ThemeMode::HighContrastLight => "hc_light",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "light" => ThemeMode::Light,
            "hc_dark" => ThemeMode::HighContrastDark,
            "hc_light" => ThemeMode::HighContrastLight,
            _ => ThemeMode::Dark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "深色 (Turna Dark)",
            ThemeMode::Light => "浅色 (Turna Light)",
            ThemeMode::HighContrastDark => "高对比度 · 深色",
            ThemeMode::HighContrastLight => "高对比度 · 浅色",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, ThemeMode::Dark | ThemeMode::HighContrastDark)
    }
}

/// Complete semantic color tokens for the active theme.
///
/// Five-tier surface elevation hierarchy so every structural layer reads distinctly:
/// `bg_canvas` (outer backdrop & dock gutters)
/// -> `bg_chrome` (top bar, status bar, tab strips)
/// -> `bg_sidebar` / `bg_stage` / `bg` (utility, preview, and primary workspace panes)
/// -> `bg_surface` (grouped sections & cards inside panes)
/// -> `bg_elevated` (elevated cards, interactive controls, focused tabs, popovers)
/// plus recessed `bg_input` for text fields and code boxes.
#[derive(Debug, Clone, Copy)]
pub struct TurnaPalette {
    pub bg_canvas: Color32,
    pub bg: Color32,
    pub bg_chrome: Color32,
    pub bg_sidebar: Color32,
    pub bg_stage: Color32,
    pub bg_surface: Color32,
    pub bg_elevated: Color32,
    pub bg_input: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_subtle: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    pub success_subtle: Color32,
    pub warn: Color32,
    pub warn_subtle: Color32,
    pub danger: Color32,
    pub danger_subtle: Color32,
}

impl TurnaPalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                bg_canvas: Color32::from_rgb(0x08, 0x0B, 0x0F),
                bg_chrome: Color32::from_rgb(0x0E, 0x13, 0x1A),
                bg_sidebar: Color32::from_rgb(0x12, 0x19, 0x22),
                bg_stage: Color32::from_rgb(0x14, 0x1D, 0x27),
                bg: Color32::from_rgb(0x17, 0x20, 0x2B),
                bg_surface: Color32::from_rgb(0x1E, 0x29, 0x37),
                bg_elevated: Color32::from_rgb(0x26, 0x34, 0x46),
                bg_input: Color32::from_rgb(0x0C, 0x11, 0x17),
                border: Color32::from_rgb(0x33, 0x45, 0x5A),
                border_subtle: Color32::from_rgb(0x24, 0x32, 0x42),
                text: Color32::from_rgb(0xEB, 0xF1, 0xF6),
                text_secondary: Color32::from_rgb(0xA6, 0xB6, 0xC4),
                text_muted: Color32::from_rgb(0x70, 0x82, 0x92),
                accent: BRAND_TEAL,
                accent_hover: BRAND_TEAL_LIGHT,
                accent_subtle: Color32::from_rgba_unmultiplied(0x1F, 0x72, 0x7E, 52),
                accent_text: BRAND_REED,
                success: Color32::from_rgb(0x22, 0xC5, 0x5E),
                success_subtle: Color32::from_rgba_unmultiplied(0x10, 0xB9, 0x81, 38),
                warn: Color32::from_rgb(0xFB, 0xBF, 0x24),
                warn_subtle: Color32::from_rgba_unmultiplied(0xF5, 0x9E, 0x0B, 38),
                danger: Color32::from_rgb(0xF8, 0x71, 0x71),
                danger_subtle: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 42),
            },
            ThemeMode::Light => Self {
                bg_canvas: Color32::from_rgb(0xDC, 0xE3, 0xE0),
                bg_chrome: Color32::from_rgb(0xE8, 0xEE, 0xEC),
                bg_sidebar: Color32::from_rgb(0xEF, 0xF3, 0xF1),
                bg_stage: Color32::from_rgb(0xF2, 0xF6, 0xF5),
                bg: Color32::from_rgb(0xF9, 0xFB, 0xFA),
                bg_surface: Color32::WHITE,
                bg_elevated: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                bg_input: Color32::WHITE,
                border: Color32::from_rgb(0xC0, 0xCD, 0xC8),
                border_subtle: Color32::from_rgb(0xD8, 0xE2, 0xDE),
                text: Color32::from_rgb(0x14, 0x1F, 0x28),
                text_secondary: Color32::from_rgb(0x46, 0x58, 0x64),
                text_muted: Color32::from_rgb(0x7B, 0x8D, 0x98),
                accent: BRAND_TEAL,
                accent_hover: BRAND_TEAL_DARK,
                accent_subtle: Color32::from_rgba_unmultiplied(0x1F, 0x72, 0x7E, 32),
                accent_text: BRAND_TEAL_DARK,
                success: Color32::from_rgb(0x15, 0x80, 0x3D),
                success_subtle: Color32::from_rgba_unmultiplied(0x10, 0xB9, 0x81, 28),
                warn: Color32::from_rgb(0xB4, 0x53, 0x09),
                warn_subtle: Color32::from_rgba_unmultiplied(0xF5, 0x9E, 0x0B, 30),
                danger: Color32::from_rgb(0xDC, 0x26, 0x26),
                danger_subtle: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 28),
            },
            ThemeMode::HighContrastDark => Self {
                bg_canvas: Color32::BLACK,
                bg_chrome: Color32::from_rgb(0x08, 0x08, 0x08),
                bg_sidebar: Color32::from_rgb(0x0D, 0x0D, 0x0D),
                bg_stage: Color32::from_rgb(0x0F, 0x0F, 0x0F),
                bg: Color32::from_rgb(0x12, 0x12, 0x12),
                bg_surface: Color32::from_rgb(0x1A, 0x1A, 0x1A),
                bg_elevated: Color32::from_rgb(0x22, 0x22, 0x22),
                bg_input: Color32::BLACK,
                border: Color32::from_rgb(0x88, 0x88, 0x88),
                border_subtle: Color32::from_rgb(0x52, 0x52, 0x52),
                text: Color32::WHITE,
                text_secondary: Color32::from_rgb(0xDE, 0xDE, 0xDE),
                text_muted: Color32::from_rgb(0xB0, 0xB0, 0xB0),
                accent: Color32::from_rgb(0x00, 0xA8, 0xBC),
                accent_hover: Color32::from_rgb(0x28, 0xC8, 0xDC),
                accent_subtle: Color32::from_rgba_unmultiplied(0x00, 0xA8, 0xBC, 64),
                accent_text: Color32::from_rgb(0x78, 0xF0, 0xFF),
                success: Color32::from_rgb(0x4A, 0xDE, 0x80),
                success_subtle: Color32::from_rgba_unmultiplied(0x22, 0xC5, 0x5E, 50),
                warn: Color32::from_rgb(0xFD, 0xE0, 0x47),
                warn_subtle: Color32::from_rgba_unmultiplied(0xFA, 0xCC, 0x15, 50),
                danger: Color32::from_rgb(0xFF, 0x6B, 0x6B),
                danger_subtle: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 55),
            },
            ThemeMode::HighContrastLight => Self {
                bg_canvas: Color32::from_rgb(0xD8, 0xD8, 0xD8),
                bg_chrome: Color32::from_rgb(0xE8, 0xE8, 0xE8),
                bg_sidebar: Color32::from_rgb(0xF2, 0xF2, 0xF2),
                bg_stage: Color32::from_rgb(0xF6, 0xF6, 0xF6),
                bg: Color32::WHITE,
                bg_surface: Color32::WHITE,
                bg_elevated: Color32::WHITE,
                bg_input: Color32::WHITE,
                border: Color32::BLACK,
                border_subtle: Color32::from_rgb(0x55, 0x55, 0x55),
                text: Color32::BLACK,
                text_secondary: Color32::from_rgb(0x22, 0x22, 0x22),
                text_muted: Color32::from_rgb(0x4A, 0x4A, 0x4A),
                accent: Color32::from_rgb(0x00, 0x4D, 0x56),
                accent_hover: Color32::from_rgb(0x00, 0x35, 0x3C),
                accent_subtle: Color32::from_rgba_unmultiplied(0x00, 0x4D, 0x56, 36),
                accent_text: Color32::from_rgb(0x00, 0x4D, 0x56),
                success: Color32::from_rgb(0x0E, 0x60, 0x27),
                success_subtle: Color32::from_rgba_unmultiplied(0x0E, 0x60, 0x27, 28),
                warn: Color32::from_rgb(0x8A, 0x38, 0x00),
                warn_subtle: Color32::from_rgba_unmultiplied(0x8A, 0x38, 0x00, 28),
                danger: Color32::from_rgb(0xA6, 0x00, 0x00),
                danger_subtle: Color32::from_rgba_unmultiplied(0xA6, 0x00, 0x00, 28),
            },
        }
    }
}

const THEME_MODE_KEY: &str = "turna_active_theme_mode";

pub fn current_theme_mode(ctx: &Context) -> ThemeMode {
    ctx.data(|d| {
        d.get_temp::<String>(egui::Id::new(THEME_MODE_KEY))
            .map(|s| ThemeMode::from_id(&s))
            .unwrap_or_else(|| {
                if ctx.style().visuals.dark_mode {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                }
            })
    })
}

pub fn palette(ctx: &Context) -> TurnaPalette {
    TurnaPalette::for_mode(current_theme_mode(ctx))
}

#[allow(dead_code)]
pub fn apply_theme(ctx: &Context, mode: ThemeMode) {
    apply_theme_with_density(ctx, mode, false);
}

pub fn apply_theme_with_density(ctx: &Context, mode: ThemeMode, compact: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new(THEME_MODE_KEY), mode.as_id().to_string());
    });
    let p = TurnaPalette::for_mode(mode);
    let mut visuals = if mode.is_dark() {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.panel_fill = p.bg;
    visuals.window_fill = p.bg_elevated;
    visuals.faint_bg_color = p.bg_surface;
    visuals.extreme_bg_color = p.bg_input;
    visuals.code_bg_color = p.bg_input;
    visuals.override_text_color = Some(p.text);
    visuals.hyperlink_color = p.accent_text;
    visuals.warn_fg_color = p.warn;
    visuals.error_fg_color = p.danger;

    // Crisp selection & focus ring
    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.2_f32, Color32::WHITE);

    // Refined widget radii & borders (6px controls, 10px windows/menus)
    let r6 = CornerRadius::same(6);
    let r10 = CornerRadius::same(10);
    visuals.window_corner_radius = r10;
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, p.border);
    visuals.window_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if mode.is_dark() { 110 } else { 32 }),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(if mode.is_dark() { 90 } else { 24 }),
    };

    visuals.widgets.noninteractive.bg_fill = p.bg_surface;
    visuals.widgets.noninteractive.weak_bg_fill = p.bg_surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.noninteractive.corner_radius = r6;

    visuals.widgets.inactive.bg_fill = p.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = p.bg_surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.inactive.corner_radius = r6;

    visuals.widgets.hovered.bg_fill = p.accent_subtle;
    visuals.widgets.hovered.weak_bg_fill = p.accent_subtle;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.hovered.corner_radius = r6;

    visuals.widgets.active.bg_fill = p.accent;
    visuals.widgets.active.weak_bg_fill = p.accent;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent_hover);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = r6;

    visuals.widgets.open.bg_fill = p.accent_subtle;
    visuals.widgets.open.weak_bg_fill = p.accent_subtle;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.open.corner_radius = r6;

    // Typography ramp & 4pt spacing grid (supports comfortable vs compact density)
    let mut style = Style {
        visuals,
        ..Default::default()
    };
    if compact {
        style.spacing.item_spacing = Vec2::new(6.0, 5.0);
        style.spacing.button_padding = Vec2::new(7.0, 3.0);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.window_margin = Margin::same(10);
        style.spacing.indent = 12.0;
        style.spacing.interact_size = Vec2::new(30.0, 22.0);
    } else {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.menu_margin = Margin::same(8);
        style.spacing.window_margin = Margin::same(16);
        style.spacing.indent = 16.0;
        style.spacing.interact_size = Vec2::new(36.0, 28.0);
    }
    style.spacing.scroll.bar_width = 7.0;
    style.spacing.scroll.floating = true;

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(18.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(12.5, FontFamily::Monospace),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );

    ctx.set_style(style);
}

/// Apply user UI zoom factor (0.8..=1.5) cleanly on top of native OS HiDPI scaling.
/// Uses `Context::set_zoom_factor` rather than `set_pixels_per_point` so OS DPI scaling is preserved.
pub fn apply_ui_scale(ctx: &Context, ui_scale: f32) {
    let clamped = ui_scale.clamp(0.8, 1.5);
    ctx.set_zoom_factor(clamped);
}

/// Load a system CJK proportional font + dedicated monospace code font so Chinese UI copy,
/// Turkish diacritics (`ı/İ/ş/ğ/ü/ç/ö`), and JSON code render crisply.
pub fn install_cjk_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    let cjk_candidates = [
        // Windows
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        // macOS
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Medium.ttc",
        // Linux
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ];
    for path_str in cjk_candidates {
        let path = Path::new(path_str);
        if path.is_file() {
            if let Ok(bytes) = fs::read(path) {
                fonts
                    .font_data
                    .insert("system_cjk".to_owned(), FontData::from_owned(bytes).into());
                fonts
                    .families
                    .entry(FontFamily::Proportional)
                    .or_default()
                    .insert(0, "system_cjk".to_owned());
                fonts
                    .families
                    .entry(FontFamily::Monospace)
                    .or_default()
                    .push("system_cjk".to_owned());
                break;
            }
        }
    }

    let mono_candidates = [
        r"C:\Windows\Fonts\CascadiaCode.ttf",
        r"C:\Windows\Fonts\CascadiaMono.ttf",
        r"C:\Windows\Fonts\consola.ttf",
        "/System/Library/Fonts/SFNSMono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ];
    for path_str in mono_candidates {
        let path = Path::new(path_str);
        if path.is_file() {
            if let Ok(bytes) = fs::read(path) {
                fonts
                    .font_data
                    .insert("system_mono".to_owned(), FontData::from_owned(bytes).into());
                fonts
                    .families
                    .entry(FontFamily::Monospace)
                    .or_default()
                    .insert(0, "system_mono".to_owned());
                break;
            }
        }
    }

    ctx.set_fonts(fonts);
}
