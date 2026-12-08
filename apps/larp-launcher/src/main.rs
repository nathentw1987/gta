#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod theme;
mod ui;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([920.0, 620.0])
            .with_title("LarpCity Launcher")
            .with_icon(theme::generate_app_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "LarpCity Launcher",
        options,
        Box::new(|cc| {
            theme::apply_theme(&cc.egui_ctx);
            Ok(Box::new(ui::LauncherApp::new()))
        }),
    )
}
