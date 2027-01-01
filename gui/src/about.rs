//! The page about the app, with the licences of everything in it.

use eframe::egui::{
    Align, CollapsingHeader, Key, Label, Layout, RichText, Role, ScrollArea, TextWrapMode, Ui,
    WidgetInfo,
};
use lgtv::licences::{self, Library};

use crate::{
    NAME, VERSION,
    update::{self, Update},
};

/// Draw the button that opens the page and return whether it was clicked.
pub fn button(ui: &mut Ui) -> bool {
    let name = "About and licences";
    let button = ui.button("?").on_hover_text(name);
    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    button.clicked()
}

/// Draw the page and return whether to close it.
pub fn show(ui: &mut Ui, libraries: &[Library], update: &Update) -> bool {
    ui.add_space(12.0);
    let close = ui
        .horizontal(|ui| {
            ui.label(RichText::new(NAME).size(22.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.button("Close").clicked()
            })
            .inner
        })
        .inner;
    ui.weak(format!("Version {VERSION}"));
    match update {
        Update::None => {}
        Update::Ready(ready) => {
            ui.label(format!(
                "Version {} takes over when you quit.",
                ready.version
            ));
        }
        Update::Failed { version, reason } => {
            ui.label(format!(
                "Version {version} is out, but could not be installed: {reason}."
            ));
            ui.label("You can download it yourself from:");
            ui.add(Label::new(update::PAGE).selectable(true));
        }
    }
    ui.label("An independent project, not made or endorsed by LG or Sonos.");
    ui.add_space(8.0);

    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        header(format!("{NAME} licence")).show(ui, |ui| text(ui, licences::OWN));
        ui.add_space(12.0);
        ui.strong("Other software inside");
        ui.label(format!(
            "{NAME} is built with these {} libraries and fonts. Choose one to see its licence. \
             Some are only in the Mac, Windows or Linux version.",
            libraries.len()
        ));
        ui.add_space(4.0);
        for library in libraries {
            header(library.name).show(ui, |ui| {
                if !library.origin.is_empty() {
                    ui.add(Label::new(RichText::new(library.origin).weak()).selectable(true));
                }
                for licence in &library.licences {
                    ui.strong(licence.name);
                    text(ui, licence.text);
                }
            });
        }
    });
    close || ui.input(|input| input.key_pressed(Key::Escape))
}

fn header(title: impl Into<String>) -> CollapsingHeader<'static> {
    CollapsingHeader::new(title.into()).wrap_mode(TextWrapMode::Truncate)
}

fn text(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text.trim_end()).small()).selectable(true));
    ui.add_space(8.0);
}
