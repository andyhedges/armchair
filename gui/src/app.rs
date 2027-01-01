//! The window.

use std::{env, fs, path::PathBuf, sync::mpsc::Sender, time::Instant};

use anyhow::{Context as _, Result};
use eframe::{
    Storage,
    egui::{
        self, Align, Align2, Button, CentralPanel, Color32, Context, CornerRadius, DragValue,
        FontId, Key, Layout, Panel, Pos2, ProgressBar, Rect, Response, RichText, Role, ScrollArea,
        Sense, Shape, Spinner, Stroke, TextEdit, TextureHandle, Ui, Vec2, ViewportCommand,
        WidgetInfo, pos2,
        text::{LayoutJob, TextWrapping},
        vec2,
    },
};
use lgtv::{
    Volume,
    guide::{Channel, Time},
    licences::{self, Library},
    screenshot::Screenshot,
};
use serde::{Deserialize, Serialize};

use crate::{
    about, cache, setup,
    timeline::Timeline,
    worker::{Command, Link, Listing, Search, Shared, State},
};

const ROW_HEIGHT: f32 = 46.0;
const LOGO_SIZE: Vec2 = vec2(60.0, 34.0);
/// Many logos have white parts, so they need a dark background.
const LOGO_BACKGROUND: Color32 = Color32::from_rgb(27, 27, 27);
const ICON_SIZE: f32 = 28.0;
/// How wide the window should be for the timeline.
pub const TIMELINE_WIDTH: f32 = 1000.0;
/// What the view is saved as.
const VIEW_KEY: &str = "view";

/// What the window is showing. It opens in the same view the next time.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct View {
    pub tab: Tab,
    /// Whether the guide is a timeline, not a list.
    pub as_timeline: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            tab: Tab::Guide,
            as_timeline: true,
        }
    }
}

