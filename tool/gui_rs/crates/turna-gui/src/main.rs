mod app;
mod dialogs;
mod settings;
mod theme;
mod views;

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

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Turna Course Editor (Rust)")
            .with_inner_size([1360.0, 840.0])
            .with_min_inner_size([920.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Turna Course Editor (Rust)",
        native_options,
        Box::new(move |cc| {
            theme::install_cjk_fonts(&cc.egui_ctx);
            theme::apply_theme(&cc.egui_ctx, saved_settings.theme_mode());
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
