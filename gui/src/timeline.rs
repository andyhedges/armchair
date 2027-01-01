//! The guide as a timeline: channels down the side and time along the top.

use std::time::Instant;

use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Painter, Rect, Response, Role, ScrollArea,
    Sense, Spinner, Ui, WidgetInfo, pos2,
    text::{LayoutJob, TextWrapping},
    vec2,
};
use lgtv::guide::{Programme, Time};

use crate::{
    app::{clock, draw_logo, notice},
    schedules,
    worker::{Command, Link, Listing, State},
};

const CHANNEL_WIDTH: f32 = 74.0;
const RULER_HEIGHT: f32 = 26.0;
const ROW_HEIGHT: f32 = 50.0;
const POINTS_PER_MINUTE: f32 = 4.0;
/// How much of the past to show, in minutes.
const LEAD: f64 = 20.0;
const TICK: f64 = 30.0;
/// How far the Earlier and Later buttons move, in minutes.
const STEP: f64 = 120.0;
const DAY: f64 = 24.0 * 60.0;
const ACCENT: Color32 = Color32::from_rgb(0xff, 0xb4, 0x54);

#[derive(Default)]
pub struct Timeline {
    /// The time at the left edge, in minutes. Without one, it follows the
    /// current time.
    start: Option<f64>,
    /// The search that was last jumped to.
    search: String,
}

impl Timeline {
    /// Draw the timeline and return what to do next, if anything. `search`
    /// must be in lower case.
    pub fn show(&mut self, ui: &mut Ui, state: &mut State, search: &str) -> Option<Command> {
        // This is what keeps schedules loading.
        state.timeline_seen = Some(Instant::now());
        let Some(now) = state.now() else {
            notice(ui, "Waiting for the TV's clock…");
            return None;
        };
        self.jump_to_match(state, search, now);

        let width = (ui.available_width() - CHANNEL_WIDTH).max(1.0);
        let span = f64::from(width / POINTS_PER_MINUTE);
        let ends = state.schedules.values().filter_map(|s| s.programmes.last());
        let latest = ends.map(|p| minutes(p.end)).fold(now, f64::max);
        let first = now - LEAD;
        let last = (latest - span).max(first);
        let start = self.start.unwrap_or(first).clamp(first, last);

        let mut moved = 0.0;
        ui.horizontal(|ui| {
            let button = |ui: &mut Ui, enabled, text| {
                ui.add_enabled(enabled, eframe::egui::Button::new(text))
                    .clicked()
            };
            if button(ui, start > first, "‹ Earlier") {
                moved -= STEP;
            }
            if button(ui, self.start.is_some(), "Now") {
                self.start = None;
            }
            if button(ui, start < last, "Later ›") {
                moved += STEP;
            }
            let is_due = |listing: &&Listing| schedules::is_due(state, &listing.channel);
            let left = state.guide.iter().filter(is_due).count();
            if left > 0 && state.link == Link::On {
                let total = state.guide.len();
                ui.add(Spinner::new());
                ui.weak(format!("{} of {total} channels", total - left));
            }
        });

        let rows: Vec<&Listing> = state
            .guide
            .iter()
            .filter(|listing| is_match(state, listing, search, now))
            .collect();
        if rows.is_empty() {
            notice(ui, "Nothing in the guide matches.");
            return None;
        }

        let view = View { now, start, span };
        let area = ui.available_rect_before_wrap();
        ruler(ui, &view);
        let mut command = None;
        let mut on_screen = Vec::new();
        let output = ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            ROW_HEIGHT,
            rows.len(),
            |ui, range| {
                for listing in &rows[range] {
                    on_screen.push(listing.channel.id.clone());
                    let row = row(ui, &view, state, listing, search);
                    moved -= f64::from(row.dragged / POINTS_PER_MINUTE);
                    if row.is_chosen {
                        command = Some(Command::Tune(listing.channel.clone()));
                    }
                }
            },
        );
        let painter = ui.painter_at(output.inner_rect);
        now_line(&painter, &view, output.inner_rect);

        if ui.rect_contains_pointer(area) {
            let scrolled = ui.input(|input| input.smooth_scroll_delta().x);
            moved -= f64::from(scrolled / POINTS_PER_MINUTE);
        }
        if moved != 0.0 {
            self.start = Some((start + moved).clamp(first, last));
            ui.ctx().request_repaint();
        }
        state.timeline_rows = on_screen;
        command
    }

    /// When the search changes, go to the first programme it finds.
    fn jump_to_match(&mut self, state: &State, search: &str, now: f64) {
        if self.search == search {
            return;
        }
        search.clone_into(&mut self.search);
        let found = state
            .schedules
            .values()
            .flat_map(|schedule| &schedule.programmes)
            .filter(|p| !search.is_empty() && minutes(p.end) > now && has(&p.title, search))
            .map(|p| minutes(p.start))
            .min_by(f64::total_cmp);
        self.start = found.filter(|start| *start > now).map(|at| at - LEAD);
    }
}

