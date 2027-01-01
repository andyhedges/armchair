//! Clicks through the window with made-up TV state and checks what is sent.

use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use eframe::{
    App as _, Storage,
    egui::{
        Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, TouchPhase, Ui, ViewportCommand,
        ViewportId, vec2,
    },
};
use egui_kittest::{Harness, kittest::Queryable};
use lgtv::{
    Volume,
    discovery::Tv,
    guide::{Channel, Programme},
    licences,
};
use lgtv_gui::{
    app::{App, Tab, View},
    schedules::Schedule,
    update::{Ready, Update},
    worker::{Command, Link, Listing, Pairing, Search, Setup, Shared, State},
};

fn channel(number: &str, name: &str) -> Channel {
    Channel {
        id: format!("id-{number}"),
        number: number.into(),
        name: name.into(),
        is_tv: true,
        logo: None,
    }
}

fn listing(number: &str, name: &str, title: &str) -> Listing {
    Listing {
        channel: channel(number, name),
        on_now: Some(Programme {
            title: title.into(),
            start: [2026, 12, 31, 23, 30, 0],
            end: [2027, 1, 1, 1, 30, 0],
            description: None,
        }),
    }
}

fn tv_app(id: &str, name: &str) -> lgtv::client::App {
    lgtv::client::App {
        id: id.into(),
        name: name.into(),
        icon: None,
        color: None,
    }
}

fn tv_on() -> State {
    State {
        link: Link::On,
        volume: Some((Some(24), false)),
        channel: Some(channel("102", "BBC TWO HD")),
        app: Some("com.webos.app.livetv".into()),
        apps: vec![
            tv_app("netflix", "Netflix"),
            tv_app("com.webos.app.hdmi1", "HDMI1"),
        ],
        inputs: vec![("HDMI_1".into(), "HDMI1".into())],
        guide: vec![
            listing("101", "BBC ONE", "Fireworks"),
            listing("102", "BBC TWO HD", "Hootenanny"),
        ],
        ..State::default()
    }
}

/// A window that lists the guide.
fn window(state: State) -> (Harness<'static, App>, Receiver<Command>) {
    let view = View {
        tab: Tab::Guide,
        as_timeline: false,
    };
    window_in(view, state)
}

fn window_in(view: View, state: State) -> (Harness<'static, App>, Receiver<Command>) {
    let (sender, commands) = mpsc::channel();
    let app = App::new(Shared::new(state, || {}), sender, view);
    let show = |ui: &mut Ui, app: &mut App| app.show(ui);
    let mut harness = Harness::builder()
        .with_size([420.0, 720.0])
        .build_ui_state(show, app);
    harness.run_steps(4);
    (harness, commands)
}

fn click(window: &mut Harness<'_, App>, label: &str) {
    window.get_by_label(label).click();
    // Not until it is still, as a spinner never is.
    window.run_steps(4);
}

#[test]
fn clicking_a_programme_changes_channel() {
    let (mut window, commands) = window(tv_on());
    click(&mut window, "101 BBC ONE: Fireworks");
    let expected = Command::Tune(channel("101", "BBC ONE"));
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), [expected]);
}

#[test]
fn searching_filters_the_guide() {
    let (mut window, commands) = window(tv_on());
    window.get_by_role(eframe::egui::Role::TextInput).focus();
    window.run();
    window
        .get_by_role(eframe::egui::Role::TextInput)
        .type_text("hoot");
    window.run();
    assert!(window.query_by_label("101 BBC ONE: Fireworks").is_none());
    assert!(
        window
            .query_by_label("102 BBC TWO HD: Hootenanny")
            .is_some()
    );
    assert_eq!(commands.try_iter().count(), 0);
}

/// Watching the last of many channels, which is too far down to be on show.
fn many_channels() -> State {
    let mut state = with_schedule();
    for number in 103..=180 {
        state
            .guide
            .push(listing(&number.to_string(), "Shop", "Bargains"));
    }
    state.guide.push(listing("181", "Film Four", "Alien"));
    state.channel = Some(channel("181", "Film Four"));
    state
}

