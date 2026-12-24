#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod desktop;
mod discovery;
mod i18n;
mod keystore;
mod platform;
mod router;
mod session;
mod settings;
mod transfer;
mod ui;
mod wire;

fn version_label() -> String {
    concat!("v", env!("CARGO_PKG_VERSION")).replacen('-', ".", 1)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // eframe otherwise replaces the Dock and taskbar icon with its own at startup.
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/MouseAnywhere.png"))
        .expect("invalid bundled MouseAnywhere icon");
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_icon(icon)
        .with_title(format!("MouseAnywhere {}", version_label()))
        .with_inner_size([958.0, 406.0])
        .with_min_inner_size([856.0, 380.0]);
    #[cfg(target_os = "linux")]
    ui::linux::run(viewport)?;
    #[cfg(not(target_os = "linux"))]
    eframe::run_native(
        "MouseAnywhere",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)))),
    )?;
    Ok(())
}
