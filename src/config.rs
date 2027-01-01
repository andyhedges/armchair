//! The paired TV, stored in `~/.config/lgtv/config.json`.

use std::{
    cell::Cell,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
                bail!("no TV is paired yet, run `armchair pair` first")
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
    /// for someone to accept. It does not ask if it is the TV in `known`, even
    /// at a new address.
    pub fn pair(host: String, known: Option<&Self>, on_prompt: impl Fn()) -> Result<Self> {
        let mut tv = Client::connect(&host)?;
        let mut config = Self::register(&mut tv, host, known, on_prompt)?;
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

    fn register(
        tv: &mut Client,
        host: String,
        known: Option<&Self>,
        on_prompt: impl Fn(),
    ) -> Result<Self> {
        let was_prompted = Cell::new(false);
        let key = known.map(|known| known.client_key.as_str());
        let client_key = tv.register(key, || {
            was_prompted.set(true);
            on_prompt();
        })?;
        Ok(match known {
            Some(known) if !was_prompted.get() => Self {
                host,
                client_key,
                ..known.clone()
            },
            _ => Self {
                host,
                client_key,
                macs: Vec::new(),
                sonos: None,
                sonos_ruled_out: None,
            },
        })
    }

    /// Connect to the paired TV. It only asks to pair again, calling
    /// `on_prompt`, if it has forgotten this computer.
    pub fn connect(&mut self, on_prompt: impl Fn()) -> Result<Client> {
        let mut tv = Client::connect(&self.host).context(
            "is the TV off? If it is on, its address may have changed: run `armchair pair`",
        )?;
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

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, thread};

    use serde_json::Value;
    use tungstenite::{Message, accept};

    use super::*;

    fn paired() -> Config {
        Config {
            host: "10.0.0.5".into(),
            client_key: "old key".into(),
            macs: vec!["01:23:45:67:89:ab".into()],
            sonos: Some(([10, 0, 0, 9], 1400).into()),
            sonos_ruled_out: None,
        }
    }

    /// Register at a new address with a TV that knows this key, and return
    /// the result and how often it asked.
    fn register(tv_knows: &'static str, known: Option<&Config>) -> (Config, u32) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let mut ws = accept(listener.accept().unwrap().0).unwrap();
            let msg: Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            let mut send = |kind, payload| {
                let msg = json!({"type": kind, "id": "register_0", "payload": payload});
                ws.send(Message::text(msg.to_string())).unwrap();
            };
            let mut key = tv_knows;
            if msg["payload"]["client-key"] != tv_knows {
                send("response", json!({"pairingType": "PROMPT"}));
                key = "new key";
            }
            send("registered", json!({"client-key": key}));
        });
        let prompts = Cell::new(0);
        let mut tv = Client::connect_url(&url).unwrap();
        let ask = || prompts.set(prompts.get() + 1);
        let config = Config::register(&mut tv, "10.0.0.6".into(), known, ask).unwrap();
        (config, prompts.get())
    }

    #[test]
    fn a_known_tv_does_not_ask_again() {
        let (config, prompts) = register("old key", Some(&paired()));
        assert_eq!(prompts, 0);
        let moved = Config {
            host: "10.0.0.6".into(),
            ..paired()
        };
        assert_eq!(config, moved);
    }

    #[test]
    fn a_different_tv_asks_and_starts_afresh() {
        for known in [Some(&paired()), None] {
            let (config, prompts) = register("another key", known);
            assert_eq!(prompts, 1);
            assert_eq!(config.client_key, "new key");
            assert_eq!((config.macs.len(), config.sonos), (0, None));
        }
    }
}
