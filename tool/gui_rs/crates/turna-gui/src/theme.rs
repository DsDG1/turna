//! Turna Desktop IDE Design System: semantic palettes, typography ramp, spacing grid,
//! elevation, and CJK + Monospace font bootstrap.
//!
//! Aligned with Flutter `lib/core/theme.dart` (ADR 0033).

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use egui::epaint::Shadow;
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Stroke,
    Style, TextStyle, Vec2, Visuals,
};
use turna_course_core::InteractionType;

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
#[allow(dead_code)]
pub const BRAND_REED: Color32 = Color32::from_rgb(0x78, 0xC7, 0xB8);
#[allow(dead_code)]
pub const BRAND_CLAY: Color32 = Color32::from_rgb(0xB8, 0x5C, 0x3F);
#[allow(dead_code)]
pub const BRAND_SAND: Color32 = Color32::from_rgb(0xEA, 0xD9, 0xB8);

pub const DANGER_RED: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
pub const WARN_AMBER: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
pub const SUCCESS_GREEN: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ThemeMode {
    Dark = 0,
    Light = 1,
    HighContrastDark = 2,
    HighContrastLight = 3,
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
/// -> `rail_bg` / `bg_chrome` (navigation rail, top bar, status bar, tab strips)
/// -> `bg_sidebar` / `bg_stage` / `bg` (utility, preview, and primary workspace panes)
/// -> `bg_surface` / `bg_card_header` (grouped sections, cards & card headers inside panes)
/// -> `bg_elevated` (elevated cards, interactive controls, focused tabs, popovers)
/// plus recessed `bg_input` for text fields and code boxes, and 8 domain accents.
#[derive(Debug, Clone, Copy)]
pub struct TurnaPalette {
    pub bg_canvas: Color32,
    pub rail_bg: Color32,
    pub bg: Color32,
    pub bg_chrome: Color32,
    pub bg_sidebar: Color32,
    pub bg_stage: Color32,
    pub bg_surface: Color32,
    pub bg_card_header: Color32,
    pub bg_elevated: Color32,
    pub bg_input: Color32,
    pub bg_hover: Color32,
    pub bg_selected: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    #[allow(dead_code)]
    pub accent_subtle: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    #[allow(dead_code)]
    pub success_subtle: Color32,
    pub warn: Color32,
    #[allow(dead_code)]
    pub warn_subtle: Color32,
    pub danger: Color32,
    #[allow(dead_code)]
    pub danger_subtle: Color32,
    // Per-domain semantic accents
    pub domain_tree: Color32,
    pub domain_editor: Color32,
    pub domain_teacher: Color32,
    pub domain_workshop: Color32,
    pub domain_overview: Color32,
    pub domain_resources: Color32,
    pub domain_copilot: Color32,
    pub domain_validation: Color32,
}

fn palettes_table() -> &'static [TurnaPalette; 4] {
    static PALETTES: OnceLock<[TurnaPalette; 4]> = OnceLock::new();
    PALETTES.get_or_init(|| {
        [
            // ThemeMode::Dark (0)
            TurnaPalette {
                bg_canvas: Color32::from_rgb(0x0E, 0x12, 0x18),
                rail_bg: Color32::from_rgb(0x11, 0x16, 0x1E),
                bg_chrome: Color32::from_rgb(0x13, 0x18, 0x20),
                bg_sidebar: Color32::from_rgb(0x15, 0x1B, 0x24),
                bg_stage: Color32::from_rgb(0x18, 0x1D, 0x26),
                bg: Color32::from_rgb(0x17, 0x1D, 0x27),
                bg_surface: Color32::from_rgb(0x1D, 0x24, 0x30),
                bg_card_header: Color32::from_rgb(0x21, 0x29, 0x37),
                bg_elevated: Color32::from_rgb(0x23, 0x2C, 0x3B),
                bg_input: Color32::from_rgb(0x12, 0x17, 0x1F),
                bg_hover: Color32::from_rgb(0x25, 0x30, 0x40),
                bg_selected: Color32::from_rgb(0x1D, 0x32, 0x3D),
                border: Color32::from_rgb(0x2C, 0x37, 0x48),
                border_subtle: Color32::from_rgb(0x22, 0x2B, 0x39),
                border_strong: Color32::from_rgb(0x3D, 0x4C, 0x62),
                text: Color32::from_rgb(0xE8, 0xEE, 0xF4),
                text_secondary: Color32::from_rgb(0x9E, 0xAE, 0xC0),
                text_muted: Color32::from_rgb(0x6D, 0x7E, 0x90),
                accent: BRAND_TEAL,
                accent_hover: BRAND_TEAL_LIGHT,
                accent_subtle: Color32::from_rgba_unmultiplied(0x2A, 0x8A, 0x97, 34),
                accent_text: Color32::from_rgb(0x6D, 0xBE, 0xB4),
                success: Color32::from_rgb(0x46, 0xB8, 0x8A),
                success_subtle: Color32::from_rgba_unmultiplied(0x34, 0xB3, 0x82, 26),
                warn: Color32::from_rgb(0xDF, 0xA8, 0x48),
                warn_subtle: Color32::from_rgba_unmultiplied(0xDF, 0xA8, 0x48, 26),
                danger: Color32::from_rgb(0xE0, 0x72, 0x78),
                danger_subtle: Color32::from_rgba_unmultiplied(0xE0, 0x72, 0x78, 28),
                domain_tree: Color32::from_rgb(0x5B, 0xA8, 0xD6),
                domain_editor: Color32::from_rgb(0x46, 0xB5, 0xA7),
                domain_teacher: Color32::from_rgb(0xD6, 0x87, 0x68),
                domain_workshop: Color32::from_rgb(0x9C, 0x8D, 0xE6),
                domain_overview: Color32::from_rgb(0x4D, 0xB8, 0x8E),
                domain_resources: Color32::from_rgb(0xD9, 0xA4, 0x4B),
                domain_copilot: Color32::from_rgb(0x52, 0xB6, 0xCA),
                domain_validation: Color32::from_rgb(0xDC, 0x78, 0x86),
            },
            // ThemeMode::Light (1)
            TurnaPalette {
                bg_canvas: Color32::from_rgb(0xEC, 0xF0, 0xEF),
                rail_bg: Color32::from_rgb(0xF1, 0xF5, 0xF4),
                bg_chrome: Color32::from_rgb(0xF4, 0xF7, 0xF6),
                bg_sidebar: Color32::from_rgb(0xF6, 0xF9, 0xF8),
                bg_stage: Color32::from_rgb(0xFA, 0xF8, 0xF4),
                bg: Color32::from_rgb(0xFB, 0xFC, 0xFC),
                bg_surface: Color32::from_rgb(0xF3, 0xF6, 0xF6),
                bg_card_header: Color32::from_rgb(0xEC, 0xF1, 0xF0),
                bg_elevated: Color32::WHITE,
                bg_input: Color32::from_rgb(0xF1, 0xF4, 0xF4),
                bg_hover: Color32::from_rgb(0xE7, 0xEE, 0xEC),
                bg_selected: Color32::from_rgb(0xE2, 0xF0, 0xEF),
                border: Color32::from_rgb(0xD5, 0xDF, 0xDD),
                border_subtle: Color32::from_rgb(0xE3, 0xEA, 0xE8),
                border_strong: Color32::from_rgb(0xB4, 0xC4, 0xC0),
                text: Color32::from_rgb(0x1A, 0x24, 0x2D),
                text_secondary: Color32::from_rgb(0x52, 0x63, 0x70),
                text_muted: Color32::from_rgb(0x7F, 0x90, 0x9C),
                accent: BRAND_TEAL,
                accent_hover: BRAND_TEAL_DARK,
                accent_subtle: Color32::from_rgba_unmultiplied(0x1F, 0x72, 0x7E, 22),
                accent_text: Color32::from_rgb(0x1A, 0x62, 0x6C),
                success: Color32::from_rgb(0x1E, 0x7E, 0x4E),
                success_subtle: Color32::from_rgba_unmultiplied(0x1E, 0x8E, 0x5A, 20),
                warn: Color32::from_rgb(0xA6, 0x61, 0x16),
                warn_subtle: Color32::from_rgba_unmultiplied(0xD9, 0x89, 0x1A, 20),
                danger: Color32::from_rgb(0xC2, 0x38, 0x3E),
                danger_subtle: Color32::from_rgba_unmultiplied(0xD9, 0x43, 0x4A, 20),
                domain_tree: Color32::from_rgb(0x21, 0x73, 0xA2),
                domain_editor: Color32::from_rgb(0x1C, 0x73, 0x6C),
                domain_teacher: Color32::from_rgb(0xAE, 0x5A, 0x3D),
                domain_workshop: Color32::from_rgb(0x6C, 0x4D, 0xBC),
                domain_overview: Color32::from_rgb(0x1F, 0x80, 0x5C),
                domain_resources: Color32::from_rgb(0xA4, 0x65, 0x1E),
                domain_copilot: Color32::from_rgb(0x1B, 0x7B, 0x91),
                domain_validation: Color32::from_rgb(0xBC, 0x3F, 0x58),
            },
            // ThemeMode::HighContrastDark (2)
            TurnaPalette {
                bg_canvas: Color32::BLACK,
                rail_bg: Color32::from_rgb(0x06, 0x06, 0x06),
                bg_chrome: Color32::from_rgb(0x0A, 0x0A, 0x0A),
                bg_sidebar: Color32::from_rgb(0x0E, 0x0E, 0x0E),
                bg_stage: Color32::from_rgb(0x12, 0x12, 0x16),
                bg: Color32::from_rgb(0x12, 0x12, 0x12),
                bg_surface: Color32::from_rgb(0x1A, 0x1A, 0x1A),
                bg_card_header: Color32::from_rgb(0x20, 0x20, 0x20),
                bg_elevated: Color32::from_rgb(0x24, 0x24, 0x24),
                bg_input: Color32::BLACK,
                bg_hover: Color32::from_rgb(0x2A, 0x2A, 0x2A),
                bg_selected: Color32::from_rgb(0x0E, 0x34, 0x3D),
                border: Color32::from_rgb(0x78, 0x78, 0x78),
                border_subtle: Color32::from_rgb(0x4C, 0x4C, 0x4C),
                border_strong: Color32::from_rgb(0xB4, 0xB4, 0xB4),
                text: Color32::WHITE,
                text_secondary: Color32::from_rgb(0xDE, 0xDE, 0xDE),
                text_muted: Color32::from_rgb(0xB0, 0xB0, 0xB0),
                accent: Color32::from_rgb(0x00, 0xA8, 0xBC),
                accent_hover: Color32::from_rgb(0x28, 0xC8, 0xDC),
                accent_subtle: Color32::from_rgba_unmultiplied(0x00, 0xA8, 0xBC, 48),
                accent_text: Color32::from_rgb(0x78, 0xF0, 0xFF),
                success: Color32::from_rgb(0x4A, 0xDE, 0x80),
                success_subtle: Color32::from_rgba_unmultiplied(0x22, 0xC5, 0x5E, 40),
                warn: Color32::from_rgb(0xFD, 0xE0, 0x47),
                warn_subtle: Color32::from_rgba_unmultiplied(0xFA, 0xCC, 0x15, 40),
                danger: Color32::from_rgb(0xFF, 0x6B, 0x6B),
                danger_subtle: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 44),
                domain_tree: Color32::from_rgb(0x60, 0xD0, 0xFF),
                domain_editor: Color32::from_rgb(0x38, 0xF0, 0xD8),
                domain_teacher: Color32::from_rgb(0xFF, 0x9A, 0x76),
                domain_workshop: Color32::from_rgb(0xC4, 0xB5, 0xFD),
                domain_overview: Color32::from_rgb(0x4A, 0xDE, 0x80),
                domain_resources: Color32::from_rgb(0xFD, 0xE0, 0x47),
                domain_copilot: Color32::from_rgb(0x67, 0xE8, 0xF9),
                domain_validation: Color32::from_rgb(0xFF, 0x6B, 0x81),
            },
            // ThemeMode::HighContrastLight (3)
            TurnaPalette {
                bg_canvas: Color32::from_rgb(0xE4, 0xE4, 0xE4),
                rail_bg: Color32::from_rgb(0xEB, 0xEB, 0xEB),
                bg_chrome: Color32::from_rgb(0xF0, 0xF0, 0xF0),
                bg_sidebar: Color32::from_rgb(0xF5, 0xF5, 0xF5),
                bg_stage: Color32::from_rgb(0xFA, 0xF7, 0xF0),
                bg: Color32::WHITE,
                bg_surface: Color32::from_rgb(0xF5, 0xF5, 0xF5),
                bg_card_header: Color32::from_rgb(0xEE, 0xEE, 0xEE),
                bg_elevated: Color32::WHITE,
                bg_input: Color32::from_rgb(0xF2, 0xF2, 0xF2),
                bg_hover: Color32::from_rgb(0xE4, 0xE4, 0xE4),
                bg_selected: Color32::from_rgb(0xD4, 0xEC, 0xEE),
                border: Color32::from_rgb(0x33, 0x33, 0x33),
                border_subtle: Color32::from_rgb(0x66, 0x66, 0x66),
                border_strong: Color32::BLACK,
                text: Color32::BLACK,
                text_secondary: Color32::from_rgb(0x22, 0x22, 0x22),
                text_muted: Color32::from_rgb(0x4A, 0x4A, 0x4A),
                accent: Color32::from_rgb(0x00, 0x4D, 0x56),
                accent_hover: Color32::from_rgb(0x00, 0x35, 0x3C),
                accent_subtle: Color32::from_rgba_unmultiplied(0x00, 0x4D, 0x56, 28),
                accent_text: Color32::from_rgb(0x00, 0x4D, 0x56),
                success: Color32::from_rgb(0x0E, 0x60, 0x27),
                success_subtle: Color32::from_rgba_unmultiplied(0x0E, 0x60, 0x27, 22),
                warn: Color32::from_rgb(0x8A, 0x38, 0x00),
                warn_subtle: Color32::from_rgba_unmultiplied(0x8A, 0x38, 0x00, 22),
                danger: Color32::from_rgb(0xA6, 0x00, 0x00),
                danger_subtle: Color32::from_rgba_unmultiplied(0xA6, 0x00, 0x00, 22),
                domain_tree: Color32::from_rgb(0x00, 0x52, 0x82),
                domain_editor: Color32::from_rgb(0x00, 0x4D, 0x56),
                domain_teacher: Color32::from_rgb(0x8F, 0x32, 0x14),
                domain_workshop: Color32::from_rgb(0x4C, 0x1D, 0x95),
                domain_overview: Color32::from_rgb(0x06, 0x5F, 0x46),
                domain_resources: Color32::from_rgb(0x78, 0x35, 0x0F),
                domain_copilot: Color32::from_rgb(0x0E, 0x5A, 0x6D),
                domain_validation: Color32::from_rgb(0x9F, 0x12, 0x39),
            },
        ]
    })
}

