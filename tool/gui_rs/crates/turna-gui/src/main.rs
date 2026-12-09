mod app;
mod dialogs;
mod icons;
mod media_player;
mod settings;
mod theme;
mod ui_kit;
mod views;
mod workspace;

use std::path::PathBuf;

use app::TurnaEditorApp;
use settings::AppSettings;

fn main() -> eframe::Result<()> {
    let mut initial_dir: Option<PathBuf> = None;
    let mut use_cli_validator = false;
    for arg in std::env::args().skip(1) {
        if arg == "--cli-validator" {
            use_cli_validator = true;
        } else if initial_dir.is_none() {
            initial_dir = Some(PathBuf::from(arg));
        }
    }

    let saved_settings = AppSettings::load();

    let init_w = saved_settings.window_width.clamp(920.0, 2560.0);
    let init_h = saved_settings.window_height.clamp(600.0, 1600.0);
    let mut vp = egui::ViewportBuilder::default()
        .with_title("Turna Course Editor (Rust)")
        .with_inner_size([init_w, init_h])
        .with_min_inner_size([920.0, 600.0])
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

    eframe::run_native(
        "Turna Course Editor (Rust)",
        native_options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install_cjk_fonts(&cc.egui_ctx);
            theme::apply_theme_with_density(
                &cc.egui_ctx,
                saved_settings.theme_mode(),
                saved_settings.is_compact(),
            );
            if (saved_settings.ui_scale - 1.0).abs() > 0.01 {
                cc.egui_ctx.set_pixels_per_point(saved_settings.ui_scale);
            }
            Ok(Box::new(TurnaEditorApp::new(
                initial_dir,
                saved_settings,
                use_cli_validator,
            )))
        }),
    )
}
