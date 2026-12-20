#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod dialogs;
mod i18n;
mod icons;
mod media_player;
mod perf_hud;
mod recovery;
mod settings;
mod theme;
mod ui_kit;
mod views;
mod workspace;

use std::io::Write;
use std::path::PathBuf;

use app::TurnaEditorApp;
use settings::AppSettings;

fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_dir = directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".turna_var"));
        let _ = std::fs::create_dir_all(&log_dir);
        let log_path = log_dir.join("app.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
            let _ = writeln!(f, "[{ts}] PANIC: {info}");
        }
        prev(info);
    }));
}

fn main() -> eframe::Result<()> {
    install_panic_hook();

    let mut initial_dir: Option<PathBuf> = None;
    let mut use_cli_validator = false;
    let mut gallery_mode = false;
    let mut perf_hud_mode = false;
    for arg in std::env::args().skip(1) {
        if arg == "--cli-validator" {
            use_cli_validator = true;
        } else if arg == "--gallery" {
            gallery_mode = true;
        } else if arg == "--perf-hud" {
            perf_hud_mode = true;
        } else if initial_dir.is_none() {
            initial_dir = Some(PathBuf::from(arg));
        }
    }

    let saved_settings = AppSettings::load();

    let init_w = saved_settings.window_width.clamp(520.0, 2560.0);
    let init_h = saved_settings.window_height.clamp(400.0, 1600.0);
    let mut vp = egui::ViewportBuilder::default()
        .with_title(if gallery_mode {
            "Turna UI Kit Gallery"
        } else {
            "Turna Course Editor"
        })
        .with_inner_size([init_w, init_h])
        .with_min_inner_size([480.0, 360.0])
        .with_maximized(saved_settings.window_maximized);
    if let (Some(x), Some(y)) = (saved_settings.window_pos_x, saved_settings.window_pos_y) {
        if x.is_finite() && y.is_finite() && x > -2000.0 && y > -2000.0 && x < 6000.0 && y < 4000.0 {
            vp = vp.with_position([x, y]);
        }
    }
    let native_options = eframe::NativeOptions {
        viewport: vp,
        ..Default::default()
    };

    // Overlap heavy system CJK + monospace font file reads (~20MB on Windows) with native
    // window/GL context creation and TurnaEditorApp initialization so frame 1 renders crisp CJK
    // glyphs with zero FOUT flicker and shorter cold startup latency.
    let font_loader = std::thread::spawn(theme::load_cjk_font_definitions);

    eframe::run_native(
        "Turna Course Editor",
        native_options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::apply_theme_with_density(
                &cc.egui_ctx,
                saved_settings.theme_mode(),
                saved_settings.is_compact(),
            );
            theme::apply_ui_scale(&cc.egui_ctx, saved_settings.ui_scale);
            let mut app = TurnaEditorApp::new(initial_dir, saved_settings, use_cli_validator);
            if gallery_mode {
                app.enable_gallery_mode();
            }
            if perf_hud_mode {
                app.enable_perf_hud();
            }
            if let Ok(fonts) = font_loader.join() {
                cc.egui_ctx.set_fonts(fonts);
            } else {
                theme::install_cjk_fonts(&cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
}
