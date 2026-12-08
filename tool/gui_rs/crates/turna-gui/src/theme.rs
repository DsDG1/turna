//! Turna brand theme and CJK font bootstrap for egui.
//!
//! Mirrors `tool/gui/src/theme_tokens.py` (ADR 0033).

use std::fs;
use std::path::Path;

use egui::{Color32, Context, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

#[allow(dead_code)]
pub const BRAND_NAVY: Color32 = Color32::from_rgb(0x19, 0x32, 0x4A);
pub const BRAND_TEAL: Color32 = Color32::from_rgb(0x1F, 0x72, 0x7E);
pub const BRAND_TEAL_LIGHT: Color32 = Color32::from_rgb(0x2F, 0x7F, 0x8E);
#[allow(dead_code)]
pub const BRAND_SKY: Color32 = Color32::from_rgb(0x4A, 0x95, 0xA8);
pub const BRAND_REED: Color32 = Color32::from_rgb(0x78, 0xC7, 0xB8);
#[allow(dead_code)]
pub const BRAND_CLAY: Color32 = Color32::from_rgb(0xB8, 0x5C, 0x3F);
pub const DANGER_RED: Color32 = Color32::from_rgb(0xDC, 0x26, 0x26);
pub const WARN_AMBER: Color32 = Color32::from_rgb(0xD9, 0x77, 0x06);
pub const SUCCESS_GREEN: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    #[allow(dead_code)]
    pub fn toggle(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
}

pub fn apply_theme(ctx: &Context, mode: ThemeMode) {
    let mut visuals = match mode {
        ThemeMode::Dark => {
            let mut v = Visuals::dark();
            v.panel_fill = Color32::from_rgb(0x12, 0x1A, 0x21);
            v.window_fill = Color32::from_rgb(0x16, 0x20, 0x28);
            v.extreme_bg_color = Color32::from_rgb(0x0D, 0x13, 0x18);
            v.selection.bg_fill = BRAND_TEAL;
            v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
            v.hyperlink_color = BRAND_REED;
            v
        }
        ThemeMode::Light => {
            let mut v = Visuals::light();
            v.panel_fill = Color32::from_rgb(0xF6, 0xF8, 0xFA);
            v.window_fill = Color32::WHITE;
            v.selection.bg_fill = BRAND_TEAL;
            v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
            v.hyperlink_color = BRAND_TEAL;
            v
        }
    };
    visuals.widgets.active.bg_fill = BRAND_TEAL_LIGHT;
    ctx.set_visuals(visuals);
}

/// Load a system CJK font so Chinese UI copy and Turkish diacritics render cleanly.
pub fn install_cjk_fonts(ctx: &Context) {
    let candidates = [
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

    for path_str in candidates {
        let path = Path::new(path_str);
        if path.is_file() {
            if let Ok(bytes) = fs::read(path) {
                let mut fonts = FontDefinitions::default();
                fonts.font_data.insert(
                    "system_cjk".to_owned(),
                    FontData::from_owned(bytes).into(),
                );
                fonts
                    .families
                    .entry(FontFamily::Proportional)
                    .or_default()
                    .push("system_cjk".to_owned());
                fonts
                    .families
                    .entry(FontFamily::Monospace)
                    .or_default()
                    .push("system_cjk".to_owned());
                ctx.set_fonts(fonts);
                break;
            }
        }
    }
}
