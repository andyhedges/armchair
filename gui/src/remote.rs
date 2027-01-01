//! The on-screen remote, with a touchpad and a way to type on the TV.

use eframe::egui::{
    Align2, Button, Color32, CornerRadius, CursorIcon, FontId, Key, Rect, Role, ScrollArea, Sense,
    Shape, Stroke, TextEdit, Ui, Vec2, WidgetInfo, vec2,
};

use crate::worker::Command;

/// The width from which the remote is shown in two columns.
const WIDE: f32 = 720.0;
const PAD_HEIGHT: f32 = 170.0;
/// How far to scroll on the touchpad for one notch of a mouse wheel on the TV.
const NOTCH: f32 = 40.0;

/// What a button shows. The bundled font has no arrows, so they are drawn,
/// pointing in the given direction.
enum Face {
    Name,
    Arrow(Vec2),
    Color(Color32),
}

/// Something to click: what it shows, its name, and what it does.
type Item = (Face, &'static str, Command);

#[derive(Default)]
pub struct Remote {
    /// What has been typed since the text field was last entered.
    typed: String,
    /// Movement and scrolling too small to send so far.
    moved: Vec2,
    scrolled: f32,
}

impl Remote {
    /// Draw the remote and return whether to look for a different TV.
    pub fn show(&mut self, ui: &mut Ui, send: &dyn Fn(Command)) -> bool {
        keys(ui, send);
        ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                if ui.available_width() >= WIDE {
                    ui.columns(2, |columns| {
                        buttons(&mut columns[0], send);
                        self.extras(&mut columns[1], send);
                    });
                } else {
                    buttons(ui, send);
                    ui.add_space(12.0);
                    self.extras(ui, send);
                }
                ui.add_space(8.0);
                ui.vertical_centered(|ui| {
                    ui.weak("On this tab, the arrow and number keys, Return and Delete work too.");
                    ui.add_space(4.0);
                    ui.button("Use a different TV…").clicked()
                })
                .inner
            })
            .inner
    }

    fn extras(&mut self, ui: &mut Ui, send: &dyn Fn(Command)) {
        self.typing(ui, send);
        self.touchpad(ui, send);
        ui.add_space(12.0);
        let number = |name| Some((Face::Name, name, Command::Press(name)));
        for row in [
            ["1", "2", "3"].map(number),
            ["4", "5", "6"].map(number),
            ["7", "8", "9"].map(number),
            [None, number("0"), None],
        ] {
            button_row(ui, 36.0, 104.0, row, send);
        }
        ui.add_space(12.0);
        let row = [
            ("Red", "RED", Color32::from_rgb(0xe5, 0x48, 0x4d)),
            ("Green", "GREEN", Color32::from_rgb(0x3f, 0xb9, 0x50)),
            ("Yellow", "YELLOW", Color32::from_rgb(0xf2, 0xcc, 0x3a)),
            ("Blue", "BLUE", Color32::from_rgb(0x4a, 0x90, 0xf0)),
        ];
        let row = row
            .map(|(name, button, color)| Some((Face::Color(color), name, Command::Press(button))));
        button_row(ui, 36.0, 80.0, row, send);
    }

    /// A text field that types on the TV as it is typed in.
    fn typing(&mut self, ui: &mut Ui, send: &dyn Fn(Command)) {
        let before = self.typed.clone();
        let field = TextEdit::singleline(&mut self.typed)
            .hint_text("Type here once a text box is open on the TV")
            .desired_width(f32::INFINITY);
        let field = ui.add(field).on_hover_text(
            "Choose a text box on the TV first, so that its keyboard appears. What you type here \
             then appears there, and Return confirms it.",
        );
        let (mut delete, text) = edit(&before, &self.typed);
        // There may be text on the TV that was not typed here.
        if before.is_empty()
            && field.has_focus()
            && ui.input(|input| input.key_pressed(Key::Backspace))
        {
            delete = 1;
        }
        if delete > 0 || !text.is_empty() {
            send(Command::Type {
                delete,
                text: text.to_owned(),
            });
        }
        if field.lost_focus() {
            // By the next time, a different text box may be open on the TV.
            self.typed.clear();
            if ui.input(|input| input.key_pressed(Key::Enter)) {
                send(Command::EnterText);
                field.request_focus();
            }
        }
    }

    fn touchpad(&mut self, ui: &mut Ui, send: &dyn Fn(Command)) {
        let size = vec2(ui.available_width(), PAD_HEIGHT);
        let (rect, pad) = ui.allocate_exact_size(size, Sense::click_and_drag());
        pad.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Touchpad"));
        let visuals = ui.style().interact(&pad);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(12), visuals.weak_bg_fill);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Drag to move the pointer\nClick to choose  ·  Scroll to scroll",
            FontId::proportional(13.0),
            ui.visuals().weak_text_color(),
        );

        // The TV speeds up its pointer by itself, as computers do.
        self.moved += pad.drag_delta();
        let (dx, dy) = (self.moved.x.trunc(), self.moved.y.trunc());
        if (dx, dy) != (0.0, 0.0) {
            self.moved -= vec2(dx, dy);
            send(Command::Move(dx as i32, dy as i32));
        }
        if pad.clicked() {
            pad.surrender_focus();
            send(Command::Click);
        }
        if pad.contains_pointer() {
            // Take the scrolling, so that the remote itself stays where it is.
            self.scrolled += ui.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta.y));
            let notches = (self.scrolled / NOTCH).trunc();
            if notches != 0.0 {
                self.scrolled -= notches * NOTCH;
                send(Command::Scroll(notches as i32));
            }
        }
        pad.on_hover_cursor(CursorIcon::Crosshair);
    }
}