impl View {
    pub fn load(storage: &dyn Storage) -> Self {
        eframe::get_value(storage, VIEW_KEY).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum Tab {
    Guide,
    Remote,
    Screen,
    Apps,
}

/// What a button on the remote shows. The bundled font has no arrows, so they
/// are drawn, pointing in the given direction.
enum Face {
    Text(&'static str),
    Arrow(Vec2),
}

pub struct App {
    shared: Shared,
    commands: Sender<Command>,
    view: View,
    search: String,
    timeline: Timeline,
    /// What is typed as the address of a TV to pair with.
    address: String,
    /// What to list on the page about the app, while that is open.
    about: Option<Vec<Library>>,
    /// Where the last picture was saved.
    saved: Option<Result<PathBuf>>,
}

pub fn set_style(ctx: &Context) {
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 7.0);
        style.spacing.interact_size.y = 30.0;
        style.visuals.weak_text_alpha = 0.8;
        // Labels are for reading; selecting them gets in the way of clicking.
        style.interaction.selectable_labels = false;
        for widget in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
        ] {
            widget.corner_radius = CornerRadius::same(8);
        }
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn save(&mut self, storage: &mut dyn Storage) {
        eframe::set_value(storage, VIEW_KEY, &self.view);
        // Without a saved guide, the app only takes longer to show one.
        let _ = cache::save(&mut self.shared.lock());
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

impl App {
    pub fn new(shared: Shared, commands: Sender<Command>, view: View) -> Self {
        Self {
            shared,
            commands,
            view,
            search: String::new(),
            timeline: Timeline::default(),
            address: String::new(),
            about: None,
            saved: None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let shared = self.shared.clone();
        let state = &mut *shared.lock();

        if let Some(libraries) = &self.about {
            message(ui, state);
            let page = CentralPanel::default().show(ui, |ui| about::show(ui, libraries));
            if page.inner {
                self.about = None;
            }
            return;
        }

        if state.link == Link::Unpaired || state.setup.is_open {
            message(ui, state);
            CentralPanel::default().show(ui, |ui| {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Set up your TV").size(22.0).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.about_button(ui);
                    });
                });
                if let Some(command) = setup::show(ui, state, &mut self.address) {
                    self.send(command);
                }
            });
            return;
        }

        // The last known guide is useful even before the TV answers.
        let has_guide = !state.guide.is_empty();
        let shows_guide = has_guide && self.view.tab == Tab::Guide;
        Panel::top("header").show(ui, |ui| {
            ui.add_space(6.0);
            self.header(ui, state);
            if state.link == Link::Off && shows_guide {
                ui.horizontal(|ui| {
                    ui.weak("The TV is off, or not on this network.");
                    if ui.button("Find my TV…").clicked() {
                        open_setup(state);
                    }
                });
            }
            if state.link == Link::On || (state.link == Link::Connecting && has_guide) {
                self.volume(ui, state);
                ui.columns(4, |columns| {
                    for (ui, (tab, name)) in columns.iter_mut().zip([
                        (Tab::Guide, "Guide"),
                        (Tab::Remote, "Remote"),
                        (Tab::Screen, "Screen"),
                        (Tab::Apps, "Apps"),
                    ]) {
                        ui.vertical_centered_justified(|ui| {
                            ui.selectable_value(&mut self.view.tab, tab, name);
                        });
                    }
                });
            }
            ui.add_space(6.0);
        });

        message(ui, state);
        CentralPanel::default().show(ui, |ui| match state.link {
            Link::Connecting | Link::Off if shows_guide => self.guide(ui, state),
            Link::Connecting => notice(ui, "Connecting to the TV…"),
            Link::Unpaired => {}
            Link::Off => {
                notice(ui, "The TV is off, or not on this network.");
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    ui.weak(format!("{} will connect when it comes on.", crate::NAME));
                    ui.add_space(16.0);
                    ui.weak("If it is already on, its address may have changed.");
                    if ui.button("Find my TV…").clicked() {
                        open_setup(state);
                    }
                });
            }
            Link::On => match self.view.tab {
                Tab::Guide => self.guide(ui, state),
                Tab::Remote => self.remote(ui, state),
                Tab::Screen => self.screen(ui, state),
                Tab::Apps => self.apps(ui, state),
            },
        });
    }

    fn send(&self, command: Command) {
        // The worker only goes away when the app does.
        let _ = self.commands.send(command);
    }

    fn about_button(&mut self, ui: &mut Ui) {
        if about::button(ui) {
            self.about = Some(licences::libraries());
        }
    }

    fn header(&mut self, ui: &mut Ui, state: &State) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let idle = state.busy.is_none();
                let (label, command) = match state.link {
                    Link::On => ("Turn off", Some(Command::PowerOff)),
                    Link::Off => ("Turn on", Some(Command::PowerOn)),
                    Link::Unpaired | Link::Connecting => ("Turn on", None),
                };
                let button = ui.add_enabled(idle && command.is_some(), Button::new(label));
                if let (true, Some(command)) = (button.clicked(), command) {
                    self.send(command);
                }
                self.about_button(ui);

                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    let (title, detail) = now_showing(state);
                    let title = RichText::new(title).size(18.0).strong();
                    ui.add(egui::Label::new(title).truncate());
                    ui.add(egui::Label::new(RichText::new(detail).weak()).truncate());
                });
            });
        });
    }

    fn volume(&self, ui: &mut Ui, state: &mut State) {
        let volume = (state.link == Link::On).then_some(&mut state.volume);
        let Some((level, muted)) = volume.and_then(Option::as_mut) else {
            ui.horizontal(|ui| {
                ui.set_min_height(ui.spacing().interact_size.y);
                ui.weak(match state.link {
                    Link::On => "Volume unavailable",
                    _ => "Connecting to the TV…",
                });
            });
            return;
        };
        ui.horizontal(|ui| {
            if ui.button("−").on_hover_text("Volume down").clicked() {
                self.send(Command::Volume(Volume::Down));
            }
            // Dragging changes the level gradually. A slider would jump to
            // wherever it is clicked, which could be very loud.
            if let Some(level) = level {
                let number = DragValue::new(level).range(0..=100).speed(0.1);
                let number = ui
                    .add(number.update_while_editing(false))
                    .on_hover_text("Drag to change, or click to type a level");
                if number.changed() {
                    self.send(Command::Volume(Volume::To(*level)));
                }
            }
            if ui.button("+").on_hover_text("Volume up").clicked() {
                self.send(Command::Volume(Volume::Up));
            }
            let mut mute = *muted;
            if ui.toggle_value(&mut mute, "Mute").changed() {
                self.send(Command::Mute(mute));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(name) = state.speaker {
                    ui.menu_button(RichText::new(name).weak(), |ui| {
                        if level.is_none() {
                            ui.weak("The TV can only turn this speaker up and down.");
                        }
                        if ui.button("Detect the speaker again").clicked() {
                            self.send(Command::FindSpeaker);
                        }
                    });
                }
                let Some(level) = level else {
                    return;
                };
                let bar = ProgressBar::new(*level as f32 / 100.0).desired_height(8.0);
                ui.add(if *muted {
                    bar.fill(ui.visuals().weak_text_color())
                } else {
                    bar
                });
            });
        });
    }

    fn guide(&mut self, ui: &mut Ui, state: &mut State) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.view.as_timeline, false, "List");
            let timeline = ui.selectable_value(&mut self.view.as_timeline, true, "Timeline");
            if timeline.clicked() {
                widen(ui.ctx());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if state.guide_left > 0 {
                    ui.add(Spinner::new())
                        .on_hover_text(format!("{} channels to go", state.guide_left));
                } else {
                    let refresh = Button::new("Refresh");
                    let refresh = ui.add_enabled(state.link == Link::On, refresh);
                    if refresh.clicked() {
                        self.send(Command::ReloadGuide);
                    }
                }
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text("Search the guide")
                        .desired_width(f32::INFINITY),
                );
            });
        });

        let search = self.search.trim().to_lowercase();
        if self.view.as_timeline && !state.guide.is_empty() {
            if let Some(command) = self.timeline.show(ui, state, &search) {
                self.send(command);
            }
            return;
        }
        let found: Vec<&Listing> = state
            .guide
            .iter()
            .filter(|listing| matches_search(listing, &search))
            .collect();
        if found.is_empty() {
            let has_channels = !state.guide.is_empty();
            notice(
                ui,
                if has_channels {
                    "Nothing on now matches."
                } else {
                    "The TV has no channels tuned."
                },
            );
            return;
        }
        ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            ROW_HEIGHT,
            found.len(),
            |ui, rows| {
                for listing in &found[rows] {
                    let channel = &listing.channel;
                    let is_tuned = state.channel.as_ref().is_some_and(|c| c.id == channel.id);
                    let logo = channel.logo.as_ref().and_then(|url| state.images.get(url));
                    if listing_row(ui, listing, logo, is_tuned).clicked() {
                        self.send(Command::Tune(channel.clone()));
                    }
                }
            },
        );
    }

    fn remote(&self, ui: &mut Ui, state: &mut State) {
        self.remote_keys(ui);
        let press = Command::Press;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add_space(8.0);
            let arrow = |name, x, y, button| Some((Face::Arrow(vec2(x, y)), name, press(button)));
            for row in [
                [None, arrow("Up", 0.0, -1.0, "UP"), None],
                [
                    arrow("Left", -1.0, 0.0, "LEFT"),
                    Some((Face::Text("OK"), "OK", press("ENTER"))),
                    arrow("Right", 1.0, 0.0, "RIGHT"),
                ],
                [None, arrow("Down", 0.0, 1.0, "DOWN"), None],
            ] {
                self.button_row(ui, 56.0, 72.0, row);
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
                let row = row.map(|(name, command)| Some((Face::Text(name), name, command)));
                self.button_row(ui, 36.0, 104.0, row);
            }
            ui.add_space(12.0);
            let row = [
                ("Picture off", Command::Screen(false)),
                ("Picture on", Command::Screen(true)),
            ];
            let row = row.map(|(name, command)| Some((Face::Text(name), name, command)));
            self.button_row(ui, 36.0, 160.0, row);
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.weak("On this tab, the arrow keys, Return and Delete work too.");
                ui.add_space(12.0);
                if ui.button("Use a different TV…").clicked() {
                    open_setup(state);
                }
            });
        });
    }

    /// Use the keyboard as a remote, unless something is being typed.
    fn remote_keys(&self, ui: &Ui) {
        if !ui.ctx().egui_wants_keyboard_input() {
            for (key, button) in [
                (Key::ArrowUp, "UP"),
                (Key::ArrowDown, "DOWN"),
                (Key::ArrowLeft, "LEFT"),
                (Key::ArrowRight, "RIGHT"),
                (Key::Enter, "ENTER"),
                (Key::Backspace, "BACK"),
            ] {
                if ui.input(|input| input.key_pressed(key)) {
                    self.send(Command::Press(button));
                }
            }
        }
    }

    fn screen(&mut self, ui: &mut Ui, state: &mut State) {
        // This is what keeps new pictures coming.
        state.preview_seen = Some(Instant::now());
        self.remote_keys(ui);

        if let Some(preview) = &state.preview {
            let size = preview.image.resolution_vec2();
            let room = ui.available_size() - vec2(0.0, 90.0);
            let scale = (room.x / size.x).min(room.y / size.y).max(0.05);
            let area = vec2(room.x, size.y * scale);
            let (rect, _) = ui.allocate_exact_size(area, Sense::hover());
            draw_image(ui, &preview.image, rect);
            ui.horizontal(|ui| {
                if ui.button("Save picture").clicked() {
                    self.saved = Some(save(&preview.screenshot));
                }
                let [_, _, _, hour, minute, second] = preview.screenshot.taken;
                ui.weak(format!("Taken at {hour:02}:{minute:02}:{second:02}"));
            });
        } else if state.preview_error.is_none() {
            notice(ui, "Taking a picture of the screen…");
        }
        if let Some(error) = &state.preview_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        match &self.saved {
            Some(Ok(path)) => drop(ui.weak(format!("Saved {}", path.display()))),
            Some(Err(e)) => {
                let text = format!("Could not save the picture: {e:#}");
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
            None => {}
        }
    }

    /// A centred row of buttons: what to show, a spoken name, and what to do.
    fn button_row<const N: usize>(
        &self,
        ui: &mut Ui,
        height: f32,
        width: f32,
        buttons: [Option<(Face, &str, Command)>; N],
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
                let response = match face {
                    Face::Text(text) => ui.add_sized(size, Button::new(text)),
                    Face::Arrow(direction) => {
                        let response = ui.add_sized(size, Button::new(""));
                        let color = ui.style().interact(&response).text_color();
                        let tip = response.rect.center() + 7.0 * direction;
                        let base = response.rect.center() - 5.0 * direction;
                        let side = 9.0 * direction.rot90();
                        let points = vec![tip, base + side, base - side];
                        ui.painter()
                            .add(Shape::convex_polygon(points, color, Stroke::NONE));
                        response
                    }
                };
                response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
                if response.clicked() {
                    // Otherwise the arrow keys would move between buttons.
                    response.surrender_focus();
                    self.send(command);
                }
            }
        });
    }

    fn apps(&self, ui: &mut Ui, state: &State) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.strong("Inputs");
            ui.horizontal_wrapped(|ui| {
                for (id, name) in &state.inputs {
                    if ui.button(name).clicked() {
                        self.send(Command::Input(id.clone()));
                    }
                }
            });
            ui.add_space(8.0);
            ui.strong("Apps");
            // The TV also lists each HDMI input as an app.
            let is_input = |name: &str| state.inputs.iter().any(|(_, input)| input == name);
            let apps: Vec<_> = state
                .apps
                .iter()
                .filter(|app| !is_input(&app.name))
                .collect();
            for pair in apps.chunks(2) {
                ui.columns(2, |columns| {
                    for (ui, app) in columns.iter_mut().zip(pair) {
                        let icon = app.icon.as_ref().and_then(|url| state.images.get(url));
                        let is_open = state.app.as_ref() == Some(&app.id);
                        if app_button(ui, app, icon, is_open).clicked() {
                            self.send(Command::Launch(app.id.clone()));
                        }
                    }
                });
            }
        });
    }
}