impl TurnaPalette {
    pub fn is_dark(&self) -> bool {
        self.bg.r() < 128
    }

    /// Subtle opaque local background tint blended onto `base` (淡色局部背景区分).
    pub fn soft_surface(&self, accent: Color32) -> Color32 {
        soft_surface_tint(self.bg_surface, accent, self.is_dark())
    }

    /// Subtle opaque local header tint blended onto `bg_card_header`.
    pub fn soft_header(&self, accent: Color32) -> Color32 {
        soft_header_tint(self.bg_card_header, accent, self.is_dark())
    }

    /// Soft tinted chip/badge background blended onto the local surface.
    pub fn soft_chip_bg(&self, accent: Color32) -> Color32 {
        soft_chip_fill(self.bg_surface, accent, self.is_dark())
    }

    #[inline]
    pub fn for_mode(mode: ThemeMode) -> Self {
        palettes_table()[mode as usize]
    }
}

#[inline]
#[allow(dead_code)]
pub fn palette_for(mode: ThemeMode) -> &'static TurnaPalette {
    &palettes_table()[mode as usize]
}

pub fn soft_tint(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// Linearly blend `tint` onto opaque `base` with `ratio` in `0.0..=1.0`.
pub fn blend_color(base: Color32, tint: Color32, ratio: f32) -> Color32 {
    let t = ratio.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let r = (base.r() as f32 * inv + tint.r() as f32 * t).round() as u8;
    let g = (base.g() as f32 * inv + tint.g() as f32 * t).round() as u8;
    let b = (base.b() as f32 * inv + tint.b() as f32 * t).round() as u8;
    Color32::from_rgb(r, g, b)
}

/// Calm local surface tint for cards/blocks (replaces heavy colored stripes/blocks).
pub fn soft_surface_tint(base: Color32, accent: Color32, is_dark: bool) -> Color32 {
    blend_color(base, accent, if is_dark { 0.075 } else { 0.055 })
}

/// Whisper-soft local header band tint.
pub fn soft_header_tint(base: Color32, accent: Color32, is_dark: bool) -> Color32 {
    blend_color(base, accent, if is_dark { 0.085 } else { 0.06 })
}

/// Soft chip/tag background blended onto a local surface.
pub fn soft_chip_fill(base: Color32, accent: Color32, is_dark: bool) -> Color32 {
    blend_color(base, accent, if is_dark { 0.16 } else { 0.11 })
}

pub fn cefr_color(level: &str, dark: bool) -> Color32 {
    let t = level.trim();
    if t.eq_ignore_ascii_case("A1") {
        if dark {
            Color32::from_rgb(0x34, 0xD3, 0x99)
        } else {
            Color32::from_rgb(0x05, 0x96, 0x69)
        }
    } else if t.eq_ignore_ascii_case("A2") {
        if dark {
            Color32::from_rgb(0x2D, 0xD4, 0xBF)
        } else {
            Color32::from_rgb(0x0F, 0x76, 0x6E)
        }
    } else if t.eq_ignore_ascii_case("B1") {
        if dark {
            Color32::from_rgb(0x38, 0xBD, 0xF8)
        } else {
            Color32::from_rgb(0x02, 0x84, 0xC7)
        }
    } else if t.eq_ignore_ascii_case("B2") {
        if dark {
            Color32::from_rgb(0x81, 0x8C, 0xF8)
        } else {
            Color32::from_rgb(0x4F, 0x46, 0xE5)
        }
    } else if t.eq_ignore_ascii_case("C1") {
        if dark {
            Color32::from_rgb(0xA7, 0x8B, 0xFA)
        } else {
            Color32::from_rgb(0x7C, 0x3A, 0xED)
        }
    } else if t.eq_ignore_ascii_case("C2") {
        if dark {
            Color32::from_rgb(0xE8, 0x82, 0x5E)
        } else {
            Color32::from_rgb(0xC2, 0x57, 0x35)
        }
    } else if dark {
        Color32::from_rgb(0x94, 0xA3, 0xB8)
    } else {
        Color32::from_rgb(0x47, 0x55, 0x69)
    }
}

pub fn interaction_category_color(it: InteractionType, dark: bool) -> Color32 {
    match it {
        InteractionType::ShowWord
        | InteractionType::AnkiCard
        | InteractionType::AnkiHtmlCard
        | InteractionType::ImageRecall => {
            if dark {
                Color32::from_rgb(0x2D, 0xD4, 0xBF)
            } else {
                Color32::from_rgb(0x0F, 0x76, 0x6E)
            }
        }
        InteractionType::MultipleChoice
        | InteractionType::MultiSelect
        | InteractionType::ReadingMcq
        | InteractionType::ReadingTrueFalse => {
            if dark {
                Color32::from_rgb(0x38, 0xBD, 0xF8)
            } else {
                Color32::from_rgb(0x02, 0x84, 0xC7)
            }
        }
        InteractionType::ListenAndPick
        | InteractionType::ListenOnly
        | InteractionType::ReadAloud
        | InteractionType::Dictation => {
            if dark {
                Color32::from_rgb(0xA7, 0x8B, 0xFA)
            } else {
                Color32::from_rgb(0x7C, 0x3A, 0xED)
            }
        }
        InteractionType::FillBlank
        | InteractionType::TranslateSentence
        | InteractionType::TypeTheWord
        | InteractionType::ReorderSentence
        | InteractionType::ReadingShortAnswer => {
            if dark {
                Color32::from_rgb(0xF5, 0x9E, 0x0B)
            } else {
                Color32::from_rgb(0xB4, 0x53, 0x09)
            }
        }
    }
}

const THEME_MODE_KEY: &str = "turna_active_theme_mode";
const THEME_COMPACT_KEY: &str = "turna_active_theme_compact";

#[inline]
fn theme_mode_id() -> egui::Id {
    static ID: OnceLock<egui::Id> = OnceLock::new();
    *ID.get_or_init(|| egui::Id::unique(THEME_MODE_KEY))
}

#[inline]
fn theme_compact_id() -> egui::Id {
    static ID: OnceLock<egui::Id> = OnceLock::new();
    *ID.get_or_init(|| egui::Id::unique(THEME_COMPACT_KEY))
}

#[inline]
pub fn current_theme_mode(ctx: &Context) -> ThemeMode {
    ctx.data(|d| d.get_temp::<ThemeMode>(theme_mode_id()))
        .unwrap_or_else(|| {
            if ctx.global_style().visuals.dark_mode {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            }
        })
}

#[inline]
pub fn current_theme_compact(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(theme_compact_id()))
        .unwrap_or(false)
}