#[test]
fn the_logo_leads_to_the_channel_in_the_guide() {
    for (as_timeline, row) in [
        (false, "181 Film Four: Alien"),
        (true, "Watch 181 Film Four"),
    ] {
        let view = View {
            tab: Tab::Guide,
            as_timeline,
        };
        let (mut window, commands) = window_in(view, many_channels());
        assert!(window.query_by_label(row).is_none());
        // From another tab, and with a search that hides the channel.
        window.get_by_role(eframe::egui::Role::TextInput).focus();
        window.run_steps(2);
        window
            .get_by_role(eframe::egui::Role::TextInput)
            .type_text("fireworks");
        window.run_steps(4);
        click(&mut window, "Apps");
        click(&mut window, "Show 181 Film Four in the guide");
        window.run_steps(60);
        let row = window.get_by_label(row).rect();
        assert!(row.top() > 0.0 && row.bottom() <= 720.0, "{row:?}");
        assert_eq!(commands.try_iter().count(), 0);
    }
}

#[test]
fn there_is_no_logo_without_a_channel() {
    let in_an_app = State {
        channel: None,
        ..tv_on()
    };
    let (window, _commands) = window(in_an_app);
    assert!(window.query_by_label_contains("in the guide").is_none());
}

#[test]
fn refreshing_shows_progress_in_place_of_the_button() {
    let (mut window, commands) = window(tv_on());
    click(&mut window, "Refresh");
    assert_eq!(
        commands.try_iter().collect::<Vec<_>>(),
        [Command::ReloadGuide]
    );

    let old = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    for (guide_left, loaded, progress) in [
        (0, SystemTime::now(), None),
        // Getting old is no reason to say anything.
        (0, old, None),
        (1, SystemTime::now(), Some("1 of 2 channels")),
        // Either kind of loading counts, but only once.
        (0, UNIX_EPOCH, Some("0 of 2 channels")),
        (1, UNIX_EPOCH, Some("0 of 2 channels")),
    ] {
        let mut state = with_schedule();
        state.guide_left = guide_left;
        for id in ["id-101", "id-102"] {
            let programmes = Vec::new();
            let schedule = Schedule { programmes, loaded };
            state.schedules.insert(id.into(), schedule);
        }
        let (mut window, _commands) = window_in(View::default(), state);
        let Some(progress) = progress else {
            assert!(window.query_by_label("Refresh").is_some());
            continue;
        };
        assert!(window.query_by_label("Refresh").is_none());
        window.get_by_label("Refreshing…").hover();
        window.run_steps(60);
        assert!(window.query_by_label(progress).is_some(), "{progress}");
    }
}

#[test]
fn volume_buttons_step_and_mute() {
    let (mut window, commands) = window(tv_on());
    click(&mut window, "+");
    click(&mut window, "−");
    click(&mut window, "Mute");
    let sent: Vec<_> = commands.try_iter().collect();
    assert_eq!(
        sent,
        [
            Command::Volume(Volume::Up),
            Command::Volume(Volume::Down),
            Command::Mute(true)
        ]
    );
}

#[test]
fn remote_takes_clicks_and_keys_only_on_its_tab() {
    let (mut window, commands) = window(tv_on());
    window.key_press(Key::ArrowUp);
    window.run();
    assert_eq!(commands.try_iter().count(), 0);

    click(&mut window, "Remote");
    click(&mut window, "Home");
    window.key_press(Key::ArrowUp);
    window.run();
    window.key_press(Key::Enter);
    window.run();
    let sent: Vec<_> = commands.try_iter().collect();
    assert_eq!(sent, ["HOME", "UP", "ENTER"].map(Command::Press));
}

/// The remote, in a window wide enough to show all of it.
fn remote() -> (Harness<'static, App>, Receiver<Command>) {
    let (sender, commands) = mpsc::channel();
    let view = View {
        tab: Tab::Remote,
        as_timeline: false,
    };
    let app = App::new(Shared::new(tv_on(), || {}), sender, view);
    let mut window = Harness::builder()
        .with_size([1000.0, 720.0])
        .build_ui_state(|ui: &mut Ui, app: &mut App| app.show(ui), app);
    window.run_steps(4);
    (window, commands)
}

