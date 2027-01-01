//! Loads each channel's schedule while the timeline is on show.

use std::{
    mem,
    thread::{self, sleep},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use lgtv::{
    Client, Config,
    guide::{self, Channel, Programme},
};
use serde::{Deserialize, Serialize};

use crate::worker::{Link, Shared, State};

const CHECK: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_secs(5);
const REFRESH: Duration = Duration::from_secs(60 * 60);
/// The window redraws at least this often while it is visible.
const LOOKING: Duration = Duration::from_secs(8);

#[derive(Deserialize, Serialize)]
pub struct Schedule {
    pub programmes: Vec<Programme>,
    /// The start of 1970 if someone has asked for it to be loaded again.
    pub loaded: SystemTime,
}

impl Schedule {
    /// Take what the TV knows now. After standby it knows less for a while, so
    /// keep anything later than that.
    fn update(&mut self, programmes: Vec<Programme>) {
        let known = mem::replace(&mut self.programmes, programmes);
        let end = self.programmes.last().map(|last| last.end);
        let later = known.into_iter().filter(|p| Some(p.start) >= end);
        self.programmes.extend(later);
    }

    fn is_fresh(&self) -> bool {
        // Setting the computer's clock back can put this in the future.
        self.loaded.elapsed().is_ok_and(|age| age < REFRESH)
    }
}

/// Whether schedules can be loaded. Until the time is known, they can be
/// neither shown nor described.
fn can_load(state: &State) -> bool {
    state.link == Link::On && state.clock_ahead.is_some()
}

/// How many schedules are missing, or were asked for again. Those that are only
/// getting old are replaced without anyone having to know.
pub fn left(state: &State) -> usize {
    if !can_load(state) {
        return 0;
    }
    let is_wanted = |channel: &Channel| {
        let schedule = state.schedules.get(&channel.id);
        schedule.is_none_or(|schedule| schedule.loaded == UNIX_EPOCH)
    };
    let channels = state.guide.iter().map(|listing| &listing.channel);
    channels.filter(|channel| is_wanted(channel)).count()
}

/// Whether a channel's schedule is still to be loaded, or loaded again.
fn is_due(state: &State, channel: &Channel) -> bool {
    let schedule = state.schedules.get(&channel.id);
    !schedule.is_some_and(Schedule::is_fresh)
}

/// Whether the window is showing the timeline.
pub fn is_on_show(state: &State) -> bool {
    state.timeline_seen.is_some_and(|at| at.elapsed() < LOOKING)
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
                // After a failure the channel stays as it is until the next
                // refresh, so that one bad channel cannot hold up the others.
                let loaded = SystemTime::now();
                let schedule = state
                    .schedules
                    .entry(channel.id.clone())
                    .or_insert(Schedule {
                        programmes: Vec::new(),
                        loaded,
                    });
                schedule.loaded = loaded;
                if let Ok(programmes) = result {
                    schedule.update(programmes);
                    state.describe(&channel.id);
                    state.guide_changed = true;
                }
            });
            if failed {
                sleep(RETRY);
            }
        }
    });
}

/// The next channel to load: first those on screen, then the rest.
fn next(state: &State) -> Option<Channel> {
    if !can_load(state) || !is_on_show(state) {
        return None;
    }
    let is_due = |channel: &&Channel| is_due(state, channel);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_later_programmes_that_the_tv_has_forgotten() {
        let programme = |title: &str, hour| Programme {
            title: title.into(),
            start: [2027, 1, 1, hour, 0, 0],
            end: [2027, 1, 1, hour + 1, 0, 0],
            description: None,
        };
        let mut schedule = Schedule {
            programmes: vec![
                programme("News", 10),
                programme("Film", 11),
                programme("Quiz", 12),
            ],
            loaded: SystemTime::now(),
        };
        schedule.update(vec![programme("News", 10), programme("Match", 11)]);
        let titles = |s: &Schedule| {
            s.programmes
                .iter()
                .map(|p| p.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(&schedule), ["News", "Match", "Quiz"]);
        schedule.update(Vec::new());
        assert_eq!(titles(&schedule), ["News", "Match", "Quiz"]);
    }
}
