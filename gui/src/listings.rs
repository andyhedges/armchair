//! Describes the programmes in the guide, as the TV only describes what is on
//! now. The descriptions are from Freeview-EPG, a free listing of UK television.

use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    thread::{self, sleep},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context as _, Result};
use lgtv::{
    download::{Downloader, Source},
    guide::{self, Programme},
};
use serde::{Deserialize, Serialize};

use crate::{
    cache,
    schedules::is_on_show,
    timeline::minutes,
    worker::{Shared, State},
};

const URL: &str = "https://raw.githubusercontent.com/dp247/Freeview-EPG/master/epg.xml";
/// The listing is rebuilt every 12 hours.
const REFRESH: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY: Duration = Duration::from_secs(10 * 60);
const CHECK: Duration = Duration::from_millis(250);
/// The TV's clock may be a little off, but time zones are this far apart.
const ZONE_STEP: f64 = 15.0;

/// A week of programmes on each channel, by when they start, in minutes since
/// the start of 1970 in UTC.
#[derive(Default, Deserialize, Serialize)]
pub struct Listings(Vec<HashMap<i64, Entry>>);

#[derive(Deserialize, Serialize)]
struct Entry {
    title: String,
    description: String,
}

impl Listings {
    /// Read the XMLTV format.
    fn parse(xml: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Tv {
            #[serde(default)]
            programme: Vec<Item>,
        }
        #[derive(Deserialize)]
        struct Item {
            #[serde(rename = "@channel")]
            channel: String,
            #[serde(rename = "@start")]
            start: String,
            title: Option<String>,
            desc: Option<String>,
        }

        let tv: Tv = quick_xml::de::from_reader(xml).context("not a TV listing")?;
        let mut channels: HashMap<String, HashMap<i64, Entry>> = HashMap::new();
        for item in tv.programme {
            if let (Some(start), Some(title), Some(description)) =
                (parse_start(&item.start), item.title, item.desc)
                && let (title, Some(description)) = guide::rejoin_title(&title, Some(&description))
            {
                let entry = Entry { title, description };
                channels
                    .entry(item.channel)
                    .or_default()
                    .insert(start, entry);
            }
        }
        Ok(Self(channels.into_values().collect()))
    }

    /// Describe one channel's programmes, given how far the TV's clock is ahead
    /// of UTC. The names of channels differ, so this goes by what is on them.
    pub fn describe(&self, programmes: &mut [Programme], clock_ahead: f64) {
        let zone = (clock_ahead / ZONE_STEP).round() * ZONE_STEP;
        let keys: Vec<_> = programmes
            .iter()
            .map(|p| ((minutes(p.start) - zone).round() as i64, key(&p.title)))
            .collect();
        let find = |channel: &'_ HashMap<i64, Entry>, (start, title): &(i64, String)| {
            let entry = channel.get(start)?;
            is_same(title, &key(&entry.title)).then_some(*start)
        };
        let count = |channel| keys.iter().filter_map(|key| find(channel, key)).count();
        let best = self.0.iter().map(|channel| (count(channel), channel));
        let Some((found, channel)) = best.max_by_key(|(count, _)| *count) else {
            return;
        };
        // Any two channels may happen to have the news at the same time.
        if found * 4 < programmes.len() {
            return;
        }
        for (programme, key) in programmes.iter_mut().zip(&keys) {
            if let Some(entry) = find(channel, key).and_then(|start| channel.get(&start)) {
                if programme.title.ends_with("...") {
                    programme.title.clone_from(&entry.title);
                }
                programme.description = Some(entry.description.clone());
            }
        }
    }
}

/// What is left of a title without the differences between listings.
fn key(title: &str) -> String {
    let title = title.strip_prefix("New: ").unwrap_or(title);
    let letters = title.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// Whether two titles are the same, though either may be cut short.
fn is_same(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a))
}

/// Parse a time such as `20270101183000 +0000`.
fn parse_start(text: &str) -> Option<i64> {
    let (time, zone) = text.split_once(' ')?;
    let field = |from, to| time.get(from..to)?.parse().ok();
    let time = [
        field(0, 4)?,
        field(4, 6)?,
        field(6, 8)?,
        field(8, 10)?,
        field(10, 12)?,
        0,
    ];
    let zone: i64 = zone.parse().ok()?;
    Some(minutes(time) as i64 - (zone / 100 * 60 + zone % 100))
}

/// Keep the listing up to date on a thread, while the timeline is on show.
pub fn start(shared: Shared) {
    thread::spawn(move || {
        while !is_on_show(&shared.lock()) {
            sleep(CHECK);
        }
        // However old it is, it may still describe something.
        let mut loaded = None;
        if let Some((listings, saved)) = restore() {
            set(&shared, listings);
            loaded = Some(saved);
        }
        let mut next_try = Instant::now();
        loop {
            // Setting the computer's clock back can put this in the future.
            let is_fresh = |at: SystemTime| at.elapsed().is_ok_and(|age| age < REFRESH);
            if loaded.is_some_and(is_fresh)
                || Instant::now() < next_try
                || !is_on_show(&shared.lock())
            {
                sleep(CHECK);
                continue;
            }
            // Without this, programmes only lack a description.
            if let Ok(listings) = download() {
                save(&listings);
                set(&shared, listings);
                loaded = Some(SystemTime::now());
            }
            next_try = Instant::now() + RETRY;
        }
    });
}

