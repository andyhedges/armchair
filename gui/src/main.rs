// Without this, Windows opens a terminal next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::env;

use eframe::{
    egui::{IconData, ViewportBuilder},
    icon_data,
};
use lgtv_gui::{NAME, VERSION, app, worker};

fn main() -> eframe::Result {
    // An update is tried out with this before it is installed.
    if env::args().nth(1).as_deref() == Some("--version") {
        println!("{VERSION}");
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(format!("{NAME} {VERSION}"))
            .with_inner_size([app::TIMELINE_WIDTH, 720.0])
            .with_min_inner_size([360.0, 480.0])
            .with_icon(icon())
            // Linux uses this to match the window to its menu entry. It also
            // names the folder where the window's size and view are saved.
            .with_app_id("armchair-remote"),
        ..Default::default()
    };
    eframe::run_native(
        NAME,
        options,
        Box::new(|cc| {
            app::set_style(&cc.egui_ctx);
            let (state, commands) = worker::start(&cc.egui_ctx);
            let view = cc.storage.map(app::View::load).unwrap_or_default();
            Ok(Box::new(app::App::new(state, commands, view)))
        }),
    )
}

/// Rendered from `assets/icon.svg`.
fn icon() -> IconData {
    let png = include_bytes!("../assets/icon.png");
    icon_data::from_png_bytes(png).expect("the built-in icon is a valid image")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_valid() {
        let icon = icon();
        assert_eq!((icon.width, icon.height), (1024, 1024));
    }
}