/// A line at the bottom for slow jobs and errors.
fn message(ui: &mut Ui, state: &State) {
    if state.busy.is_none() && state.error.is_none() {
        return;
    }
    Panel::bottom("message").show(ui, |ui| {
        ui.add_space(6.0);
        if let Some(busy) = &state.busy {
            ui.horizontal(|ui| {
                ui.add(Spinner::new());
                ui.label(busy);
            });
        } else if let Some((error, _)) = &state.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.add_space(6.0);
    });
}

/// A title and a detail line describing what is on screen.
fn now_showing(state: &State) -> (String, String) {
    if state.link != Link::On {
        return (crate::NAME.into(), String::new());
    }
    if let Some(channel) = &state.channel {
        let name = format!("{} {}", channel.number, channel.name);
        let listing = state.guide.iter().find(|l| l.channel.id == channel.id);
        return match listing.and_then(|listing| listing.on_now.as_ref()) {
            Some(on) => (
                on.title.clone(),
                format!("{name}  ·  until {}", clock(on.end)),
            ),
            None => (name, "Live TV".into()),
        };
    }
    let app = state
        .apps
        .iter()
        .find(|app| Some(&app.id) == state.app.as_ref());
    let name = app.map_or(crate::NAME, |app| &app.name);
    (name.into(), String::new())
}

