#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod platform;
mod router;
mod session;
mod settings;
mod transfer;
mod ui;
mod wire;

const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(format!("MouseAnywhere {VERSION}"))
            .with_inner_size([958.0, 724.0])
            .with_min_inner_size([856.0, 610.0]),
        ..Default::default()
    };
    eframe::run_native(
        "MouseAnywhere",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)))),
    )
}