fn download() -> Result<Listings> {
    Listings::parse(&Downloader::new(Source::Internet).get_large(URL)?)
}

fn set(shared: &Shared, listings: Listings) {
    let ids: Vec<_> = {
        let mut state = shared.lock();
        state.listings = Some(listings);
        state.schedules.keys().cloned().collect()
    };
    // One at a time, so that the window never has to wait long.
    for id in ids {
        shared.lock().describe(&id);
    }
    shared.update(|state| state.guide_changed = true);
}

fn path() -> Option<PathBuf> {
    Some(cache::folder()?.join("listings.json"))
}

fn restore() -> Option<(Listings, SystemTime)> {
    let path = path()?;
    let listings = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    Some((listings, fs::metadata(path).ok()?.modified().ok()?))
}

fn save(listings: &Listings) {
    // Without a copy on disk, it is only downloaded again next time.
    if let (Some(path), Ok(json)) = (path(), serde_json::to_vec(listings)) {
        let _ = path.parent().map(fs::create_dir_all);
        let _ = fs::write(path, json);
    }
}

impl State {
    /// Describe a channel's programmes, as far as the listing knows them.
    pub fn describe(&mut self, channel_id: &str) {
        if let (Some(listings), Some(ahead), Some(schedule)) = (
            &self.listings,
            self.clock_ahead,
            self.schedules.get_mut(channel_id),
        ) {
            listings.describe(&mut schedule.programmes, ahead);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<tv generator-info-name="test">
        <channel id="one.uk"><display-name lang="en">One</display-name></channel>
        <programme channel="one.uk" start="20270701180000 +0000" stop="20270701183000 +0000">
            <title lang="en">News</title>
            <desc lang="en">Headlines &amp; sport.</desc>
            <icon src="https://example.com/news.png" />
        </programme>
        <programme channel="one.uk" start="20270701193000 +0100" stop="20270701203000 +0100">
            <title lang="en">New: Lost Films Of...</title>
            <desc lang="en">...The Army: Found in an attic.</desc>
        </programme>
        <programme channel="one.uk" start="20270701193000 +0000" stop="20270701200000 +0000">
            <title lang="en">Weather</title>
        </programme>
        <programme channel="two.uk" start="20270701180000 +0000" stop="20270701190000 +0000">
            <title lang="en">News</title>
            <desc lang="en">From somewhere else.</desc>
        </programme>
    </tv>"#;

    /// On in July, when British clocks are an hour ahead.
    fn programme(title: &str, hour: u16, minute: u16) -> Programme {
        Programme {
            title: title.into(),
            start: [2027, 7, 1, hour, minute, 0],
            end: [2027, 7, 1, hour + 1, minute, 0],
            description: None,
        }
    }

    fn described(programmes: &[Programme]) -> Vec<(&str, Option<&str>)> {
        programmes
            .iter()
            .map(|p| (p.title.as_str(), p.description.as_deref()))
            .collect()
    }

    #[test]
    fn describes_programmes() {
        let listings = Listings::parse(XML.as_bytes()).unwrap();
        let mut programmes = [
            programme("News", 19, 0),
            programme("Lost Films...", 19, 30),
            programme("Weather", 20, 30),
            programme("News", 21, 0),
        ];
        let expected = [
            ("News", Some("Headlines & sport.")),
            ("New: Lost Films Of The Army", Some("Found in an attic.")),
            ("Weather", None),
            ("News", None),
        ];
        // The TV's clock is 20 seconds slow. Doing it again changes nothing.
        for _ in 0..2 {
            listings.describe(&mut programmes, 59.7);
            assert_eq!(described(&programmes), expected);
        }
    }

    #[test]
    fn leaves_other_channels_alone() {
        let listings = Listings::parse(XML.as_bytes()).unwrap();
        let mut programmes = [
            programme("News", 19, 0),
            programme("Cartoons", 19, 30),
            programme("Cartoons", 20, 30),
            programme("Cartoons", 21, 0),
            programme("Cartoons", 22, 0),
        ];
        listings.describe(&mut programmes, 60.0);
        assert!(programmes.iter().all(|p| p.description.is_none()));
        Listings::default().describe(&mut programmes, 60.0);
        listings.describe(&mut [], 60.0);
    }

    #[test]
    fn rejects_what_is_not_a_listing() {
        assert!(Listings::parse(b"404: Not Found").is_err());
        assert_eq!(parse_start("20270101"), None);
        assert_eq!(parse_start("soon +0000"), None);
    }
}
