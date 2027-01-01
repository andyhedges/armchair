//! Talks to the TV on its own thread, so that the window never freezes.

use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, bail};
use eframe::egui::{Context, TextureHandle};
use lgtv::{
    Client, Config, Speaker, Volume,
    client::{App, Buttons, Item},
    discovery::{self, Tv},
    download::Source,
    guide::{self, Channel, Programme},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    cache, images,
    listings::{self, Listings},
    preview::{self, Preview},
    schedules::{self, Schedule},
    timeline,
    update::{self, Update},
};

const POLL_ON: Duration = Duration::from_secs(3);
const POLL_OFF: Duration = Duration::from_secs(5);
/// How long the TV takes to act on a command, before asking what changed.
const SETTLE: Duration = Duration::from_secs(1);
const DISCOVERY_TIME: Duration = Duration::from_secs(4);
const GUIDE_CHECK: Duration = Duration::from_secs(60);
const SPEAKER_CHECK: Duration = Duration::from_secs(30);
/// How long an error stays on screen.
const ERROR_TIME: Duration = Duration::from_secs(30);
/// Reopen the button connection after a pause, in case the TV has closed it.
const BUTTONS_IDLE: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    FindTvs,
    /// Pair with the TV at this address.
    Pair(String),
    PowerOn,
    PowerOff,
    Volume(Volume),
    Mute(bool),
    /// Find out again which speaker is in use.
    FindSpeaker,
    Press(&'static str),
    /// Move the pointer right and down.
    Move(i32, i32),
    /// Click where the pointer is.
    Click,
    /// Scroll up this many notches of a mouse wheel.
    Scroll(i32),
    /// Delete this many characters from the text box open on the TV, then add
    /// some.
    Type {
        delete: usize,
        text: String,
    },
    /// Confirm what was typed.
    EnterText,
    /// `play`, `pause`, `stop`, `rewind` or `fastForward`.
    Media(&'static str),
    Screen(bool),
    Tune(Channel),
    Launch(String),
    Input(String),
    ReloadGuide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    Connecting,
    Unpaired,
    Off,
    On,
}

/// Progress in finding and pairing with a TV.
#[derive(Default)]
pub struct Setup {
    /// Whether to show the setup screen although a TV is paired.
    pub is_open: bool,
    /// Address of the TV in use.
    pub current: Option<String>,
    pub search: Search,
    pub pairing: Option<Pairing>,
}

#[derive(Default)]
pub enum Search {
    #[default]
    NotYet,
    Running,
    Done(Vec<Tv>),
}

pub enum Pairing {
    Connecting(String),
    /// The TV is asking whether to accept.
    Prompted,
}

/// Everything the window shows.
#[derive(Default)]
pub struct State {
    pub link: Link,
    pub setup: Setup,
    /// A slow job in progress.
    pub busy: Option<String>,
    /// The last thing that went wrong, and when.
    pub error: Option<(String, Instant)>,
    /// Level and whether it is muted.
    pub volume: Option<(Option<i64>, bool)>,
    /// What plays the sound, unless it is the TV itself.
    pub speaker: Option<&'static str>,
    /// ID of the app on screen.
    pub app: Option<String>,
    /// The channel being watched, when live TV is on screen.
    pub channel: Option<Channel>,
    pub apps: Vec<App>,
    pub inputs: Vec<Item>,
    pub guide: Vec<Listing>,
    /// How many channels are left of loading the whole guide. Keeping it up to
    /// date as programmes end does not count.
    pub guide_left: usize,
    /// Each channel's schedule loaded so far, by channel ID.
    pub schedules: HashMap<String, Schedule>,
    /// Descriptions of programmes, once loaded.
    pub listings: Option<Listings>,
    /// When the window last drew the timeline, and the channels on it.
    pub timeline_seen: Option<Instant>,
    pub timeline_rows: Vec<String>,
    /// Whether the guide differs from the one on disk.
    pub guide_changed: bool,
    /// How far the TV's clock is ahead of UTC, in minutes.
    pub clock_ahead: Option<f64>,
    /// Logos and icons loaded so far, by URL.
    pub images: HashMap<String, TextureHandle>,
    /// What the TV is showing, while the window shows it.
    pub preview: Option<Preview>,
    pub preview_error: Option<String>,
    /// When the window last drew the preview.
    pub preview_seen: Option<Instant>,
    /// A new version of the app.
    pub update: Update,
}

impl State {
    /// The time by the TV's clock, in minutes.
    pub fn now(&self) -> Option<f64> {
        Some(utc() + self.clock_ahead?)
    }

    pub fn set_now(&mut self, minutes: f64) {
        self.clock_ahead = Some(minutes - utc());
    }

    /// Take the TV's list of channels, keeping what is known about them.
    fn set_channels(&mut self, channels: Vec<Channel>) {
        let mut known: HashMap<_, _> = self
            .guide
            .drain(..)
            .map(|listing| (listing.channel.id, listing.on_now))
            .collect();
        self.guide = channels
            .into_iter()
            .filter(|channel| channel.is_tv)
            .map(|channel| Listing {
                on_now: known.remove(&channel.id).flatten(),
                channel,
            })
            .collect();
        self.guide_changed = true;
    }

    /// Replace programmes that are over, as far as the schedules are known.
    pub fn update_on_now(&mut self) {
        let Some(now) = self.now() else {
            return;
        };
        for listing in &mut self.guide {
            listing.update_on_now(self.schedules.get(&listing.channel.id), now);
        }
    }
}

/// Combine two commands in a row that come faster than the TV may take them, as
/// when dragging.
fn merge(first: &Command, second: &Command) -> Option<Command> {
    match (first, second) {
        // Only the last level matters.
        (Command::Volume(Volume::To(_)), Command::Volume(Volume::To(_))) => Some(second.clone()),
        (Command::Move(x1, y1), Command::Move(x2, y2)) => Some(Command::Move(x1 + x2, y1 + y2)),
        (Command::Scroll(a), Command::Scroll(b)) => Some(Command::Scroll(a + b)),
        _ => None,
    }
}

fn logos(guide: &[Listing]) -> Vec<String> {
    let logos = guide.iter().map(|listing| listing.channel.logo.clone());
    logos.flatten().collect()
}

/// Minutes since the start of 1970.
fn utc() -> f64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs_f64() / 60.0
}