#[inline]
pub fn palette(ctx: &Context) -> TurnaPalette {
    TurnaPalette::for_mode(current_theme_mode(ctx))
}

#[allow(dead_code)]
pub fn apply_theme(ctx: &Context, mode: ThemeMode) {
    apply_theme_with_density(ctx, mode, false);
}

pub fn apply_theme_with_density(ctx: &Context, mode: ThemeMode, compact: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(theme_mode_id(), mode);
        d.insert_temp(theme_compact_id(), compact);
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
    visuals.code.bg_color = p.bg_input;
    visuals.override_text_color = Some(p.text);
    visuals.hyperlink_color = p.accent_text;
    visuals.warn_fg_color = p.warn;
    visuals.error_fg_color = p.danger;

    // Crisp, calm selection & focus ring
    visuals.selection.bg_fill = p.bg_selected;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);

    // Refined widget radii & borders (6px controls, 10px windows/menus)
    let r6 = CornerRadius::same(6);
    let r10 = CornerRadius::same(10);
    visuals.window_corner_radius = r10;
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(if mode.is_dark() { 96 } else { 24 }),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(if mode.is_dark() { 80 } else { 20 }),
    };

    visuals.widgets.noninteractive.bg_fill = p.bg_surface;
    visuals.widgets.noninteractive.weak_bg_fill = p.bg_surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.noninteractive.corner_radius = r6;

    visuals.widgets.inactive.bg_fill = p.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = p.bg_surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.inactive.corner_radius = r6;

    visuals.widgets.hovered.bg_fill = p.bg_hover;
    visuals.widgets.hovered.weak_bg_fill = p.bg_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.hovered.corner_radius = r6;

    visuals.widgets.active.bg_fill = p.bg_selected;
    visuals.widgets.active.weak_bg_fill = p.bg_selected;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.active.corner_radius = r6;

    visuals.widgets.open.bg_fill = p.bg_hover;
    visuals.widgets.open.weak_bg_fill = p.bg_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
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
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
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

    ctx.set_theme(if mode.is_dark() {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    ctx.all_styles_mut(|s| *s = style.clone());
}

/// Apply user UI zoom factor (0.8..=1.5) cleanly on top of native OS HiDPI scaling.
/// Uses `Context::set_zoom_factor` rather than `set_pixels_per_point` so OS DPI scaling is preserved.
pub fn apply_ui_scale(ctx: &Context, ui_scale: f32) {
    let clamped = ui_scale.clamp(0.8, 1.5);
    ctx.set_zoom_factor(clamped);
}

/// Read system CJK proportional font + dedicated monospace code font bytes into a
/// `FontDefinitions` struct (pure file I/O; safe to run on a background thread during startup).
pub fn load_cjk_font_definitions() -> FontDefinitions {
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

    fonts
}

/// Load a system CJK proportional font + dedicated monospace code font so Chinese UI copy,
/// Turkish diacritics (`ı/İ/ş/ğ/ü/ç/ö`), and JSON code render crisply.
#[allow(dead_code)]
pub fn install_cjk_fonts(ctx: &Context) {
    ctx.set_fonts(load_cjk_font_definitions());
}
