#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cleaner;
mod config;
mod format;
mod registry;
mod ui;
mod uninstaller;
mod win_util;

use app::LiteCleanerApp;
use ui::icons::window_icon;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("LiteCleaner")
            .with_icon(window_icon())
            .with_inner_size([980.0, 620.0])
            .with_min_inner_size([760.0, 500.0]),
        ..Default::default()
    };

    eframe::run_native(
        "LiteCleaner",
        options,
        Box::new(|cc| Ok(Box::new(LiteCleanerApp::new(cc)))),
    )
}
