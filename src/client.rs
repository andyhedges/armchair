//! SSAP client: JSON requests over a websocket, plus the separate "pointer"
//! websocket the TV uses for remote-control buttons.

use std::{
    io::ErrorKind,
    net::{TcpStream, ToSocketAddrs},
    thread::sleep,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tungstenite::{Error, Message, WebSocket, http::Uri, stream::MaybeTlsStream};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// The TV gives up on its own pairing prompt after 120 seconds.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(130);
const BUTTON_GAP: Duration = Duration::from_millis(150);

/// The manifest LG TVs expect. Its signature covers the `signed` section, so
/// that part must not be edited.
const REGISTRATION: &str = include_str!("registration.json");

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// An ID and the name people know it by.
pub type Item = (String, String);

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    /// Where the TV serves the app's icon.
    pub icon: Option<String>,
    /// The colour the icon is meant to be shown on.
    pub color: Option<[u8; 3]>,
}

pub struct Client {
    ws: Socket,
    next_id: u32,
}

impl Client {
    /// Connect to a TV, preferring TLS. Older webOS versions only offer
    /// plain websockets, and some newer firmware only offers TLS.
    pub fn connect(host: &str) -> Result<Self> {
        Self::connect_url(&format!("wss://{host}:3001")).or_else(|tls_err| {
            Self::connect_url(&format!("ws://{host}:3000"))
                .with_context(|| format!("could not connect to the TV at {host} ({tls_err:#})"))
        })
    }

    pub fn connect_url(url: &str) -> Result<Self> {
        Ok(Self {
            ws: open(url)?,
            next_id: 0,
        })
    }

    /// Register with the TV and return the client key to use next time.
    ///
    /// Without a key the TV already knows, it shows a prompt on screen;
    /// `on_prompt` is called while it waits for someone to answer.
    pub fn register(&mut self, key: Option<&str>, on_prompt: impl Fn()) -> Result<String> {
        let mut payload: Value = serde_json::from_str(REGISTRATION)?;
        if let Some(key) = key {
            payload["client-key"] = key.into();
        }
        self.send(&json!({"id": "register_0", "type": "register", "payload": payload}))?;
        loop {
            let msg = self.receive()?;
            match msg["type"].as_str() {
                Some("registered") => {
                    set_read_timeout(&self.ws, REPLY_TIMEOUT)?;
                    return msg["payload"]["client-key"]
                        .as_str()
                        .or(key)
                        .map(str::to_owned)
                        .context("the TV accepted pairing but sent no client key");
                }
                Some("error") => bail!("the TV refused pairing: {}", error_text(&msg)),
                Some("response") if msg["payload"]["pairingType"] == "PROMPT" => {
                    set_read_timeout(&self.ws, PAIRING_TIMEOUT)?;
                    on_prompt();
                }
                _ => {}
            }
        }
    }

    /// Send a request to an SSAP endpoint, e.g. `audio/getVolume`, and return
    /// the payload of its reply.
    pub fn request(&mut self, endpoint: &str, payload: Value) -> Result<Value> {
        let id = self.send_request(endpoint, payload)?;
        loop {
            let mut msg = self.receive().with_context(|| endpoint.to_owned())?;
            if msg["id"] != id.as_str() {
                continue;
            }
            if msg["type"] == "error" || msg["payload"]["returnValue"] == false {
                bail!("{endpoint}: {}", error_text(&msg));
            }
            return Ok(msg["payload"].take());
        }
    }

    /// Whether the TV is on, as opposed to in networked standby.
    pub fn is_on(&mut self) -> Result<bool> {
        match self.request("com.webos.service.tvpower/power/getPowerState", json!({})) {
            Ok(power) => Ok(power_state_is_on(&power)),
            // Older webOS has no power service, but reports no app in standby.
            Err(_) => Ok(self.foreground_app()?.is_some()),
        }
    }