#[test]
fn remote_types_on_the_tv() {
    let (mut window, commands) = remote();
    let field = |window: &Harness<'_, App>| {
        window.get_by_role(eframe::egui::Role::TextInput).focus();
    };
    field(&window);
    window.run();
    let typed = |delete, text: &str| Command::Type {
        delete,
        text: text.into(),
    };
    for (action, expected) in [
        ("1st", vec![typed(0, "1st")]),
        ("Backspace", vec![typed(1, "")]),
        // This clears the field, and it stays ready for more.
        ("Enter", vec![Command::EnterText]),
        // What is left was on the TV already.
        ("Backspace", vec![typed(1, "")]),
        ("é", vec![typed(0, "é")]),
        ("ArrowUp", vec![]),
    ] {
        match Key::from_name(action) {
            Some(key) => window.key_press(key),
            None => window
                .get_by_role(eframe::egui::Role::TextInput)
                .type_text(action),
        }
        window.run_steps(4);
        let sent: Vec<_> = commands.try_iter().collect();
        assert_eq!(sent, expected, "{action}");
    }
    // Elsewhere, the keys are buttons again.
    click(&mut window, "Red");
    window.key_press(Key::Num1);
    window.run_steps(4);
    let sent: Vec<_> = commands.try_iter().collect();
    assert_eq!(sent, ["RED", "1"].map(Command::Press));
}

#[test]
fn touchpad_moves_clicks_and_scrolls() {
    let (mut window, commands) = remote();
    click(&mut window, "Touchpad");
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), [Command::Click]);

    let center = window.get_by_label("Touchpad").rect().center();
    window.drag_at(center);
    window.run_steps(2);
    window.hover_at(center + vec2(20.0, 10.0));
    window.run_steps(2);
    window.drop_at(center + vec2(20.0, 10.0));
    window.run_steps(2);
    assert_eq!(
        commands.try_iter().collect::<Vec<_>>(),
        [Command::Move(20, 10)]
    );

    window.hover_at(center);
    window.run_steps(2);
    window.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, -90.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    window.run_steps(30);
    let scrolled = commands.try_iter().map(|command| match command {
        Command::Scroll(dy) => dy,
        other => panic!("{other:?}"),
    });
    let scrolled: i32 = scrolled.sum();
    assert_eq!(scrolled, -2);
}

#[test]
fn apps_and_inputs_open() {
    let (mut window, commands) = window(tv_on());
    click(&mut window, "Apps");
    click(&mut window, "Netflix");
    // Listed once, as an input, although the TV also calls it an app.
    click(&mut window, "HDMI1");
    let sent: Vec<_> = commands.try_iter().collect();
    assert_eq!(
        sent,
        [
            Command::Launch("netflix".into()),
            Command::Input("HDMI_1".into())
        ]
    );
}

#[test]
fn the_power_button_matches_the_tv() {
    for (link, label, command) in [
        (Link::On, "Turn off", Command::PowerOff),
        (Link::Off, "Turn on", Command::PowerOn),
    ] {
        let (mut window, commands) = window(State { link, ..tv_on() });
        click(&mut window, label);
        assert_eq!(commands.try_iter().collect::<Vec<_>>(), [command]);
    }
}

#[test]
fn pictures_are_only_wanted_while_the_screen_tab_is_open() {
    let (sender, commands) = mpsc::channel();
    let shared = Shared::new(tv_on(), || {});
    let show = |ui: &mut Ui, app: &mut App| app.show(ui);
    let mut window = Harness::new_ui_state(show, App::new(shared.clone(), sender, View::default()));
    window.run();
    assert!(shared.lock().preview_seen.is_none());
    click(&mut window, "Screen");
    assert!(shared.lock().preview_seen.is_some());
    window.key_press(Key::ArrowDown);
    window.run();
    assert_eq!(
        commands.try_iter().collect::<Vec<_>>(),
        [Command::Press("DOWN")]
    );
}

fn tv(ip: &str, name: &str) -> Tv {
    Tv {
        ip: ip.parse().unwrap(),
        name: Some(name.into()),
    }
}

