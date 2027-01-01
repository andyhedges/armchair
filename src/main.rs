use std::{
    fs,
    io::{ErrorKind, Write, stdout},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use lgtv::{
    Client, Config, Sonos, Speaker, Volume, client::Item, discovery, guide, licences,
    screenshot::Screenshot,
};
use serde_json::{Value, json};

const DISCOVERY_TIME: Duration = Duration::from_secs(4);

/// Control an LG webOS TV over the local network.
#[derive(Parser)]
#[command(name = env!("CARGO_BIN_NAME"), version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List LG TVs on the network
    Discover,
    /// Pair with a TV (accept the prompt it shows)
    Pair {
        /// IP address; found automatically if omitted
        host: Option<String>,
    },
    /// Show power, volume and the current app
    Status,
    /// Wake the TV with Wake-on-LAN
    On,
    /// Turn the TV off
    Off,
    /// Turn just the picture on or off, leaving sound playing
    Screen { state: OnOff },
    /// Show or change the volume: 20, +5, -5, up, down
    Volume {
        #[arg(allow_hyphen_values = true)]
        change: Option<Volume>,
    },
    /// Show or change which speaker's volume is controlled
    Speaker {
        /// "detect" to find out by turning the volume down a step and back up,
        /// or the address of a Sonos
        choice: Option<String>,
    },
    /// Mute the sound
    Mute,
    /// Unmute the sound
    Unmute,
    /// List inputs, or switch to one by ID or name
    Input { name: Option<String> },
    /// List apps, or launch one by ID or name
    App { name: Option<String> },
    /// Show the current channel, or switch to one by number or name
    Channel { channel: Option<String> },
    /// Show what's on now, or one channel's schedule by number or name
    Guide { channel: Option<String> },
    /// Save a picture of what the TV is showing
    Screenshot {
        /// Where to save it; a dated file in this folder if omitted
        file: Option<PathBuf>,
    },
    /// Open a web page in the TV's browser
    Open { url: String },
    /// Resume playback
    Play,
    /// Pause playback
    Pause,
    /// Stop playback
    Stop,
    /// Press remote buttons in order, e.g. home left enter
    Press {
        #[arg(required = true)]
        buttons: Vec<String>,
    },
    /// Show a message on the TV
    Toast { message: String },
    /// Send any request, e.g. raw audio/setVolume '{"volume": 5}'
    Raw {
        endpoint: String,
        #[arg(default_value = "{}")]
        payload: Value,
    },
    /// Show the licences of this program and of the software built into it
    #[command(visible_alias = "licenses")]
    Licences,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum OnOff {
    On,
    Off,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Discover => {
            for tv in find_tvs()? {
                println!("{}  {}", tv.ip, tv.name.as_deref().unwrap_or("LG webOS TV"));
            }
        }
        Command::Pair { host } => pair(host)?,
        Command::On => {
            eprintln!("Waking the TV...");
            Config::load()?.wake(print_prompt)?;
            println!("The TV is on");
        }
        Command::Licences => show_licences()?,
        command => {
            let mut config = Config::load()?;
            let mut tv = config.connect(print_prompt)?;
            run(&mut tv, &mut config, command)?;
        }
    }
    Ok(())
}