fn open_setup(state: &mut State) {
    state.setup.is_open = true;
    state.setup.search = Search::NotYet;
}

fn matches_search(listing: &Listing, search: &str) -> bool {
    let channel = &listing.channel;
    let title = listing.on_now.as_ref().map_or("", |on| &on.title);
    channel.number.starts_with(search)
        || [&channel.name, title]
            .iter()
            .any(|text| text.to_lowercase().contains(search))
}

fn listing_row(
    ui: &mut Ui,
    listing: &Listing,
    logo: Option<&TextureHandle>,
    is_tuned: bool,
) -> Response {
    let size = vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let channel = &listing.channel;
    let (title, times) = match &listing.on_now {
        Some(on) => (
            on.title.as_str(),
            format!("{}–{}", clock(on.start), clock(on.end)),
        ),
        None => ("No information", String::new()),
    };
    let name = format!("{} {}: {title}", channel.number, channel.name);
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_tuned, &name));
    if !ui.is_rect_visible(rect) {
        return response;
    }

    let visuals = ui.style().interact_selectable(&response, is_tuned);
    if is_tuned || response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), visuals.weak_bg_fill);
    }
    let strong = if is_tuned {
        visuals.text_color()
    } else {
        ui.visuals().strong_text_color()
    };
    let weak = if is_tuned {
        visuals.text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let small = FontId::proportional(12.0);
    let times = ui.painter().text(
        pos2(rect.right() - 10.0, rect.center().y),
        Align2::RIGHT_CENTER,
        times,
        small.clone(),
        weak,
    );
    let logo_center = pos2(rect.left() + 6.0 + LOGO_SIZE.x / 2.0, rect.center().y);
    let logo_rect = Rect::from_center_size(logo_center, LOGO_SIZE);
    draw_logo(ui, logo_center, channel, logo);
    let left = logo_rect.right() + 10.0;
    let width = (times.left() - left - 10.0).max(0.0);
    let line = |y: f32, text: String, font: FontId, color: Color32| {
        let mut job = LayoutJob::simple_singleline(text, font, color);
        job.wrap = TextWrapping::truncate_at_width(width);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(pos2(left, y), galley, color);
    };
    let title_font = FontId::proportional(14.5);
    line(rect.top() + 6.0, title.into(), title_font, strong);
    let place = format!("{}  {}", channel.number, channel.name);
    line(rect.top() + 26.0, place, small, weak);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Draw a channel's logo, or its number if it has none.
pub fn draw_logo(ui: &Ui, center: Pos2, channel: &Channel, logo: Option<&TextureHandle>) {
    let rect = Rect::from_center_size(center, LOGO_SIZE);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(5), LOGO_BACKGROUND);
    if let Some(logo) = logo {
        draw_image(ui, logo, rect.shrink2(vec2(5.0, 3.0)));
    } else {
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            &channel.number,
            FontId::proportional(14.0),
            Color32::LIGHT_GRAY,
        );
    }
}