/// The part of time being shown, in minutes.
struct View {
    now: f64,
    start: f64,
    span: f64,
}

impl View {
    fn x(&self, grid_left: f32, time: f64) -> f32 {
        grid_left + (time - self.start) as f32 * POINTS_PER_MINUTE
    }
}

fn ruler(ui: &mut Ui, view: &View) {
    let size = vec2(ui.available_width(), RULER_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let strong = ui.visuals().strong_text_color();
    let weak = ui.visuals().weak_text_color();
    let font = FontId::proportional(12.5);
    let day = (view.start / DAY).floor();
    ui.painter().text(
        rect.left_center() + vec2(4.0, 0.0),
        Align2::LEFT_CENTER,
        date_label(day as i64),
        font.clone(),
        strong,
    );

    let grid = rect.with_min_x(rect.left() + CHANNEL_WIDTH);
    let painter = ui.painter_at(grid);
    let mut tick = (view.start / TICK).ceil() * TICK;
    while tick < view.start + view.span {
        let x = view.x(grid.left(), tick);
        painter.vline(x, grid.bottom() - 5.0..=grid.bottom(), (1.0, weak));
        let (text, color) = if tick % DAY == 0.0 {
            (date_label((tick / DAY) as i64), strong)
        } else {
            (clock_label(tick), weak)
        };
        let place = pos2(x + 4.0, grid.center().y);
        painter.text(place, Align2::LEFT_CENTER, text, font.clone(), color);
        tick += TICK;
    }
    let x = view.x(grid.left(), view.now);
    painter.circle_filled(pos2(x, grid.bottom() - 3.0), 4.0, ACCENT);
}

fn now_line(painter: &Painter, view: &View, area: Rect) {
    let left = area.left() + CHANNEL_WIDTH;
    let x = view.x(left, view.now);
    if x >= left {
        painter.vline(x, area.y_range(), (2.0, ACCENT));
    }
}

struct Row {
    /// Whether to switch to this channel.
    is_chosen: bool,
    /// How far it was dragged sideways.
    dragged: f32,
}

fn row(ui: &mut Ui, view: &View, state: &State, listing: &Listing, search: &str) -> Row {
    let channel = &listing.channel;
    let size = vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let id = ui.scope_id().with(&channel.id);
    let name = format!("{} {}", channel.number, channel.name);
    let is_tuned = state.channel.as_ref().is_some_and(|c| c.id == channel.id);

    let cell = rect.with_max_x(rect.left() + CHANNEL_WIDTH - 6.0);
    let logo = channel.logo.as_ref().and_then(|url| state.images.get(url));
    draw_logo(ui, cell.center(), channel, logo);
    let button = ui
        .interact(cell, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(&name);
    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Watch {name}")));

    let grid = rect.with_min_x(rect.left() + CHANNEL_WIDTH);
    let background = ui.interact(grid, id.with("background"), Sense::drag());
    let mut row = Row {
        is_chosen: button.clicked(),
        dragged: background.drag_delta().x,
    };

    let schedule = state.schedules.get(&channel.id);
    let programmes = schedule.map_or(&[][..], |schedule| &schedule.programmes);
    // Until the schedule has loaded, there is at least what is on now.
    let on_now = listing.on_now.as_ref();
    let is_listed = |on: &&Programme| programmes.iter().any(|p| p.start == on.start);
    let unlisted = on_now.filter(|on| !is_listed(on));
    let mut is_empty = true;
    for programme in programmes.iter().chain(unlisted) {
        let (begin, end) = (minutes(programme.start), minutes(programme.end));
        if end <= view.start || begin >= view.start + view.span {
            continue;
        }
        is_empty = false;
        // The TV's full title and description are only in its own copy.
        let listed = programme;
        let programme = on_now
            .filter(|on| on.start == programme.start)
            .unwrap_or(programme);
        let block = Rect::from_min_max(
            pos2(
                view.x(grid.left(), begin).max(grid.left()),
                grid.top() + 2.0,
            ),
            pos2(
                view.x(grid.left(), end).min(grid.right()) - 2.0,
                grid.bottom() - 2.0,
            ),
        );
        if block.width() < 1.0 {
            continue;
        }
        let is_on = begin <= view.now && view.now < end;
        let look = Look {
            is_on,
            is_tuned: is_tuned && is_on,
            is_faded: end <= view.now
                || !(search.is_empty() || has(&name, search) || has(&programme.title, search)),
        };
        let response = ui.interact(block, id.with(programme.start), Sense::click_and_drag());
        draw_block(ui, block, &response, programme, &look);
        row.dragged += response.drag_delta().x;
        let times = format!("{}–{}", clock(programme.start), clock(programme.end));
        response.widget_info(|| {
            let label = format!("{name}: {}, {times}", programme.title);
            WidgetInfo::labeled(Role::Button, is_on, label)
        });
        row.is_chosen |= is_on && response.clicked();
        let response = if is_on {
            response.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            response
        };
        response.on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(320.0);
            ui.strong(&programme.title);
            ui.weak(format!("{times}  ·  {name}"));
            let description = programme.description.as_ref();
            if let Some(description) = description.or(listed.description.as_ref()) {
                ui.label(description);
            }
            if is_on {
                ui.weak("Click to watch");
            }
        });
    }
    if is_empty {
        let text = if schedule.is_some() {
            "No information"
        } else {
            "Loading…"
        };
        ui.painter().text(
            grid.left_center() + vec2(10.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(13.0),
            ui.visuals().weak_text_color(),
        );
    }
    row
}

struct Look {
    is_on: bool,
    is_tuned: bool,
    is_faded: bool,
}

fn draw_block(ui: &Ui, block: Rect, response: &Response, programme: &Programme, look: &Look) {
    let visuals = ui.visuals();
    let selection = visuals.selection;
    let fill = if look.is_tuned {
        selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else if look.is_on {
        selection.bg_fill.gamma_multiply(0.4)
    } else {
        visuals.widgets.inactive.weak_bg_fill
    };
    let (strong, weak) = if look.is_tuned {
        (selection.stroke.color, selection.stroke.color)
    } else {
        (visuals.strong_text_color(), visuals.weak_text_color())
    };
    let mut painter = ui.painter_at(block);
    if look.is_faded {
        painter.multiply_opacity(0.35);
    }
    painter.rect_filled(block, CornerRadius::same(6), fill);

    // Text starts at the edge of the view when the programme began before it.
    let text_width = block.width() - 14.0;
    if text_width < 14.0 {
        return;
    }
    for (text, size, color, y) in [
        (programme.title.clone(), 13.5, strong, 7.0),
        (clock(programme.start), 11.5, weak, 26.0),
    ] {
        let mut job = LayoutJob::simple_singleline(text, FontId::proportional(size), color);
        job.wrap = TextWrapping::truncate_at_width(text_width);
        let galley = painter.layout_job(job);
        painter.galley(block.min + vec2(8.0, y), galley, color);
    }
}

fn is_match(state: &State, listing: &Listing, search: &str, now: f64) -> bool {
    let channel = &listing.channel;
    let schedule = state.schedules.get(&channel.id);
    search.is_empty()
        || channel.number.starts_with(search)
        || has(&channel.name, search)
        || schedule
            .into_iter()
            .flat_map(|schedule| &schedule.programmes)
            .filter(|programme| minutes(programme.end) > now)
            .chain(&listing.on_now)
            .any(|programme| has(&programme.title, search))
}

fn has(text: &str, search: &str) -> bool {
    text.to_lowercase().contains(search)
}

/// Minutes since the start of 1970, in the TV's local time.
pub fn minutes([year, month, day, hour, minute, second]: Time) -> f64 {
    let day = days(year.into(), month.into(), day.into());
    day as f64 * DAY + f64::from(hour) * 60.0 + f64::from(minute) + f64::from(second) / 60.0
}

fn clock_label(minutes: f64) -> String {
    let minute = minutes.rem_euclid(DAY) as u32;
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// Days from 1 January 1970. Counting years from March puts leap days last.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let leap_days = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    365 * year + leap_days + day_of_year - 719_468
}

/// A date such as "Fri 1 Jan", from days since 1 January 1970.
fn date_label(day: i64) -> String {
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let weekday = WEEKDAYS[day.rem_euclid(7) as usize];
    // No month starts more than a year and a day before a day in it.
    let guess = 1970 + day.div_euclid(366);
    let (mut month_start, mut month) = (days(guess, 1, 1), 0);
    for (year, m) in (guess..).flat_map(|year| (1..=12).map(move |m| (year, m))) {
        let start = days(year, m, 1);
        if start > day {
            break;
        }
        (month_start, month) = (start, m as usize - 1);
    }
    format!("{weekday} {} {}", day - month_start + 1, MONTHS[month])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1) - days(2000, 2, 28), 2);
        assert_eq!(days(2100, 3, 1) - days(2100, 2, 28), 1);
        assert_eq!(days(2027, 1, 1), 20_819);
    }

    #[test]
    fn labels_dates() {
        for (date, label) in [
            ((1970, 1, 1), "Thu 1 Jan"),
            ((2026, 12, 31), "Thu 31 Dec"),
            ((2027, 1, 1), "Fri 1 Jan"),
            ((2028, 2, 29), "Tue 29 Feb"),
        ] {
            assert_eq!(date_label(days(date.0, date.1, date.2)), label);
        }
    }

    #[test]
    fn measures_time_across_midnight() {
        let late = minutes([2026, 12, 31, 23, 30, 0]);
        let early = minutes([2027, 1, 1, 1, 0, 30]);
        assert_eq!(early - late, 90.5);
        assert_eq!(clock_label(late), "23:30");
    }
}