fn show_licences() -> Result<()> {
    let text = format!("{}\n{}", licences::OWN, licences::THIRD_PARTY);
    match stdout().write_all(text.as_bytes()) {
        // Whoever was reading, such as `less`, has seen enough.
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}

/// Run a command that needs a connection to the paired TV.
fn run(tv: &mut Client, config: &mut Config, command: Command) -> Result<()> {
    match command {
        Command::Discover | Command::Pair { .. } | Command::On | Command::Licences => {
            unreachable!()
        }
        Command::Status => status(tv, config)?,
        Command::Off => println!(
            "{}",
            if tv.power_off()? {
                "Turning off"
            } else {
                "Already off"
            }
        ),
        Command::Screen { state } => tv.set_screen(state == OnOff::On)?,
        Command::Volume { change } => {
            let mut speaker = Speaker::find(tv, config)?;
            if let Some(change) = change {
                if speaker.will_search(config, change) {
                    eprintln!("Checking whether the speaker is a Sonos…");
                }
                speaker.change_volume(tv, config, change)?;
            }
            print_volume(tv, &speaker)?;
        }
        Command::Speaker { choice } => choose_speaker(tv, config, choice.as_deref())?,
        Command::Mute => Speaker::find(tv, config)?.set_mute(tv, true)?,
        Command::Unmute => Speaker::find(tv, config)?.set_mute(tv, false)?,
        Command::Input { name } => {
            let inputs = tv.inputs()?;
            match name {
                None => print_list(&inputs),
                Some(name) => {
                    let (id, label) = pick(&inputs, &name)?;
                    tv.switch_input(id)?;
                    println!("Switched to {label}");
                }
            }
        }
        Command::App { name } => {
            let apps = tv.apps()?;
            let apps: Vec<Item> = apps.into_iter().map(|a| (a.id, a.name)).collect();
            match name {
                None => print_list(&apps),
                Some(name) => {
                    let (id, title) = pick(&apps, &name)?;
                    tv.launch(id)?;
                    println!("Launched {title}");
                }
            }
        }
        Command::Channel { channel: None } => {
            let channel = guide::tuned(tv)?;
            println!("{} {}", channel.number, channel.name);
        }
        Command::Channel {
            channel: Some(name),
        } => {
            let channel = find_channel(tv, &name)?;
            guide::tune(tv, &channel)?;
            println!("Switched to {} {}", channel.number, channel.name);
        }
        Command::Guide { channel: None } => whats_on(tv)?,
        Command::Guide {
            channel: Some(name),
        } => schedule(tv, &name)?,
        Command::Screenshot { file } => {
            let screenshot = Screenshot::take(tv)?;
            let file = file.unwrap_or_else(|| screenshot.file_name().into());
            fs::write(&file, &screenshot.jpeg).with_context(|| file.display().to_string())?;
            println!("Saved {}", file.display());
        }
        Command::Open { url } => {
            tv.request("system.launcher/open", json!({"target": url}))?;
        }
        Command::Play => drop(tv.request("media.controls/play", json!({}))?),
        Command::Pause => drop(tv.request("media.controls/pause", json!({}))?),
        Command::Stop => drop(tv.request("media.controls/stop", json!({}))?),
        Command::Press { buttons } => {
            let buttons: Vec<_> = buttons.iter().map(|b| b.to_uppercase()).collect();
            tv.press(&buttons)?;
        }
        Command::Toast { message } => {
            tv.request(
                "system.notifications/createToast",
                json!({"message": message}),
            )?;
        }
        Command::Raw { endpoint, payload } => {
            let endpoint = endpoint.trim_start_matches("ssap://");
            println!("{:#}", tv.request(endpoint, payload)?);
        }
    }
    Ok(())
}

fn print_prompt() {
    eprintln!("Accept the pairing request on the TV with its remote (you have 2 minutes)...");
}

fn find_tvs() -> Result<Vec<discovery::Tv>> {
    let tvs = discovery::discover(DISCOVERY_TIME)?;
    if tvs.is_empty() {
        bail!("no LG TV answered; it must be on and on the same network as this computer");
    }
    Ok(tvs)
}

fn pair(host: Option<String>) -> Result<()> {
    let host = match host {
        Some(host) => host,
        None => match find_tvs()?.as_slice() {
            [tv] => tv.ip.to_string(),
            tvs => {
                let ips: Vec<_> = tvs.iter().map(|tv| tv.ip.to_string()).collect();
                bail!(
                    "found several TVs, choose one: armchair pair <{}>",
                    ips.join("|")
                );
            }
        },
    };
    let known = Config::load().ok();
    let config = Config::pair(host, known.as_ref(), print_prompt)?;
    println!("Paired with {}", config.host);
    if config.macs.is_empty() {
        eprintln!("Could not read the TV's MAC addresses, so `armchair on` will not work");
    }
    Ok(())
}

fn status(tv: &mut Client, config: &mut Config) -> Result<()> {
    if !tv.is_on()? {
        println!("Power:   standby");
        return Ok(());
    }
    println!("Power:   on");
    let speaker = Speaker::find(tv, config)?;
    print_volume(tv, &speaker)?;
    if let Some(id) = tv.foreground_app()? {
        let apps = tv.apps()?;
        let title = apps.iter().find(|app| app.id == id).map(|app| &app.name);
        println!("App:     {}", title.unwrap_or(&id));
    }
    Ok(())
}

fn choose_speaker(tv: &mut Client, config: &mut Config, choice: Option<&str>) -> Result<()> {
    let speaker = match choice {
        Some("detect") => Speaker::detect(tv, config)?,
        Some(address) => {
            let ip = address
                .parse()
                .context("expected \"detect\" or an address such as 192.168.1.20")?;
            let sonos = Sonos::at(ip);
            if !sonos.is_playing_tv()? {
                bail!("the Sonos at {ip} is not playing sound from a TV");
            }
            config.sonos = Some(sonos.addr());
            config.save()?;
            Speaker::find(tv, config)?
        }
        None => Speaker::find(tv, config)?,
    };
    match speaker {
        Speaker::Tv => println!("The TV's own volume"),
        Speaker::Sonos(sonos) => println!("Sonos in {} ({})", sonos.room()?, sonos.addr().ip()),
        Speaker::External => println!("An external speaker (up, down and mute only)"),
    }
    Ok(())
}

fn print_volume(tv: &mut Client, speaker: &Speaker) -> Result<()> {
    let (level, muted) = speaker.volume(tv)?;
    let level = level.map_or("unknown".into(), |level| level.to_string());
    let name = speaker.name().map(|name| format!(" on {name}"));
    let muted = if muted { " (muted)" } else { "" };
    println!("Volume:  {level}{}{muted}", name.unwrap_or_default());
    Ok(())
}

fn whats_on(tv: &mut Client) -> Result<()> {
    let mut channels = guide::channels(tv)?;
    channels.retain(|channel| channel.is_tv);
    let width = channels.iter().map(|c| c.name.chars().count()).max();
    let width = width.unwrap_or(0);
    for channel in &channels {
        let Some(on) = guide::current(tv, channel)? else {
            continue;
        };
        let line = format!(
            "{:>4}  {:width$}  {}-{}  {}",
            channel.number,
            channel.name,
            clock(on.start),
            clock(on.end),
            on.title
        );
        // Printed one by one, as asking about every channel takes a while.
        // Stop once nobody is reading, e.g. after `armchair guide | head`.
        if writeln!(stdout(), "{line}").is_err() {
            break;
        }
    }
    Ok(())
}

/// Find a channel by number or name.
fn find_channel(tv: &mut Client, query: &str) -> Result<guide::Channel> {
    let mut channels = guide::channels(tv)?;
    let items: Vec<Item> = channels
        .iter()
        .map(|channel| {
            // So that "itv1" means ITV1 HD and not also ITV1+1.
            let name = channel.name.trim_end_matches(" HD");
            (channel.number.clone(), name.to_owned())
        })
        .collect();
    let (number, _) = pick(&items, query)?;
    let index = channels
        .iter()
        .position(|channel| channel.number == *number)
        .context("channel not found")?;
    Ok(channels.swap_remove(index))
}

fn schedule(tv: &mut Client, name: &str) -> Result<()> {
    let channel = &find_channel(tv, name)?;
    let programmes = guide::upcoming(tv, channel)?;
    if programmes.is_empty() {
        bail!(
            "the TV has no guide for {} {}",
            channel.number,
            channel.name
        );
    }

    let mut text = format!("{} {}\n", channel.number, channel.name);
    let mut day = None;
    for programme in &programmes {
        let [year, month, date, ..] = programme.start;
        if day.replace((year, month, date)) != Some((year, month, date)) {
            text += &format!("\n{year}-{month:02}-{date:02}\n");
        }
        text += &format!("  {}  {}\n", clock(programme.start), programme.title);
        if let Some(description) = &programme.description {
            text += &format!("         {description}\n");
        }
    }
    // Nothing useful to do if the reader has gone away.
    let _ = stdout().write_all(text.as_bytes());
    Ok(())
}

fn clock([_, _, _, hour, minute, _]: guide::Time) -> String {
    format!("{hour:02}:{minute:02}")
}

fn print_list(items: &[Item]) {
    let width = items.iter().map(|(_, name)| name.chars().count()).max();
    for (id, name) in items {
        println!("{name:width$}  {id}", width = width.unwrap_or(0));
    }
}

/// Find an item by ID or name, ignoring case and punctuation so that `hdmi1`
/// finds `HDMI_1`. An exact match wins over a partial one.
fn pick<'a>(items: &'a [Item], query: &str) -> Result<&'a Item> {
    let simplify = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let wanted = simplify(query);
    if wanted.is_empty() {
        bail!("{query:?} does not name anything");
    }
    let find = |matches: &dyn Fn(&str) -> bool| -> Vec<&'a Item> {
        items
            .iter()
            .filter(|(id, name)| matches(&simplify(id)) || matches(&simplify(name)))
            .collect()
    };
    let mut found = find(&|text| text == wanted);
    if found.is_empty() {
        found = find(&|text| text.contains(&wanted));
    }
    match found.as_slice() {
        [item] => Ok(item),
        [] => bail!("nothing matches {query:?}"),
        many => {
            let names: Vec<_> = many
                .iter()
                .map(|(id, name)| format!("{name} ({id})"))
                .collect();
            bail!("{query:?} matches several: {}", names.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        assert!(Cli::try_parse_from(["armchair", "volume", "-5"]).is_ok());
        assert!(Cli::try_parse_from(["armchair", "raw", "a/b", r#"{"x": 1}"#]).is_ok());
    }

    #[test]
    fn picks_by_id_or_name() {
        let items: Vec<Item> = [
            ("HDMI_1", "Apple TV"),
            ("HDMI_2", "PlayStation"),
            ("youtube.leanback.v4", "YouTube"),
            ("youtube.kids", "YouTube Kids"),
        ]
        .map(|(id, name)| (id.into(), name.into()))
        .into();
        let id = |query| pick(&items, query).map(|(id, _)| id.as_str()).ok();
        assert_eq!(id("hdmi1"), Some("HDMI_1"));
        assert_eq!(id("apple"), Some("HDMI_1"));
        assert_eq!(id("youtube"), Some("youtube.leanback.v4"));
        assert_eq!(id("hdmi"), None);
        assert_eq!(id("netflix"), None);
        assert_eq!(id("_"), None);
    }
}
