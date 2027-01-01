//! Whatever sets the volume people hear: the TV, a Sonos, or another speaker.

use std::{
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, bail};
use serde_json::json;

use crate::{Client, Config, Sonos};

/// How far one press on the TV's remote moves a Sonos.
const SONOS_STEP: i64 = 2;
/// How long to go without another search after finding no Sonos, in seconds.
const SEARCH_AGAIN: u64 = 24 * 60 * 60;

pub enum Speaker {
    Tv,
    Sonos(Sonos),
    /// Some other speaker. The TV can turn it up and down, but not say or set
    /// how loud it is.
    External,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Volume {
    Up,
    Down,
    By(i64),
    To(i64),
}

impl Speaker {
    /// Find the speaker in use. This never searches the network, so a Sonos is
    /// only known once a volume step has identified it.
    pub fn find(tv: &mut Client, config: &Config) -> Result<Self> {
        let output = tv.request(
            "com.webos.service.apiadapter/audio/getSoundOutput",
            json!({}),
        );
        let is_external = output.is_ok_and(|reply| {
            reply["soundOutput"]
                .as_str()
                .is_some_and(|name| name.starts_with("external"))
        });
        Ok(match config.sonos.map(Sonos::new) {
            _ if !is_external => Self::Tv,
            // It may be playing music now, or be gone.
            Some(sonos) if sonos.is_playing_tv().unwrap_or(false) => Self::Sonos(sonos),
            _ => Self::External,
        })
    }

    /// Forget any Sonos, then identify the speaker by turning it down a step
    /// and back up.
    pub fn detect(tv: &mut Client, config: &mut Config) -> Result<Self> {
        config.sonos = None;
        config.sonos_ruled_out = None;
        let mut speaker = Self::find(tv, config)?;
        if matches!(speaker, Self::External) {
            speaker.change_volume(tv, config, Volume::Down)?;
            speaker.change_volume(tv, config, Volume::Up)?;
        }
        Ok(speaker)
    }

    /// What to call it, unless it is the TV itself.
    pub fn name(&self) -> Option<&'static str> {
        match self {
            Self::Tv => None,
            Self::Sonos(_) => Some("Sonos"),
            Self::External => Some("External speaker"),
        }
    }

    /// Returns the volume, from 0 to 100, if it can be known, and whether it is
    /// muted.
    pub fn volume(&self, tv: &mut Client) -> Result<(Option<i64>, bool)> {
        let (level, muted) = match self {
            Self::Sonos(sonos) => sonos.volume()?,
            Self::Tv | Self::External => tv.volume()?,
        };
        let is_real = !matches!(self, Self::External);
        Ok((is_real.then_some(level), muted))
    }

    /// Change the volume. A step may also reveal that the speaker is a Sonos,
    /// which is then remembered in `config`.
    pub fn change_volume(
        &mut self,
        tv: &mut Client,
        config: &mut Config,
        change: Volume,
    ) -> Result<()> {
        match (&*self, change) {
            (Self::Sonos(sonos), Volume::Up) => sonos.change_volume(SONOS_STEP),
            (Self::Sonos(sonos), Volume::Down) => sonos.change_volume(-SONOS_STEP),
            (Self::Sonos(sonos), Volume::By(step)) => sonos.change_volume(step),
            (Self::Sonos(sonos), Volume::To(level)) => sonos.set_volume(level),
            (Self::External, Volume::Up | Volume::Down) if self.will_search(config, change) => {
                if let Some(sonos) = step_and_search(tv, config, change)? {
                    *self = Self::Sonos(sonos);
                }
                Ok(())
            }
            (Self::Tv | Self::External, Volume::Up | Volume::Down) => step(tv, change),
            (Self::Tv, Volume::By(step)) => {
                let (level, _) = tv.volume()?;
                set_level(tv, (level + step).clamp(0, 100))
            }
            (Self::Tv, Volume::To(level)) => set_level(tv, level),
            (Self::External, Volume::By(_) | Volume::To(_)) => {
                bail!("the TV can only turn this speaker up or down a step at a time")
            }
        }
    }

    /// Whether this change will first search for a Sonos, which takes a few
    /// seconds.
    pub fn will_search(&self, config: &Config, change: Volume) -> bool {
        let is_recent = |at: u64| now().abs_diff(at) < SEARCH_AGAIN;
        matches!(self, Self::External)
            && matches!(change, Volume::Up | Volume::Down)
            && !config.sonos_ruled_out.is_some_and(is_recent)
    }

    pub fn set_mute(&self, tv: &mut Client, mute: bool) -> Result<()> {
        match self {
            Self::Sonos(sonos) => sonos.set_mute(mute),
            Self::Tv | Self::External => {
                tv.request("audio/setMute", json!({"mute": mute})).map(drop)
            }
        }
    }
}

fn set_level(tv: &mut Client, level: i64) -> Result<()> {
    tv.request("audio/setVolume", json!({"volume": level}))
        .map(drop)
}

fn step(tv: &mut Client, direction: Volume) -> Result<()> {
    let endpoint = if direction == Volume::Up {
        "audio/volumeUp"
    } else {
        "audio/volumeDown"
    };
    tv.request(endpoint, json!({})).map(drop)
}

/// Step the volume through the TV and see whether that moves a Sonos. Others
/// nearby may be playing the sound of other TVs.
fn step_and_search(
    tv: &mut Client,
    config: &mut Config,
    direction: Volume,
) -> Result<Option<Sonos>> {
    // Without a network, or permission to use it, nothing has been ruled out.
    let Ok(players) = Sonos::playing_tv() else {
        step(tv, direction)?;
        return Ok(None);
    };
    let search = Sonos::that_moves(players, || step(tv, direction))?;
    if let Some(sonos) = &search.found {
        config.sonos = Some(sonos.addr());
        config.sonos_ruled_out = None;
    } else if search.is_conclusive {
        config.sonos_ruled_out = Some(now());
    }
    config.save()?;
    Ok(search.found)
}

/// Seconds since 1970.
fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

impl FromStr for Volume {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let number = text.parse().ok().filter(|n| (-100..=100).contains(n));
        match (text, number) {
            ("up", _) => Ok(Self::Up),
            ("down", _) => Ok(Self::Down),
            (_, Some(n)) if text.starts_with(['+', '-']) => Ok(Self::By(n)),
            (_, Some(n)) => Ok(Self::To(n)),
            _ => Err("expected 0 to 100, a change like +5 or -5, up, or down".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_volume() {
        for (text, volume) in [
            ("20", Volume::To(20)),
            ("0", Volume::To(0)),
            ("+5", Volume::By(5)),
            ("-5", Volume::By(-5)),
            ("up", Volume::Up),
            ("down", Volume::Down),
        ] {
            assert_eq!(text.parse(), Ok(volume), "{text}");
        }
        for text in ["101", "loud", "", "1.5"] {
            assert!(text.parse::<Volume>().is_err(), "{text}");
        }
    }
}