#[derive(Deserialize, Serialize)]
pub struct Listing {
    pub channel: Channel,
    pub on_now: Option<Programme>,
}

impl Listing {
    fn update_on_now(&mut self, schedule: Option<&Schedule>, now: f64) {
        let is_on =
            |p: &Programme| timeline::minutes(p.start) <= now && now < timeline::minutes(p.end);
        if !self.on_now.as_ref().is_some_and(is_on) {
            let mut programmes = schedule.into_iter().flat_map(|s| &s.programmes);
            self.on_now = programmes.find(|p| is_on(p)).cloned();
        }
    }
}

/// State shared between the worker and the window.
#[derive(Clone)]
pub struct Shared {
    state: Arc<Mutex<State>>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Shared {
    pub fn new(state: State, repaint: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
            repaint: Arc::new(repaint),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        (self.repaint)();
    }
}

/// Start the worker. It stops when the returned sender is dropped.
pub fn start(ctx: &Context) -> (Shared, Sender<Command>) {
    let repaint = ctx.clone();
    let shared = Shared::new(State::default(), move || repaint.request_repaint());
    let (sender, receiver) = mpsc::channel();
    let config = Config::load().ok();
    if let Some(config) = &config {
        let mut state = shared.lock();
        state.setup.current = Some(config.host.clone());
        cache::restore(&mut state, &config.host);
        let logos = logos(&state.guide);
        drop(state);
        images::load(ctx.clone(), shared.clone(), Source::Internet, logos);
    }
    let mut worker = Worker {
        ctx: ctx.clone(),
        shared: shared.clone(),
        config,
        tv: None,
        next_poll: Instant::now(),
        to_load: VecDeque::new(),
    };
    thread::spawn(move || worker.run(&receiver));
    preview::start(ctx.clone(), shared.clone());
    schedules::start(shared.clone());
    listings::start(shared.clone());
    update::start(shared.clone());
    (shared, sender)
}

struct Worker {
    ctx: Context,
    shared: Shared,
    config: Option<Config>,
    /// Only set while the TV is on.
    tv: Option<Connection>,
    next_poll: Instant,
    /// Indexes into the guide of listings to load.
    to_load: VecDeque<usize>,
}

struct Connection {
    client: Client,
    buttons: Option<(Buttons, Instant)>,
    speaker: Option<(Speaker, Instant)>,
    next_guide_check: Instant,
}

impl Worker {
    fn run(&mut self, commands: &Receiver<Command>) {
        let mut queue = VecDeque::new();
        loop {
            queue.extend(commands.try_iter());
            if let Some(command) = queue.pop_front() {
                match queue.front().and_then(|next| merge(&command, next)) {
                    Some(merged) => queue[0] = merged,
                    None => self.handle(command),
                }
                continue;
            }
            let wait = if self.to_load.is_empty() {
                self.next_poll.saturating_duration_since(Instant::now())
            } else {
                Duration::ZERO
            };
            match commands.recv_timeout(wait) {
                Ok(command) => queue.push_back(command),
                Err(RecvTimeoutError::Timeout) if Instant::now() >= self.next_poll => self.poll(),
                Err(RecvTimeoutError::Timeout) => self.load_listing(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn handle(&mut self, command: Command) {
        self.shared.update(|state| state.error = None);
        self.next_poll = Instant::now() + SETTLE;
        let result = self.run_command(command);
        self.shared.update(|state| {
            state.busy = None;
            state.error = result.err().map(|e| (format!("{e:#}"), Instant::now()));
        });
    }

    fn run_command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::FindTvs => {
                self.find_tvs();
                return Ok(());
            }
            Command::Pair(host) => return self.pair(host),
            Command::PowerOn => {
                self.shared
                    .update(|state| state.busy = Some("Turning the TV on…".into()));
                let config = self.config.as_mut().context("no TV is paired yet")?;
                config.wake(ask_to_accept(&self.shared))?;
                self.next_poll = Instant::now();
                return Ok(());
            }
            _ => {}
        }

        let (Some(tv), Some(config)) = (&mut self.tv, &mut self.config) else {
            bail!("the TV is off");
        };
        match command {
            Command::FindTvs | Command::Pair(_) | Command::PowerOn => unreachable!(),
            Command::PowerOff => {
                tv.client.power_off()?;
                self.disconnect(Link::Off);
                Ok(())
            }
            Command::Volume(change) => {
                tv.with_speaker(config, |speaker, client, config| {
                    if speaker.will_search(config, change) {
                        let busy = "Checking whether the speaker is a Sonos…";
                        self.shared.update(|state| state.busy = Some(busy.into()));
                    }
                    speaker.change_volume(client, config, change)
                })?;
                tv.show_volume(config, &self.shared)
            }
            Command::Mute(mute) => {
                tv.with_speaker(config, |speaker, client, _| speaker.set_mute(client, mute))?;
                tv.show_volume(config, &self.shared)
            }
            Command::FindSpeaker => {
                let busy = "Turning the volume down and back up, to see what moves…";
                self.shared.update(|state| state.busy = Some(busy.into()));
                let speaker = Speaker::detect(&mut tv.client, config)?;
                tv.speaker = Some((speaker, Instant::now()));
                tv.show_volume(config, &self.shared)
            }
            Command::Press(button) => tv.with_buttons(|buttons| buttons.press(button)),
            Command::Move(dx, dy) => tv.with_buttons(|buttons| buttons.move_pointer(dx, dy)),
            Command::Click => tv.with_buttons(Buttons::click),
            Command::Scroll(notches) => tv.with_buttons(|buttons| buttons.scroll(notches)),
            Command::Type { delete, text } => {
                if delete > 0 {
                    tv.client.delete_text(delete)?;
                }
                if !text.is_empty() {
                    tv.client.insert_text(&text)?;
                }
                Ok(())
            }
            Command::EnterText => tv.client.enter_text(),
            Command::Media(action) => tv
                .client
                .request(&format!("media.controls/{action}"), json!({}))
                .map(drop),
            Command::Screen(on) => tv.client.set_screen(on),
            Command::Tune(channel) => {
                guide::tune(&mut tv.client, &channel)?;
                self.shared.update(|state| state.channel = Some(channel));
                Ok(())
            }
            Command::Launch(app) => tv.client.launch(&app),
            Command::Input(input) => tv.client.switch_input(&input),
            Command::ReloadGuide => {
                let mut state = self.shared.lock();
                for schedule in state.schedules.values_mut() {
                    schedule.loaded = UNIX_EPOCH;
                }
                self.to_load = (0..state.guide.len()).collect();
                state.guide_left = self.to_load.len();
                Ok(())
            }
        }
    }

    fn find_tvs(&self) {
        // Searching fails without a network or permission to use it. The setup
        // screen says what to check whenever nothing is found.
        let tvs = discovery::discover(DISCOVERY_TIME).unwrap_or_default();
        self.shared
            .update(|state| state.setup.search = Search::Done(tvs));
    }

    fn pair(&mut self, host: String) -> Result<()> {
        let progress = |pairing| self.shared.update(|state| state.setup.pairing = pairing);
        progress(Some(Pairing::Connecting(host.clone())));
        let was_prompted = Cell::new(false);
        let result = Config::pair(host.clone(), self.config.as_ref(), || {
            was_prompted.set(true);
            progress(Some(Pairing::Prompted));
        });
        progress(None);
        // Until this succeeds, any TV that was already paired stays in use.
        let config = result.with_context(|| {
            if was_prompted.get() {
                "The request was not accepted on the TV. Try again with its remote ready".into()
            } else {
                format!("Could not reach a TV at {host}")
            }
        })?;
        self.config = Some(config);
        self.disconnect(Link::Connecting);
        self.next_poll = Instant::now();
        self.shared.update(|state| {
            cache::restore(state, &host);
            state.setup = Setup {
                current: Some(host),
                ..Setup::default()
            };
        });
        Ok(())
    }

    /// Find out what has changed on the TV.
    fn poll(&mut self) {
        self.shared.update(|state| {
            state.error.take_if(|(_, at)| at.elapsed() > ERROR_TIME);
        });
        let is_on = self.refresh();
        if is_on.unwrap_or(false) {
            self.next_poll = Instant::now() + POLL_ON;
        } else if self.config.is_some() {
            self.disconnect(Link::Off);
        } else {
            self.disconnect(Link::Unpaired);
        }
    }

    fn disconnect(&mut self, link: Link) {
        self.tv = None;
        self.to_load.clear();
        self.next_poll = Instant::now() + POLL_OFF;
        self.shared.update(|state| {
            state.link = link;
            state.channel = None;
            state.guide_left = 0;
            state.update_on_now();
        });
    }

    /// Returns whether the TV is on.
    fn refresh(&mut self) -> Result<bool> {
        if self.tv.is_none() {
            self.connect()?;
        }
        let (Some(tv), Some(config)) = (&mut self.tv, &mut self.config) else {
            return Ok(false);
        };
        if !tv.client.is_on()? {
            return Ok(false);
        }
        let app = tv.client.foreground_app()?;
        let channel = if app.as_deref() == Some(guide::LIVE_TV) {
            guide::tuned(&mut tv.client).ok()
        } else {
            None
        };
        self.shared.update(|state| {
            if state.link != Link::On {
                // Someone looking for the TV need not look any further, and
                // whatever kept it from connecting is over.
                state.setup.is_open = false;
                state.error = None;
            }
            state.link = Link::On;
            state.app = app;
            state.channel = channel;
        });
        // The speaker may be a separate device, so its failure says nothing
        // about the TV.
        if let Err(e) = tv.show_volume(config, &self.shared) {
            self.shared.update(|state| {
                state.volume = None;
                state.error = Some((format!("{e:#}"), Instant::now()));
            });
        }
        if Instant::now() >= tv.next_guide_check {
            tv.next_guide_check = Instant::now() + GUIDE_CHECK;
            // A TV that does not tell the time is still on.
            if let Ok(now) = guide::now(&mut tv.client) {
                let mut state = self.shared.lock();
                state.set_now(timeline::minutes(now));
                for (i, listing) in state.guide.iter().enumerate() {
                    let is_over = listing.on_now.as_ref().is_some_and(|on| on.end <= now);
                    if is_over && !self.to_load.contains(&i) {
                        self.to_load.push_back(i);
                    }
                }
                // Until those load, the schedules say nearly as much.
                state.update_on_now();
            }
        }
        Ok(true)
    }

    fn connect(&mut self) -> Result<()> {
        let Some(config) = &mut self.config else {
            return Ok(());
        };
        let was_prompted = Cell::new(false);
        let ask = ask_to_accept(&self.shared);
        let result = config.connect(|| {
            was_prompted.set(true);
            ask();
        });
        self.shared.update(|state| state.busy = None);
        let mut client = match result {
            Ok(client) => client,
            Err(e) => {
                if was_prompted.get() {
                    // Someone declined. Do not keep asking them.
                    self.config = None;
                    self.shared.update(|state| {
                        state.setup = Setup::default();
                        state.error = Some((format!("{e:#}"), Instant::now()));
                    });
                }
                return Err(e);
            }
        };
        if !client.is_on()? {
            return Ok(());
        }
        let apps = client.apps()?;
        let inputs = client.inputs().unwrap_or_default();
        // A TV without an aerial or dish has no channels, which is fine.
        let channels = guide::channels(&mut client);

        let icons = apps.iter().filter_map(|app| app.icon.clone()).collect();
        let logos = {
            let mut state = self.shared.lock();
            if let Ok(channels) = channels {
                state.set_channels(channels);
            }
            logos(&state.guide)
        };
        for (source, urls) in [(Source::Tv, icons), (Source::Internet, logos)] {
            images::load(self.ctx.clone(), self.shared.clone(), source, urls);
        }
        self.shared.update(|state| {
            state.apps = apps;
            state.inputs = inputs;
            self.to_load = (0..state.guide.len()).collect();
            state.guide_left = self.to_load.len();
        });
        self.tv = Some(Connection {
            client,
            buttons: None,
            speaker: None,
            next_guide_check: Instant::now(),
        });
        Ok(())
    }

    /// Load one listing at a time, so that commands never have to wait long.
    fn load_listing(&mut self) {
        let (Some(i), Some(tv)) = (self.to_load.pop_front(), &mut self.tv) else {
            self.to_load.clear();
            return;
        };
        let channel = self.shared.lock().guide[i].channel.clone();
        let on_now = guide::current(&mut tv.client, &channel);
        if on_now.is_err() {
            // Check whether the TV is still there.
            self.next_poll = Instant::now();
        }
        self.shared.update(|state| {
            if let Ok(Some(on_now)) = on_now {
                state.guide[i].on_now = Some(on_now);
                state.guide_changed = true;
            } else {
                state.update_on_now();
            }
            state.guide_left = state.guide_left.min(self.to_load.len());
        });
    }
}

impl Connection {
    fn with_speaker<T>(
        &mut self,
        config: &mut Config,
        action: impl FnOnce(&mut Speaker, &mut Client, &mut Config) -> Result<T>,
    ) -> Result<T> {
        let is_stale = |found: Instant| found.elapsed() > SPEAKER_CHECK;
        if self.speaker.as_ref().is_none_or(|(_, at)| is_stale(*at)) {
            self.speaker = None;
            let speaker = Speaker::find(&mut self.client, config)?;
            self.speaker = Some((speaker, Instant::now()));
        }
        let (speaker, _) = self.speaker.as_mut().context("no speaker found")?;
        let result = action(speaker, &mut self.client, config);
        if result.is_err() {
            self.speaker = None;
        }
        result
    }

    fn show_volume(&mut self, config: &mut Config, shared: &Shared) -> Result<()> {
        let (volume, speaker) = self.with_speaker(config, |speaker, client, _| {
            Ok((speaker.volume(client)?, speaker.name()))
        })?;
        shared.update(|state| {
            state.volume = Some(volume);
            state.speaker = speaker;
        });
        Ok(())
    }

    fn with_buttons(&mut self, action: impl FnOnce(&mut Buttons) -> Result<()>) -> Result<()> {
        let open = self.buttons.take();
        let mut buttons = match open {
            Some((buttons, used)) if used.elapsed() < BUTTONS_IDLE => buttons,
            _ => self.client.buttons()?,
        };
        action(&mut buttons)?;
        self.buttons = Some((buttons, Instant::now()));
        Ok(())
    }
}

fn ask_to_accept(shared: &Shared) -> impl Fn() + use<> {
    let shared = shared.clone();
    move || {
        shared.update(|state| {
            state.busy = Some("Accept the request on the TV with its remote…".into());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_what_comes_from_dragging() {
        let level = |level| Command::Volume(Volume::To(level));
        for (first, second, merged) in [
            (level(1), level(2), Some(level(2))),
            (level(1), Command::Volume(Volume::Up), None),
            (
                Command::Move(3, -2),
                Command::Move(-1, 5),
                Some(Command::Move(2, 3)),
            ),
            (
                Command::Scroll(4),
                Command::Scroll(5),
                Some(Command::Scroll(9)),
            ),
            (Command::Move(3, -2), Command::Click, None),
            (Command::Press("1"), Command::Press("1"), None),
        ] {
            assert_eq!(merge(&first, &second), merged, "{first:?}, {second:?}");
        }
    }
}