/// Make room for the timeline, which needs a wide window.
fn widen(ctx: &Context) {
    let size = ctx.content_rect().size();
    if size.x < TIMELINE_WIDTH {
        let size = vec2(TIMELINE_WIDTH, size.y);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    }
}

/// Draw an image as large as fits, keeping its shape.
fn draw_image(ui: &Ui, image: &TextureHandle, area: Rect) {
    let size = image.resolution_vec2();
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let rect = Rect::from_center_size(area.center(), size * scale);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(image.id(), rect, whole, Color32::WHITE);
}

fn app_button(
    ui: &mut Ui,
    app: &lgtv::client::App,
    icon: Option<&TextureHandle>,
    is_open: bool,
) -> Response {
    let size = vec2(ui.available_width(), ICON_SIZE + 12.0);
    let button = Button::new(&app.name).selected(is_open).truncate();
    let response = ui
        .scope(|ui| {
            // Leave room for the icon, which is drawn on top.
            ui.spacing_mut().button_padding.x = ICON_SIZE + 12.0;
            ui.add_sized(size, button)
        })
        .inner;
    if let Some(icon) = icon {
        let center = response.rect.left_center() + vec2(6.0 + ICON_SIZE / 2.0, 0.0);
        let rect = Rect::from_center_size(center, Vec2::splat(ICON_SIZE));
        let [r, g, b] = app.color.unwrap_or([0x4b; 3]);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(r, g, b));
        draw_image(ui, icon, rect.shrink(1.0));
    }
    response
}

/// Save a picture in the Pictures folder.
fn save(screenshot: &Screenshot) -> Result<PathBuf> {
    let home = env::home_dir().context("no home directory")?;
    let folder = home.join("Pictures");
    fs::create_dir_all(&folder)?;
    let path = folder.join(screenshot.file_name());
    fs::write(&path, &screenshot.jpeg)?;
    Ok(path)
}

pub fn notice(ui: &mut Ui, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(48.0);
        ui.weak(text);
    });
}

pub fn clock([_, _, _, hour, minute, _]: Time) -> String {
    format!("{hour:02}:{minute:02}")
}