fn unpaired(search: Search) -> State {
    State {
        link: Link::Unpaired,
        setup: Setup {
            search,
            ..Setup::default()
        },
        ..State::default()
    }
}

#[test]
fn setup_searches_once_by_itself() {
    let (mut window, commands) = window(unpaired(Search::NotYet));
    window.run_steps(5);
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), [Command::FindTvs]);
}

#[test]
fn setup_pairs_with_the_chosen_tv() {
    let found = vec![tv("10.0.0.5", "Lounge"), tv("10.0.0.6", "Bedroom")];
    let (mut window, commands) = window(unpaired(Search::Done(found)));
    assert!(window.query_by_label("Keep using the current TV").is_none());
    click(&mut window, "Pair: Bedroom");
    let expected = Command::Pair("10.0.0.6".into());
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), [expected]);
}

#[test]
fn setup_takes_a_typed_address_when_nothing_is_found() {
    let (mut window, commands) = window(unpaired(Search::Done(Vec::new())));
    assert!(window.query_by_label("No TV found").is_some());
    click(&mut window, "Pair");
    assert_eq!(commands.try_iter().count(), 0, "there is no address yet");
    window.get_by_role(eframe::egui::Role::TextInput).focus();
    window.run();
    window
        .get_by_role(eframe::egui::Role::TextInput)
        .type_text(" 10.0.0.7 ");
    window.run();
    click(&mut window, "Pair");
    let expected = Command::Pair("10.0.0.7".into());
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), [expected]);
}

#[test]
fn changing_tv_can_be_abandoned() {
    let mut state = tv_on();
    state.setup.current = Some("10.0.0.5".into());
    let (mut window, commands) = window(state);
    click(&mut window, "Remote");
    window.get_by_label("Use a different TV…").scroll_to_me();
    window.run_steps(30);
    click(&mut window, "Use a different TV…");
    assert!(window.query_by_label("Set up your TV").is_some());
    window.run_steps(3);
    click(&mut window, "Keep using the current TV");
    assert!(window.query_by_label("Turn off").is_some());
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), [Command::FindTvs]);
}

#[test]
fn setup_says_to_accept_on_the_tv() {
    let mut state = unpaired(Search::NotYet);
    state.setup.pairing = Some(Pairing::Prompted);
    let (sender, commands) = mpsc::channel();
    let mut app = App::new(Shared::new(state, || {}), sender, View::default());
    // The spinner never stops, so only run a few frames.
    let mut window = Harness::builder()
        .with_size([420.0, 720.0])
        .with_max_steps(3)
        .build_ui(|ui| app.show(ui));
    window.run_steps(3);
    assert!(window.query_by_label("Look at the TV").is_some());
    drop(window);
    assert_eq!(commands.try_iter().count(), 0);
}

fn programme(title: &str, start: [u16; 6], end: [u16; 6]) -> Programme {
    Programme {
        title: title.into(),
        start,
        end,
        description: None,
    }
}

/// On at 23:45, with BBC ONE's schedule loaded and BBC TWO's still to come.
fn with_schedule() -> State {
    let mut state = tv_on();
    // 23:45 on 31 December 2026, in minutes since 1970.
    state.set_now(20_818.0 * 1440.0 + 1425.0);
    let programmes = vec![
        programme(
            "Firew...",
            [2026, 12, 31, 23, 30, 0],
            [2027, 1, 1, 1, 30, 0],
        ),
        programme("Weather", [2027, 1, 1, 1, 30, 0], [2027, 1, 1, 2, 0, 0]),
        programme("Breakfast", [2027, 1, 1, 6, 0, 0], [2027, 1, 1, 9, 0, 0]),
    ];
    let schedule = Schedule {
        programmes,
        loaded: SystemTime::now(),
    };
    state.schedules.insert("id-101".into(), schedule);
    state
}

fn timeline() -> (Harness<'static, App>, Receiver<Command>) {
    let (sender, commands) = mpsc::channel();
    let app = App::new(Shared::new(with_schedule(), || {}), sender, View::default());
    let show = |ui: &mut Ui, app: &mut App| app.show(ui);
    let mut window = Harness::builder()
        .with_size([1000.0, 720.0])
        .build_ui_state(show, app);
    window.run_steps(4);
    (window, commands)
}

