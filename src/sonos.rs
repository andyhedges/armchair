//! Volume control for a Sonos speaker that plays the TV's sound.
//!
//! The TV only sends such a speaker volume steps, and the level it reports is
//! unrelated to the speaker's own, so the speaker is controlled directly.

use std::{
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

use crate::discovery;

const PORT: u16 = 1400;
const PLAYER: &str = "urn:schemas-upnp-org:device:ZonePlayer:1";
const SEARCH_TIME: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a speaker may take to follow a volume step sent by the TV.
const MOVE_TIME: Duration = Duration::from_secs(2);
const MOVE_CHECK: Duration = Duration::from_millis(150);

pub struct Sonos {
    addr: SocketAddr,
}

/// What came of looking for the speaker that a volume step moves.
pub struct Search {
    pub found: Option<Sonos>,
    /// Whether finding none means that there is none.
    pub is_conclusive: bool,
}

impl Sonos {
    pub fn new(addr: SocketAddr) -> Self {
        Self { addr }
    }

    pub fn at(ip: IpAddr) -> Self {
        Self::new((ip, PORT).into())
    }

    /// Find all speakers playing sound from a TV, whichever TV that is.
    pub fn playing_tv() -> Result<Vec<Self>> {
        let mut ips: Vec<_> = discovery::search(&[PLAYER], SEARCH_TIME)?
            .into_iter()
            .map(|(ip, _)| ip)
            .collect();
        ips.sort();
        ips.dedup();
        Ok(ips
            .into_iter()
            .map(Self::at)
            .filter(|player| player.is_playing_tv().unwrap_or(false))
            .collect())
    }

    /// Find the speaker whose volume `step` changes.
    pub fn that_moves(players: Vec<Self>, step: impl FnOnce() -> Result<()>) -> Result<Search> {
        let level = |player: &Self| player.volume().ok().map(|(level, _)| level);
        let mut before: Vec<_> = players
            .into_iter()
            .filter_map(|player| Some((level(&player)?, player)))
            .collect();
        step()?;
        let deadline = Instant::now() + MOVE_TIME;
        while !before.is_empty() && Instant::now() < deadline {
            sleep(MOVE_CHECK);
            let has_moved =
                |(old, player): &(i64, Self)| level(player).is_some_and(|new| new != *old);
            let moved: Vec<_> = (0..before.len())
                .filter(|&i| has_moved(&before[i]))
                .collect();
            match moved[..] {
                [] => {}
                [i] => {
                    return Ok(Search {
                        found: Some(before.swap_remove(i).1),
                        is_conclusive: true,
                    });
                }
                // Someone else is changing one of them.
                _ => {
                    return Ok(Search {
                        found: None,
                        is_conclusive: false,
                    });
                }
            }
        }
        Ok(Search {
            found: None,
            // At either end of its range, a speaker may not have been able to move.
            is_conclusive: before.iter().all(|(level, _)| (1..100).contains(level)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Returns the volume, from 0 to 100, and whether the speaker is muted.
    pub fn volume(&self) -> Result<(i64, bool)> {
        let level = self.render("GetVolume", "")?;
        let level = tag(&level, "CurrentVolume")?.parse()?;
        let muted = self.render("GetMute", "")?;
        Ok((level, tag(&muted, "CurrentMute")? == "1"))
    }

    pub fn set_volume(&self, level: i64) -> Result<()> {
        let level = format!("<DesiredVolume>{level}</DesiredVolume>");
        self.render("SetVolume", &level).map(drop)
    }

    /// Change the volume by a step; the speaker keeps it within 0 to 100.
    pub fn change_volume(&self, step: i64) -> Result<()> {
        let step = format!("<Adjustment>{step}</Adjustment>");
        self.render("SetRelativeVolume", &step).map(drop)
    }

    pub fn set_mute(&self, mute: bool) -> Result<()> {
        let mute = format!("<DesiredMute>{}</DesiredMute>", u8::from(mute));
        self.render("SetMute", &mute).map(drop)
    }

    /// The name of the room it is in.
    pub fn room(&self) -> Result<String> {
        let url = format!("http://{}/xml/device_description.xml", self.addr);
        let request = ureq::get(url).config().timeout_global(Some(REPLY_TIMEOUT));
        let description = request
            .build()
            .call()
            .and_then(|mut reply| reply.body_mut().read_to_string())
            .with_context(|| format!("Sonos at {}", self.addr))?;
        tag(&description, "roomName").map(str::to_owned)
    }

    pub fn is_playing_tv(&self) -> Result<bool> {
        let media = self.call("AVTransport", "GetMediaInfo", "")?;
        Ok(tag(&media, "CurrentURI")?.starts_with("x-sonos-htastream:"))
    }

    fn render(&self, action: &str, args: &str) -> Result<String> {
        let args = format!("<Channel>Master</Channel>{args}");
        self.call("RenderingControl", action, &args)
    }

    fn call(&self, service: &str, action: &str, args: &str) -> Result<String> {
        self.post(service, action, args)
            .with_context(|| format!("Sonos at {}: {action}", self.addr))
    }

    fn post(&self, service: &str, action: &str, args: &str) -> Result<String> {
        let urn = format!("urn:schemas-upnp-org:service:{service}:1");
        let body = format!(
            r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{urn}"><InstanceID>0</InstanceID>{args}</u:{action}></s:Body></s:Envelope>"#
        );
        let request = format!(
            "POST /MediaRenderer/{service}/Control HTTP/1.1\r\n\
             Host: {}\r\n\
             Connection: close\r\n\
             Content-Type: text/xml; charset=\"utf-8\"\r\n\
             Content-Length: {}\r\n\
             SOAPAction: \"{urn}#{action}\"\r\n\r\n{body}",
            self.addr,
            body.len()
        );
        let mut tcp = TcpStream::connect_timeout(&self.addr, CONNECT_TIMEOUT)?;
        tcp.set_read_timeout(Some(REPLY_TIMEOUT))?;
        tcp.set_write_timeout(Some(REPLY_TIMEOUT))?;
        tcp.write_all(request.as_bytes())?;
        let mut reply = String::new();
        tcp.read_to_string(&mut reply)?;

        let status = reply.lines().next().unwrap_or_default();
        if status.split(' ').nth(1) != Some("200") {
            bail!("unexpected reply {status:?}");
        }
        Ok(reply)
    }
}

/// The text inside the first `<name>` element.
fn tag<'a>(xml: &'a str, name: &str) -> Result<&'a str> {
    xml.split_once(&format!("<{name}>"))
        .and_then(|(_, rest)| rest.split_once('<'))
        .map(|(text, _)| text)
        .with_context(|| format!("no {name} in the reply"))
}
