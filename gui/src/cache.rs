//! Keeps the guide on disk, so that it is there as soon as the app opens.

use std::{collections::HashMap, env, fs, path::PathBuf};

use anyhow::{Context as _, Result};

use crate::{
    schedules::Schedule,
    timeline::minutes,
    worker::{Listing, State},
};

/// How long to keep programmes that are over, in minutes.
const PAST: f64 = 60.0;

/// The TV's address, how far its clock is ahead, its channels and schedules.
type Saved = (String, f64, Vec<Listing>, HashMap<String, Schedule>);

/// This app's folder for files that it can do without.
pub fn folder() -> Option<PathBuf> {
    let home = env::home_dir()?;
    let caches = if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else {
        home.join(".cache")
    };
    Some(caches.join("lgtv"))
}

fn path() -> Option<PathBuf> {
    Some(folder()?.join("guide.json"))
}

/// Replace the guide with the one last saved for the TV at this address, or
/// with nothing.
pub fn restore(state: &mut State, host: &str) {
    let saved = path().and_then(|path| fs::read(path).ok());
    fill(state, host, saved.as_deref().unwrap_or_default());
}

/// Save the guide if it has changed.
pub fn save(state: &mut State) -> Result<()> {
    if !state.guide_changed {
        return Ok(());
    }
    let Some(saved) = encode(state)? else {
        return Ok(());
    };
    state.guide_changed = false;
    let path = path().context("no home directory")?;
    fs::create_dir_all(path.parent().context("no cache folder")?)?;
    Ok(fs::write(path, saved)?)
}

fn encode(state: &State) -> Result<Option<Vec<u8>>> {
    let (Some(host), Some(ahead)) = (&state.setup.current, state.clock_ahead) else {
        return Ok(None);
    };
    let saved = (host, ahead, &state.guide, &state.schedules);
    Ok(Some(serde_json::to_vec(&saved)?))
}

fn fill(state: &mut State, host: &str, saved: &[u8]) {
    state.clock_ahead = None;
    state.guide.clear();
    state.schedules.clear();
    state.guide_changed = false;
    // A file from another version may not be readable, which is no loss.
    let Ok((saved_host, ahead, guide, schedules)) = serde_json::from_slice::<Saved>(saved) else {
        return;
    };
    if saved_host != host {
        return;
    }
    state.clock_ahead = Some(ahead);
    state.guide = guide;
    state.schedules = schedules;
    let oldest = state.now().unwrap_or_default() - PAST;
    state.schedules.retain(|_, schedule| {
        schedule.programmes.retain(|p| minutes(p.end) > oldest);
        !schedule.programmes.is_empty()
    });
    state.update_on_now();
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use lgtv::guide::{Channel, Programme};

    use super::*;

    const HOST: &str = "10.0.0.5";
    const DAY: f64 = 24.0 * 60.0;

    fn programme(title: &str, hour: u16) -> Programme {
        Programme {
            title: title.into(),
            start: [2027, 1, 1, hour, 0, 0],
            end: [2027, 1, 1, hour + 1, 0, 0],
            description: None,
        }
    }

    /// Saved at 10:30, during News.
    fn saved() -> Vec<u8> {
        let mut state = State::default();
        state.setup.current = Some(HOST.into());
        state.set_now(minutes([2027, 1, 1, 10, 30, 0]));
        state.guide.push(Listing {
            channel: Channel {
                id: "one".into(),
                number: "101".into(),
                name: "BBC ONE".into(),
                is_tv: true,
                logo: None,
            },
            on_now: Some(Programme {
                description: Some("Headlines".into()),
                ..programme("News", 10)
            }),
        });
        let schedule = Schedule {
            programmes: vec![
                programme("Early", 6),
                programme("News", 10),
                programme("Film", 11),
            ],
            loaded: SystemTime::now(),
        };
        state.schedules.insert("one".into(), schedule);
        encode(&state).unwrap().unwrap()
    }

    /// As if the file had been saved this many minutes ago.
    fn aged(saved: &[u8], age: f64) -> Vec<u8> {
        let (host, ahead, guide, schedules): Saved = serde_json::from_slice(saved).unwrap();
        serde_json::to_vec(&(host, ahead + age, guide, schedules)).unwrap()
    }

    fn titles(state: &State) -> Vec<&str> {
        let programmes = state.schedules.values().flat_map(|s| &s.programmes);
        programmes.map(|p| p.title.as_str()).collect()
    }

    #[test]
    fn restores_the_guide() {
        let mut state = State::default();
        fill(&mut state, HOST, &saved());
        let on = state.guide[0].on_now.as_ref().unwrap();
        assert_eq!(on.description.as_deref(), Some("Headlines"));
        assert_eq!(titles(&state), ["News", "Film"]);
        let off_by = state.now().unwrap() - minutes([2027, 1, 1, 10, 30, 0]);
        assert!((0.0..1.0).contains(&off_by), "{off_by}");
        assert!(!state.guide_changed);
    }

    #[test]
    fn moves_on_to_what_is_on_now() {
        let mut state = State::default();
        fill(&mut state, HOST, &aged(&saved(), 60.0));
        assert_eq!(state.guide[0].on_now, Some(programme("Film", 11)));

        // Channels last longer than programmes.
        fill(&mut state, HOST, &aged(&saved(), 30.0 * DAY));
        assert_eq!(state.guide[0].on_now, None);
        assert_eq!((state.guide.len(), state.schedules.len()), (1, 0));
    }

    #[test]
    fn ignores_what_it_cannot_use() {
        for (host, file) in [
            ("10.0.0.6", saved()),
            (HOST, b"[1, 2]".to_vec()),
            (HOST, vec![]),
        ] {
            let mut state = State::default();
            fill(&mut state, HOST, &saved());
            fill(&mut state, host, &file);
            assert!(state.guide.is_empty() && state.schedules.is_empty());
            assert!(state.now().is_none());
        }
    }
}
