//! The paired TV, stored in `~/.config/lgtv/config.json`.

use std::{
    env, fs,
    io::{ErrorKind, Write},
    net::SocketAddr,
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{Client, wol};

const WAKE_TIME: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize, Deserialize)]
pub struct Config {
    pub host: String,
    /// Grants control of the TV, so the file is only readable by its owner.
    pub client_key: String,
    /// Used to wake the TV when it is off.
    pub macs: Vec<String>,
    /// The Sonos speaker playing the TV's sound, once one has been found.
    pub sonos: Option<SocketAddr>,
    /// When a search last found no such speaker, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sonos_ruled_out: Option<u64>,
}

impl Config {
    pub fn path() -> Result<PathBuf> {
        let base = match env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => env::home_dir()
                .context("no home directory")?
                .join(".config"),
        };
        Ok(base.join("lgtv/config.json"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                bail!("no TV is paired yet, run `lgtv pair` first")
            }
            Err(e) => return Err(e).with_context(|| path.display().to_string()),
        };
        serde_json::from_str(&text).with_context(|| path.display().to_string())
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        fs::create_dir_all(path.parent().context("config path has no parent")?)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&path)
            .and_then(|mut file| file.write_all(&serde_json::to_vec_pretty(self)?))
            .with_context(|| path.display().to_string())
    }

    /// Pair with a TV and save it. `on_prompt` is called while the TV waits
    /// for someone to accept.
    pub fn pair(host: String, on_prompt: impl Fn()) -> Result<Self> {
        let mut tv = Client::connect(&host)?;
        let mut config = Self {
            client_key: tv.register(None, on_prompt)?,
            host,
            macs: Vec::new(),
            sonos: None,
            sonos_ruled_out: None,
        };
        // Save before asking for anything else, so a failure below does not
        // mean pairing again.
        config.save()?;
        if let Ok(info) = tv.request("com.webos.service.connectionmanager/getinfo", json!({})) {
            config.macs = ["wiredInfo", "wifiInfo"]
                .iter()
                .filter_map(|name| info[name]["macAddress"].as_str())
                .map(str::to_owned)
                .collect();
            config.save()?;
        }
        Ok(config)
    }

    /// Connect to the paired TV. It only asks to pair again, calling
    /// `on_prompt`, if it has forgotten this computer.
    pub fn connect(&mut self, on_prompt: impl Fn()) -> Result<Client> {
        let mut tv = Client::connect(&self.host)
            .context("is the TV off? If it is on, its address may have changed: pair it again")?;
        let key = tv.register(Some(&self.client_key), on_prompt)?;
        if key != self.client_key {
            self.client_key = key;
            self.save()?;
        }
        Ok(tv)
    }

    /// Turn the TV on with Wake-on-LAN and wait until it is.
    pub fn wake(&mut self, on_prompt: impl Fn()) -> Result<Client> {
        if self.macs.is_empty() {
            bail!("no MAC address known for the TV; pair it again while it is on");
        }
        let deadline = Instant::now() + WAKE_TIME;
        while Instant::now() < deadline {
            // Keep sending: a TV that is still shutting down ignores the signal.
            wol::wake(&self.macs)?;
            if let Ok(mut tv) = self.connect(&on_prompt)
                && matches!(tv.is_on(), Ok(true))
            {
                return Ok(tv);
            }
            sleep(Duration::from_secs(1));
        }
        bail!(
            "the TV did not come on; check that turning on via Wi-Fi or \"Mobile TV On\" is enabled in its settings"
        )
    }
}