    pub fn foreground_app(&mut self) -> Result<Option<String>> {
        let info = self.request(
            "com.webos.applicationManager/getForegroundAppInfo",
            json!({}),
        )?;
        Ok(info["appId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned))
    }

    /// Turn the TV off. Returns false if it was already off: sending the
    /// command to a TV in standby can switch it back on.
    pub fn power_off(&mut self) -> Result<bool> {
        if !self.is_on()? {
            return Ok(false);
        }
        self.send_request("system/turnOff", json!({}))?;
        // The TV may drop off the network before replying, so only an explicit
        // error counts as failure.
        set_read_timeout(&self.ws, Duration::from_secs(2))?;
        match self.receive() {
            Ok(msg) if msg["type"] == "error" => bail!("system/turnOff: {}", error_text(&msg)),
            _ => Ok(true),
        }
    }

    pub fn set_screen(&mut self, on: bool) -> Result<()> {
        let action = if on { "turnOnScreen" } else { "turnOffScreen" };
        let modern = format!("com.webos.service.tvpower/power/{action}");
        let Err(modern_err) = self.request(&modern, json!({})) else {
            return Ok(());
        };
        let legacy = format!("com.webos.service.tv.power/{action}");
        self.request(&legacy, json!({"standbyMode": "active"}))
            .with_context(|| format!("{modern_err:#}"))?;
        Ok(())
    }

    /// Returns the volume and whether the TV is muted.
    pub fn volume(&mut self) -> Result<(i64, bool)> {
        let reply = self.request("audio/getVolume", json!({}))?;
        // Newer webOS nests the values and renames the mute flag.
        let status = match &reply["volumeStatus"] {
            Value::Null => &reply,
            nested => nested,
        };
        let volume = status["volume"]
            .as_i64()
            .with_context(|| format!("no volume in the TV's reply: {reply}"))?;
        let muted = [&status["muteStatus"], &status["muted"], &reply["mute"]]
            .iter()
            .any(|flag| **flag == true);
        Ok((volume, muted))
    }

    pub fn apps(&mut self) -> Result<Vec<App>> {
        let endpoint = "com.webos.applicationManager/listLaunchPoints";
        let reply = self.request(endpoint, json!({}))?;
        let apps = reply["launchPoints"]
            .as_array()
            .with_context(|| format!("{endpoint}: no apps in the TV's reply"))?;
        Ok(apps
            .iter()
            .filter_map(|app| {
                let id = app["id"].as_str()?;
                Some(App {
                    id: id.to_owned(),
                    name: app["title"].as_str().unwrap_or(id).to_owned(),
                    icon: app["largeIcon"]
                        .as_str()
                        .filter(|url| url.starts_with("http"))
                        .map(str::to_owned),
                    color: app["iconColor"].as_str().and_then(parse_color),
                })
            })
            .collect())
    }

    pub fn launch(&mut self, app_id: &str) -> Result<()> {
        self.request("system.launcher/launch", json!({"id": app_id}))
            .map(drop)
    }

    pub fn inputs(&mut self) -> Result<Vec<Item>> {
        let endpoint = "tv/getExternalInputList";
        let reply = self.request(endpoint, json!({}))?;
        let inputs = reply["devices"]
            .as_array()
            .with_context(|| format!("{endpoint}: no inputs in the TV's reply"))?;
        Ok(inputs
            .iter()
            .filter_map(|input| {
                let id = input["id"].as_str()?;
                let name = input["label"].as_str().unwrap_or(id);
                Some((id.to_owned(), name.to_owned()))
            })
            .collect())
    }

    pub fn switch_input(&mut self, input_id: &str) -> Result<()> {
        self.request("tv/switchInput", json!({"inputId": input_id}))
            .map(drop)
    }

    /// Type in the text box that is open on the TV. Without one, this does
    /// nothing, and the TV does not say so.
    pub fn insert_text(&mut self, text: &str) -> Result<()> {
        self.edit_text("insertText", json!({"text": text, "replace": 0}))
    }

    /// Delete characters before the cursor in the text box open on the TV.
    pub fn delete_text(&mut self, count: usize) -> Result<()> {
        self.edit_text("deleteCharacters", json!({"count": count}))
    }

    /// Confirm the text typed on the TV.
    pub fn enter_text(&mut self) -> Result<()> {
        self.edit_text("sendEnterKey", json!({}))
    }

    fn edit_text(&mut self, action: &str, payload: Value) -> Result<()> {
        self.request(&format!("com.webos.service.ime/{action}"), payload)
            .map(drop)
            .context("could not type on the TV")
    }

    /// Press remote-control buttons in order, e.g. `HOME`, `LEFT`, `ENTER`.
    pub fn press(&mut self, names: &[String]) -> Result<()> {
        let mut buttons = self.buttons()?;
        for name in names {
            buttons.press(name)?;
            // Give menus time to react before the next press.
            sleep(BUTTON_GAP);
        }
        buttons.close()
    }

    /// Open a connection for pressing several buttons over time.
    pub fn buttons(&mut self) -> Result<Buttons> {
        let reply = self.request(
            "com.webos.service.networkinput/getPointerInputSocket",
            json!({}),
        )?;
        let url = reply["socketPath"]
            .as_str()
            .context("the TV did not provide a button socket")?;
        Ok(Buttons(
            open(url).context("could not open the button socket")?,
        ))
    }

    fn send_request(&mut self, endpoint: &str, payload: Value) -> Result<String> {
        self.next_id += 1;
        let id = format!("req_{}", self.next_id);
        self.send(&json!({
            "id": id,
            "type": "request",
            "uri": format!("ssap://{endpoint}"),
            "payload": payload,
        }))?;
        Ok(id)
    }

    fn send(&mut self, msg: &Value) -> Result<()> {
        self.ws
            .send(Message::text(msg.to_string()))
            .context("lost the connection to the TV")
    }

    fn receive(&mut self) -> Result<Value> {
        loop {
            match self.ws.read() {
                Ok(Message::Text(text)) => {
                    return serde_json::from_str(&text).context("the TV sent invalid JSON");
                }
                Ok(Message::Close(_)) => bail!("the TV closed the connection"),
                Ok(_) => {}
                Err(Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    bail!("timed out waiting for the TV to reply")
                }
                Err(e) => return Err(e).context("lost the connection to the TV"),
            }
        }
    }
}

/// The TV's connection for remote-control buttons and its pointer.
pub struct Buttons(Socket);

impl Buttons {
    pub fn press(&mut self, name: &str) -> Result<()> {
        self.send(&format!("type:button\nname:{name}\n\n"))
    }

    /// Move the pointer right and down, showing it if it is hidden. The TV
    /// moves it further the faster it goes.
    pub fn move_pointer(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.send(&format!("type:move\ndx:{dx}\ndy:{dy}\ndown:0\n\n"))
    }

    pub fn click(&mut self) -> Result<()> {
        self.send("type:click\n\n")
    }

    /// Scroll up, or down if negative, by notches of a mouse wheel.
    pub fn scroll(&mut self, notches: i32) -> Result<()> {
        // The TV scrolls one notch each time, however large the number.
        for _ in 0..notches.abs() {
            self.send(&format!("type:scroll\ndx:0\ndy:{}\n\n", notches.signum()))?;
        }
        Ok(())
    }

    fn send(&mut self, message: &str) -> Result<()> {
        self.0
            .send(Message::text(message))
            .context("lost the button connection to the TV")
    }

    /// Finish the closing handshake, so that the last press is not lost.
    pub fn close(mut self) -> Result<()> {
        set_read_timeout(&self.0, Duration::from_secs(1))?;
        self.0.close(None)?;
        while self.0.read().is_ok() {}
        Ok(())
    }
}

fn open(url: &str) -> Result<Socket> {
    let uri: Uri = url.parse()?;
    let tls = uri.scheme_str() == Some("wss");
    let host = uri.host().context("URL has no host")?;
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });
    let addr = (host, port)
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("{host} has no address"))?;

    let tcp = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .with_context(|| format!("port {port}"))?;
    tcp.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    tcp.set_write_timeout(Some(REPLY_TIMEOUT))?;
    tcp.set_nodelay(true)?;

    // Handshake here rather than in tungstenite, which panics if the TV stops
    // answering partway, as it does while shutting down.
    let stream = if tls {
        // Each TV has its own self-signed certificate, so there is no
        // authority to check it against.
        let connector = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(true)
            .danger_accept_invalid_hostnames(true)
            .build()?;
        MaybeTlsStream::NativeTls(connector.connect(host, tcp).map_err(|e| match e {
            native_tls::HandshakeError::Failure(e) => anyhow!("port {port}: {e}"),
            native_tls::HandshakeError::WouldBlock(_) => {
                anyhow!("port {port}: timed out during the TLS handshake")
            }
        })?)
    } else {
        MaybeTlsStream::Plain(tcp)
    };
    let (ws, _) = tungstenite::client(&uri, stream).map_err(|e| anyhow!("port {port}: {e}"))?;
    set_read_timeout(&ws, REPLY_TIMEOUT)?;
    Ok(ws)
}

