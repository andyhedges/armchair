//! The TV's channels, and what is on them.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Client;

/// The most a description is taken to hold of a title that was cut short.
const LONGEST_TITLE_END: usize = 40;

/// The app that shows channels.
pub const LIVE_TV: &str = "com.webos.app.livetv";

/// Year, month, day, hour, minute and second, in the TV's local time.
pub type Time = [u16; 6];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Channel {
    pub id: String,
    pub number: String,
    pub name: String,
    pub is_tv: bool,
    /// Where to download the channel's logo.
    pub logo: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Programme {
    pub title: String,
    pub start: Time,
    pub end: Time,
    /// The TV itself only describes the programme that is on now.
    pub description: Option<String>,
}

pub fn channels(tv: &mut Client) -> Result<Vec<Channel>> {
    let reply = tv.request("tv/getChannelList", json!({}))?;
    let channels = reply["channelList"]
        .as_array()
        .context("the TV sent no channel list; are its channels tuned?")?;
    Ok(channels
        .iter()
        .filter_map(|info| {
            Some(Channel {
                logo: logo_url(&reply, info),
                ..channel(info)?
            })
        })
        .collect())
}

/// The channel being watched. Fails if the TV is showing something else.
pub fn tuned(tv: &mut Client) -> Result<Channel> {
    let reply = tv.request("tv/getCurrentChannel", json!({}))?;
    channel(&reply).context("the TV is not tuned to a channel")
}

fn channel(info: &Value) -> Option<Channel> {
    let text = |key: &str| info[key].as_str().map(str::to_owned);
    Some(Channel {
        id: text("channelId")?,
        number: text("channelNumber")?,
        name: text("channelName")?,
        // Only the channel list says which are radio stations.
        is_tv: info["TV"] != false,
        logo: None,
    })
}

/// The TV gives the path of its own copy of a logo, which it does not serve.
/// LG's server has the same file.
fn logo_url(list: &Value, info: &Value) -> Option<String> {
    let server = list["channelLogoServerUrl"].as_str()?;
    let (_, file) = info["imgUrl"].as_str()?.rsplit_once('/')?;
    let server = server.strip_prefix("http://")?;
    (!file.is_empty()).then(|| format!("https://{server}/{file}"))
}

/// Switch to a channel, leaving any app that is open.
pub fn tune(tv: &mut Client, channel: &Channel) -> Result<()> {
    tv.request("tv/openChannel", json!({"channelId": channel.id}))?;
    if tv.foreground_app()?.as_deref() != Some(LIVE_TV) {
        tv.launch(LIVE_TV)?;
    }
    Ok(())
}

/// What is on a channel now, if the TV knows.
pub fn current(tv: &mut Client, channel: &Channel) -> Result<Option<Programme>> {
    let payload = json!({"channelId": channel.id});
    let reply = tv.request("tv/getChannelCurrentProgramInfo", payload)?;
    Ok(programme(&reply))
}

/// Everything the TV knows to be on a channel, in order. This includes some of
/// the past, and has no descriptions.
pub fn schedule(tv: &mut Client, channel: &Channel) -> Result<Vec<Programme>> {
    let payload = json!({"channelId": channel.id});
    let reply = tv.request("tv/getChannelProgramInfo", payload)?;
    let mut programmes: Vec<_> = reply["programList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(programme)
        .collect();
    programmes.sort_by_key(|programme| programme.start);
    Ok(programmes)
}

/// What is on a channel from now on, in order.
pub fn upcoming(tv: &mut Client, channel: &Channel) -> Result<Vec<Programme>> {
    let now = now(tv)?;
    let mut programmes = schedule(tv, channel)?;
    programmes.retain(|programme| programme.end > now);
    // The schedule has no descriptions, and so no full titles either.
    if let (Some(first), Some(on)) = (programmes.first_mut(), current(tv, channel)?)
        && first.start == on.start
    {
        *first = on;
    }
    Ok(programmes)
}

/// The TV's own clock, which its guide times are relative to.
pub fn now(tv: &mut Client) -> Result<Time> {
    let reply = tv.request("com.webos.service.tv.time/getCurrentTime", json!({}))?;
    let mut time = Time::default();
    for (field, key) in time
        .iter_mut()
        .zip(["year", "month", "day", "hour", "minute", "second"])
    {
        *field = reply["time"][key]
            .as_u64()
            .and_then(|value| value.try_into().ok())
            .with_context(|| format!("no {key} in the TV's clock: {reply}"))?;
    }
    Ok(time)
}

fn programme(info: &Value) -> Option<Programme> {
    let text = |key: &str| info[key].as_str().filter(|text| !text.is_empty());
    let (title, description) = rejoin_title(text("programName")?, text("description"));
    Some(Programme {
        title,
        start: parse_time(text("localStartTime")?)?,
        end: parse_time(text("localEndTime")?)?,
        description,
    })
}

/// Broadcasters cut long titles short and carry on in the description, as in
/// "Steps &..." and "...Blue. Join pop legends". Put such a title back together.
pub fn rejoin_title(title: &str, description: Option<&str>) -> (String, Option<String>) {
    let rejoin = || {
        let start = title.trim_end().strip_suffix("...")?;
        let rest = description?.trim_start().strip_prefix("...")?;
        let (end, mark) = rest.char_indices().find(|&(i, c)| {
            let after = &rest[i + c.len_utf8()..];
            matches!(c, '.' | ':' | '!' | '?') && (after.is_empty() || after.starts_with(' '))
        })?;
        // Without a clear end to the title, this would take in the description.
        if end > LONGEST_TITLE_END {
            return None;
        }
        let after = end + mark.len_utf8();
        let title_end = if matches!(mark, '!' | '?') {
            after
        } else {
            end
        };
        let title = format!("{} {}", start.trim_end(), rest[..title_end].trim());
        let description = rest[after..].trim();
        Some((
            title,
            (!description.is_empty()).then(|| description.to_owned()),
        ))
    };
    rejoin().unwrap_or_else(|| (title.to_owned(), description.map(str::to_owned)))
}

/// Parse the TV's `2026,12,31,23,05,00` format.
fn parse_time(text: &str) -> Option<Time> {
    let fields: Vec<u16> = text
        .split(',')
        .map(|field| field.parse().ok())
        .collect::<Option<_>>()?;
    fields.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejoins_titles_cut_short() {
        for (title, description, full_title, rest) in [
            (
                "The Big NYE Party with Steps &...",
                "...Blue. Join pop legends",
                "The Big NYE Party with Steps & Blue",
                Some("Join pop legends"),
            ),
            (
                "Messages Home: Lost Films Of...",
                "...The British Army: Heart-warming",
                "Messages Home: Lost Films Of The British Army",
                Some("Heart-warming"),
            ),
            ("Ready...", "...Steady!", "Ready Steady!", None),
            // Nothing to join.
            ("Hulk", "...and more", "Hulk", Some("...and more")),
            (
                "Millionaire...",
                "A special.",
                "Millionaire...",
                Some("A special."),
            ),
            // No clear end to the title.
            (
                "The Blue of the Night with...",
                "...Bernard ClarkeThe Blue of the Night connects landscapes.",
                "The Blue of the Night with...",
                Some("...Bernard ClarkeThe Blue of the Night connects landscapes."),
            ),
        ] {
            let rest = rest.map(str::to_owned);
            assert_eq!(
                rejoin_title(title, Some(description)),
                (full_title.to_owned(), rest)
            );
        }
        assert_eq!(rejoin_title("Cut...", None), ("Cut...".to_owned(), None));
    }

    #[test]
    fn parses_times() {
        let time = parse_time("2026,12,31,23,05,00").unwrap();
        assert_eq!(time, [2026, 12, 31, 23, 5, 0]);
        assert!(time < parse_time("2027,01,01,00,00,00").unwrap());
        assert_eq!(parse_time("2026,12,31"), None);
        assert_eq!(parse_time("soon"), None);
    }
}
