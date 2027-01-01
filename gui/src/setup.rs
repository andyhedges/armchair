//! The screen for finding a TV and pairing with it.

use eframe::egui::{
    Align, Button, Frame, Key, Layout, RichText, Role, ScrollArea, Spinner, TextEdit, Ui,
    WidgetInfo,
};
use lgtv::discovery::Tv;

use crate::{
    NAME,
    worker::{Command, Pairing, Search, State},
};

/// Draw the screen and return what to do next, if anything.
pub fn show(ui: &mut Ui, state: &mut State, address: &mut String) -> Option<Command> {
    ui.add_space(12.0);
    ui.label(RichText::new("Set up your TV").size(22.0).strong());
    if let Some(pairing) = &state.setup.pairing {
        waiting(ui, pairing);
        return None;
    }
    ui.label("Turn the TV on and have its own remote ready.");
    ui.add_space(8.0);

    let mut command = None;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let current = state.setup.current.as_deref();
        match &state.setup.search {
            Search::NotYet => {
                state.setup.search = Search::Running;
                command = Some(Command::FindTvs);
            }
            Search::Running => {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new());
                    ui.label("Looking for TVs on your network…");
                });
            }
            Search::Done(tvs) => {
                for tv in tvs {
                    let is_current = current == Some(tv.ip.to_string().as_str());
                    if tv_row(ui, tv, is_current) {
                        command = Some(Command::Pair(tv.ip.to_string()));
                    }
                }
                if tvs.is_empty() {
                    nothing_found(ui);
                }
                if ui.button("Search again").clicked() {
                    state.setup.search = Search::NotYet;
                }
            }
        }

        ui.add_space(16.0);
        ui.separator();
        ui.add_space(4.0);
        ui.strong("Not listed?");
        ui.label("Type the TV's IP address, which is in its network settings.");
        ui.horizontal(|ui| {
            let field = TextEdit::singleline(address).hint_text("192.168.1.20");
            let field = ui.add(field.desired_width(180.0));
            let entered = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            let host = address.trim();
            let button = ui.add_enabled(!host.is_empty(), Button::new("Pair"));
            if !host.is_empty() && (entered || button.clicked()) {
                command = Some(Command::Pair(host.to_owned()));
            }
        });

        if current.is_some() {
            ui.add_space(16.0);
            if ui.button("Keep using the current TV").clicked() {
                state.setup.is_open = false;
                state.error = None;
            }
        }
    });
    command
}

fn waiting(ui: &mut Ui, pairing: &Pairing) {
    ui.add_space(24.0);
    ui.horizontal(|ui| {
        ui.add(Spinner::new());
        ui.strong(match pairing {
            Pairing::Connecting(host) => format!("Connecting to {host}…"),
            Pairing::Prompted => "Look at the TV".into(),
        });
    });
    if matches!(pairing, Pairing::Prompted) {
        ui.add_space(8.0);
        ui.label("It is asking whether to allow a connection. Accept with the TV's own remote.");
        ui.add_space(8.0);
        ui.weak("The TV waits for about 2 minutes. To cancel, decline the request on the TV.");
    }
}

/// Returns whether to pair with this TV.
fn tv_row(ui: &mut Ui, tv: &Tv, is_current: bool) -> bool {
    let name = tv.name.as_deref().unwrap_or("Unnamed TV");
    Frame::group(ui.style())
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.strong(name);
                    let note = if is_current { "  ·  in use now" } else { "" };
                    ui.weak(format!("{}{note}", tv.ip));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if is_current { "Pair again" } else { "Pair" };
                    let button = ui.button(label);
                    button.widget_info(|| {
                        WidgetInfo::labeled(Role::Button, true, format!("{label}: {name}"))
                    });
                    button.clicked()
                })
                .inner
            })
            .inner
        })
        .inner
}

fn nothing_found(ui: &mut Ui) {
    ui.strong("No TV found");
    ui.label("Check that:");
    ui.label("•  the TV is on, not in standby");
    ui.label("•  it is on the same network as this computer");
    if cfg!(target_os = "macos") {
        ui.label(format!(
            "•  {NAME} is allowed in System Settings, under Privacy & Security, then Local Network"
        ));
    } else {
        ui.label(format!("•  no firewall is blocking {NAME}"));
    }
    ui.add_space(4.0);
}
