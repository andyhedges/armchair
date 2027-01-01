//! Loads each channel's schedule while the timeline is on show.

use std::{
    thread::{self, sleep},
    time::{Duration, Instant},
};

use anyhow::Result;
use lgtv::{
    Client, Config,
    guide::{self, Channel, Programme},
};

use crate::worker::{Link, Shared, State};

const CHECK: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_secs(5);
const REFRESH: Duration = Duration::from_secs(60 * 60);
/// The window redraws at least this often while it is visible.
const LOOKING: Duration = Duration::from_secs(8);

pub struct Schedule {
    pub programmes: Vec<Programme>,
    pub loaded: Instant,
}

/// Load schedules on a thread, with its own connection to the TV, as each one
/// takes a while.
pub fn start(shared: Shared) {
    thread::spawn(move || {
        let mut tv = None;
        loop {
            let Some(channel) = next(&shared.lock()) else {
                tv = None;
                sleep(CHECK);
                continue;
            };
            let result = load(&mut tv, &channel);
            let failed = result.is_err();
            if failed {
                tv = None;
            }
            shared.update(|state| {
                // After a failure the channel stays empty until the next
                // refresh, so that one bad channel cannot hold up the others.
                let schedule = Schedule {
                    programmes: result.unwrap_or_default(),
                    loaded: Instant::now(),
                };
                state.schedules.insert(channel.id, schedule);
            });
            if failed {
                sleep(RETRY);
            }
        }
    });
}

/// The next channel to load: first those on screen, then the rest.
fn next(state: &State) -> Option<Channel> {
    let is_wanted =
        state.link == Link::On && state.timeline_seen.is_some_and(|at| at.elapsed() < LOOKING);
    if !is_wanted {
        return None;
    }
    let is_due = |channel: &&Channel| {
        let schedule = state.schedules.get(&channel.id);
        schedule.is_none_or(|schedule| schedule.loaded.elapsed() > REFRESH)
    };
    let all = || state.guide.iter().map(|listing| &listing.channel);
    all()
        .filter(|channel| state.timeline_rows.contains(&channel.id))
        .find(is_due)
        .or_else(|| all().find(is_due))
        .cloned()
}

fn load(tv: &mut Option<Client>, channel: &Channel) -> Result<Vec<Programme>> {
    let tv = match tv {
        Some(tv) => tv,
        None => tv.insert(Config::load()?.connect(|| {})?),
    };
    guide::schedule(tv, channel)
}