/// How to turn one text into another by deleting from its end and adding to it.
fn edit<'a>(from: &str, to: &'a str) -> (usize, &'a str) {
    let same = from.chars().zip(to.chars()).take_while(|(a, b)| a == b);
    let same: usize = same.map(|(c, _)| c.len_utf8()).sum();
    (from[same..].chars().count(), &to[same..])
}

fn buttons(ui: &mut Ui, send: &dyn Fn(Command)) {
    let press = Command::Press;
    let arrow = |name, x, y, button| Some((Face::Arrow(vec2(x, y)), name, press(button)));
    for row in [
        [None, arrow("Up", 0.0, -1.0, "UP"), None],
        [
            arrow("Left", -1.0, 0.0, "LEFT"),
            Some((Face::Name, "OK", press("ENTER"))),
            arrow("Right", 1.0, 0.0, "RIGHT"),
        ],
        [None, arrow("Down", 0.0, 1.0, "DOWN"), None],
    ] {
        button_row(ui, 56.0, 72.0, row, send);
    }
    ui.add_space(12.0);
    for row in [
        [
            ("Back", press("BACK")),
            ("Home", press("HOME")),
            ("Exit", press("EXIT")),
        ],
        [
            ("Info", press("INFO")),
            ("Settings", press("MENU")),
            ("Subtitles", press("CC")),
        ],
        [
            ("Channel −", press("CHANNELDOWN")),
            ("Channel +", press("CHANNELUP")),
            ("TV guide", press("GUIDE")),
        ],
        [
            ("Play", Command::Media("play")),
            ("Pause", Command::Media("pause")),
            ("Stop", Command::Media("stop")),
        ],
    ] {
        button_row(ui, 36.0, 104.0, row.map(named), send);
    }
    for row in [
        [
            ("Rewind", Command::Media("rewind")),
            ("Fast forward", Command::Media("fastForward")),
        ],
        [
            ("Picture off", Command::Screen(false)),
            ("Picture on", Command::Screen(true)),
        ],
    ] {
        button_row(ui, 36.0, 160.0, row.map(named), send);
    }
}

fn named((name, command): (&'static str, Command)) -> Option<Item> {
    Some((Face::Name, name, command))
}

/// A centred row of buttons, or gaps.
fn button_row<const N: usize>(
    ui: &mut Ui,
    height: f32,
    width: f32,
    buttons: [Option<Item>; N],
    send: &dyn Fn(Command),
) {
    let gap = ui.spacing().item_spacing.x;
    let total = N as f32 * (width + gap) - gap;
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
        for button in buttons {
            let size = vec2(width, height);
            let Some((face, name, command)) = button else {
                ui.allocate_exact_size(size, Sense::hover());
                continue;
            };
            let text = if matches!(face, Face::Arrow(_)) {
                ""
            } else {
                name
            };
            let response = ui.add_sized(size, Button::new(text));
            let rect = response.rect;
            match face {
                Face::Name => {}
                Face::Arrow(direction) => {
                    let color = ui.style().interact(&response).text_color();
                    let tip = rect.center() + 7.0 * direction;
                    let base = rect.center() - 5.0 * direction;
                    let side = 9.0 * direction.rot90();
                    let points = vec![tip, base + side, base - side];
                    ui.painter()
                        .add(Shape::convex_polygon(points, color, Stroke::NONE));
                }
                Face::Color(color) => {
                    let bar = Rect::from_center_size(
                        rect.center_bottom() - vec2(0.0, 5.0),
                        vec2(width - 28.0, 3.0),
                    );
                    ui.painter().rect_filled(bar, CornerRadius::same(2), color);
                }
            }
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            if response.clicked() {
                // Otherwise the arrow keys would move between buttons.
                response.surrender_focus();
                send(command);
            }
        }
    });
}

/// Use the keyboard as a remote, unless something is being typed.
pub fn keys(ui: &Ui, send: &dyn Fn(Command)) {
    if ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    for (key, button) in [
        (Key::ArrowUp, "UP"),
        (Key::ArrowDown, "DOWN"),
        (Key::ArrowLeft, "LEFT"),
        (Key::ArrowRight, "RIGHT"),
        (Key::Enter, "ENTER"),
        (Key::Backspace, "BACK"),
        (Key::Num0, "0"),
        (Key::Num1, "1"),
        (Key::Num2, "2"),
        (Key::Num3, "3"),
        (Key::Num4, "4"),
        (Key::Num5, "5"),
        (Key::Num6, "6"),
        (Key::Num7, "7"),
        (Key::Num8, "8"),
        (Key::Num9, "9"),
    ] {
        if ui.input(|input| input.key_pressed(key)) {
            send(Command::Press(button));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_was_edited() {
        for (from, to, delete, add) in [
            ("", "a", 0, "a"),
            ("ca", "cat", 0, "t"),
            ("cat", "ca", 1, ""),
            ("cat", "cut", 2, "ut"),
            ("café", "cafe", 1, "e"),
            ("same", "same", 0, ""),
            ("cat", "", 3, ""),
        ] {
            assert_eq!(edit(from, to), (delete, add), "{from} to {to}");
        }
    }
}