#[test]
fn timeline_tunes_only_to_what_is_on_now() {
    let (mut window, commands) = timeline();
    // BBC TWO's schedule has not loaded, but what is on now is known.
    let on_two = "102 BBC TWO HD: Hootenanny, 23:30–01:30";
    assert!(window.query_by_label(on_two).is_some());
    click(&mut window, "101 BBC ONE: Weather, 01:30–02:00");
    assert_eq!(commands.try_iter().count(), 0);
    // The full title replaces the one that was cut short.
    click(&mut window, "101 BBC ONE: Fireworks, 23:30–01:30");
    let expected = Command::Tune(channel("101", "BBC ONE"));
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), [expected]);
}

#[test]
fn timeline_describes_later_programmes() {
    let mut state = with_schedule();
    let schedule = state.schedules.get_mut("id-101").unwrap();
    for (programme, description) in schedule.programmes.iter_mut().zip(["Bangs", "Rain"]) {
        programme.description = Some(description.into());
    }
    let (sender, _commands) = mpsc::channel();
    let app = App::new(Shared::new(state, || {}), sender, View::default());
    let mut window = Harness::builder()
        .with_size([1000.0, 720.0])
        .build_ui_state(|ui: &mut Ui, app: &mut App| app.show(ui), app);
    window.run_steps(4);
    // The TV did not describe what is on now, but the listing did.
    for (programme, description) in [
        ("101 BBC ONE: Fireworks, 23:30–01:30", "Bangs"),
        ("101 BBC ONE: Weather, 01:30–02:00", "Rain"),
    ] {
        assert!(window.query_by_label(description).is_none());
        window.get_by_label(programme).hover();
        window.run_steps(60);
        assert!(
            window.query_by_label(description).is_some(),
            "{description}"
        );
    }
}

#[test]
fn timeline_moves_to_later_programmes_and_back() {
    let (mut window, _commands) = timeline();
    let breakfast = "101 BBC ONE: Breakfast, 06:00–09:00";
    let fireworks = "101 BBC ONE: Fireworks, 23:30–01:30";
    assert!(window.query_by_label(breakfast).is_none());
    for _ in 0..3 {
        click(&mut window, "Later ›");
    }
    assert!(window.query_by_label(breakfast).is_some());
    assert!(window.query_by_label(fireworks).is_none());
    click(&mut window, "Now");
    assert!(window.query_by_label(fireworks).is_some());
}

#[test]
fn searching_the_timeline_jumps_to_the_first_match() {
    let (mut window, _commands) = timeline();
    window.get_by_role(eframe::egui::Role::TextInput).focus();
    window.run_steps(2);
    window
        .get_by_role(eframe::egui::Role::TextInput)
        .type_text("breakf");
    window.run_steps(4);
    let breakfast = "101 BBC ONE: Breakfast, 06:00–09:00";
    assert!(window.query_by_label(breakfast).is_some());
    assert!(window.query_by_label("Watch 102 BBC TWO HD").is_none());
}

#[test]
fn an_external_speaker_has_steps_but_no_level() {
    let mut state = tv_on();
    state.volume = Some((None, false));
    state.speaker = Some("External speaker");
    let (mut window, commands) = window(state);
    let level = window.query_by_role(eframe::egui::Role::SpinButton);
    assert!(level.is_none(), "the TV cannot tell the level");
    click(&mut window, "+");
    click(&mut window, "External speaker");
    click(&mut window, "Detect the speaker again");
    let expected = [Command::Volume(Volume::Up), Command::FindSpeaker];
    assert_eq!(commands.try_iter().collect::<Vec<_>>(), expected);
}

#[test]
fn licences_can_be_read_and_closed() {
    let (mut window, commands) = window(tv_on());
    click(&mut window, "About and licences");
    assert!(window.query_by_label("Turn off").is_none());
    let library = &licences::libraries()[0];
    click(&mut window, library.name);
    let text = library.licences[0].text;
    assert!(window.query_by_label(text).is_some());
    click(&mut window, "Close");
    assert!(window.query_by_label("Turn off").is_some());
    assert_eq!(commands.try_iter().count(), 0);
}