fn set_read_timeout(ws: &Socket, timeout: Duration) -> Result<()> {
    let tcp = match ws.get_ref() {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::NativeTls(tls) => tls.get_ref(),
        _ => bail!("unsupported stream type"),
    };
    Ok(tcp.set_read_timeout(Some(timeout))?)
}

fn error_text(msg: &Value) -> String {
    [&msg["error"], &msg["payload"]["errorText"]]
        .iter()
        .find_map(|v| v.as_str())
        .map_or_else(|| msg.to_string(), str::to_owned)
}

/// Parse a colour such as `#1ec15f`.
fn parse_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn power_state_is_on(power: &Value) -> bool {
    if matches!(
        power["state"].as_str(),
        None | Some("Power Off" | "Suspend" | "Active Standby")
    ) {
        return false;
    }
    // While shutting down the state is still "Active", but "processing" holds
    // a phrase such as "Request Power Off" or "Prepare Active Standby".
    let processing = power["processing"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    !["power off", "active standby", "suspend"]
        .iter()
        .any(|phrase| processing.contains(phrase))
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, sync::mpsc, thread};

    use tungstenite::accept;

    use super::*;

    #[test]
    fn sends_what_the_tv_expects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let button_url = url.clone();
        let (sender, received) = mpsc::channel();
        // A TV that accepts everything, first on its main connection and then
        // on the one for buttons.
        thread::spawn(move || {
            let mut tv = accept(listener.accept().unwrap().0).unwrap();
            let mut buttons = None;
            while let Ok(Message::Text(text)) = tv.read() {
                let request: Value = serde_json::from_str(&text).unwrap();
                let reply = json!({
                    "id": request["id"],
                    "type": "response",
                    "payload": {"returnValue": true, "socketPath": button_url},
                });
                tv.send(Message::text(reply.to_string())).unwrap();
                let uri = request["uri"].as_str().unwrap();
                if uri.ends_with("getPointerInputSocket") {
                    buttons = Some(accept(listener.accept().unwrap().0).unwrap());
                } else {
                    sender
                        .send(format!("{uri} {}", request["payload"]))
                        .unwrap();
                }
            }
            let mut buttons = buttons.unwrap();
            while let Ok(Message::Text(text)) = buttons.read() {
                sender.send(text.to_string()).unwrap();
            }
        });

        let mut tv = Client::connect_url(&url).unwrap();
        tv.delete_text(2).unwrap();
        tv.insert_text("café").unwrap();
        tv.enter_text().unwrap();
        let mut buttons = tv.buttons().unwrap();
        drop(tv);
        buttons.press("RED").unwrap();
        buttons.move_pointer(12, -3).unwrap();
        buttons.click().unwrap();
        buttons.scroll(-2).unwrap();
        buttons.close().unwrap();
        assert_eq!(
            received.iter().collect::<Vec<_>>(),
            [
                r#"ssap://com.webos.service.ime/deleteCharacters {"count":2}"#,
                r#"ssap://com.webos.service.ime/insertText {"replace":0,"text":"café"}"#,
                "ssap://com.webos.service.ime/sendEnterKey {}",
                "type:button\nname:RED\n\n",
                "type:move\ndx:12\ndy:-3\ndown:0\n\n",
                "type:click\n\n",
                "type:scroll\ndx:0\ndy:-1\n\n",
                "type:scroll\ndx:0\ndy:-1\n\n",
            ]
        );
    }

    #[test]
    fn parses_colors() {
        assert_eq!(parse_color("#1ec15f"), Some([0x1e, 0xc1, 0x5f]));
        assert_eq!(parse_color("red"), None);
        assert_eq!(parse_color("#12"), None);
    }

    #[test]
    fn standby_and_shutdown_are_off() {
        for (power, on) in [
            (json!({"state": "Active"}), true),
            (json!({"state": "Screen Off"}), true),
            (
                json!({"state": "Active", "processing": "Request Screen Saver"}),
                true,
            ),
            (
                json!({"state": "Active", "processing": "Request Power Off"}),
                false,
            ),
            (json!({"state": "Active Standby"}), false),
            (json!({"state": "Suspend"}), false),
            (json!({}), false),
        ] {
            assert_eq!(power_state_is_on(&power), on, "{power}");
        }
    }
}