#[test]
fn licences_can_be_read_before_pairing() {
    let (mut window, _commands) = window(unpaired(Search::Done(Vec::new())));
    click(&mut window, "About and licences");
    click(&mut window, "Armchair Remote licence");
    assert!(window.query_by_label_contains("MIT License").is_some());
    window.key_press(Key::Escape);
    window.run_steps(4);
    assert!(window.query_by_label("Set up your TV").is_some());
}

#[test]
fn the_saved_guide_shows_before_the_tv_answers() {
    let mut state = with_schedule();
    state.link = Link::Connecting;
    let (window, _commands) = window_in(View::default(), state);
    assert!(window.query_by_label("Connecting to the TV…").is_some());
    let on_two = "Watch 102 BBC TWO HD";
    assert!(window.query_by_label(on_two).is_some());

    let (window, _commands) = window_in(View::default(), State::default());
    assert!(window.query_by_label("Connecting to the TV…").is_some());
}

#[test]
fn the_saved_guide_shows_while_the_tv_is_off() {
    let mut state = with_schedule();
    state.link = Link::Off;
    let (mut window, commands) = window_in(View::default(), state);
    assert!(window.query_by_label("Watch 102 BBC TWO HD").is_some());
    assert!(window.query_by_label("Turn on").is_some());
    assert!(window.query_by_label("Mute").is_none());
    click(&mut window, "Refresh");
    assert_eq!(commands.try_iter().count(), 0);
    click(&mut window, "Find my TV…");
    assert!(window.query_by_label("Set up your TV").is_some());
}

#[test]
fn an_update_can_be_had_at_once() {
    let (window_now, _commands) = window(tv_on());
    assert!(window_now.query_by_label("Update").is_none());

    // An update could be what it takes to pair.
    for state in [tv_on(), unpaired(Search::Done(Vec::new()))] {
        let update = Update::Ready(Ready {
            version: "9.8.7".into(),
            installed: "installed".into(),
            new: "new".into(),
        });
        let (mut window, _commands) = window(State { update, ..state });
        click(&mut window, "About and licences");
        let about = "Version 9.8.7 takes over when you quit.";
        assert!(window.query_by_label(about).is_some());
        click(&mut window, "Close");

        window.get_by_label("Update").click();
        window.step();
        let output = window.output();
        let commands = &output.viewport_output[&ViewportId::ROOT].commands;
        assert!(commands.contains(&ViewportCommand::Close));
    }
}

#[test]
fn an_update_that_fails_says_where_to_get_it() {
    let update = Update::Failed {
        version: "9.8.7".into(),
        reason: "no room".into(),
    };
    let (mut window, _commands) = window(State { update, ..tv_on() });
    assert!(window.query_by_label("Update").is_none());
    click(&mut window, "About and licences");
    assert!(window.query_by_label_contains("no room").is_some());
    assert!(
        window
            .query_by_label_contains("https://github.com")
            .is_some()
    );
}

/// Keeps what the app saves in memory.
#[derive(Default)]
struct Saved(HashMap<String, String>);

impl Storage for Saved {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn flush(&mut self) {}
}

#[test]
fn reopens_in_the_last_view() {
    let mut saved = Saved::default();
    let first = View::load(&saved);
    assert!(first.as_timeline && first.tab == Tab::Guide);

    let (mut window, _commands) = window_in(first, with_schedule());
    click(&mut window, "List");
    click(&mut window, "Apps");
    window.state_mut().save(&mut saved);

    let (mut window, _commands) = window_in(View::load(&saved), with_schedule());
    assert!(window.query_by_label("Netflix").is_some());
    click(&mut window, "Guide");
    assert!(
        window
            .query_by_label("102 BBC TWO HD: Hootenanny")
            .is_some()
    );

    // Something unreadable is not worth failing to open for.
    saved.set_string("view", "nonsense".into());
    assert_eq!(View::load(&saved), View::default());
}
