//! Runs the client against a fake TV that speaks the same protocol.

use std::{
    cell::Cell,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use lgtv::{Client, Config, Speaker, Volume, guide, screenshot::Screenshot};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, accept};

type Server = WebSocket<TcpStream>;

/// Serve one connection with `script` and return the URL to connect to.
fn fake_tv(script: impl FnOnce(&mut Server) + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let mut ws = accept(listener.accept().unwrap().0).unwrap();
        script(&mut ws);
        while ws.read().is_ok() {}
    });
    url
}

fn read(ws: &mut Server) -> Value {
    serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap()
}

fn send(ws: &mut Server, msg: Value) {
    ws.send(Message::text(msg.to_string())).unwrap();
}

fn reply(ws: &mut Server, endpoint: &str, payload: Value) {
    let msg = read(ws);
    assert_eq!(msg["uri"], format!("ssap://{endpoint}"));
    send(
        ws,
        json!({"type": "response", "id": msg["id"], "payload": payload}),
    );
}

#[test]
fn pairs_after_the_prompt_is_accepted() {
    let url = fake_tv(|ws| {
        let msg = read(ws);
        assert_eq!(msg["type"], "register");
        assert!(msg["payload"].get("client-key").is_none());
        send(
            ws,
            json!({"type": "response", "id": "register_0", "payload": {"pairingType": "PROMPT", "returnValue": true}}),
        );
        send(
            ws,
            json!({"type": "registered", "id": "register_0", "payload": {"client-key": "abc"}}),
        );
    });
    let prompts = Cell::new(0);
    let key = Client::connect_url(&url)
        .unwrap()
        .register(None, || prompts.set(prompts.get() + 1))
        .unwrap();
    assert_eq!((key.as_str(), prompts.get()), ("abc", 1));
}

#[test]
fn reuses_a_stored_key_without_a_prompt() {
    let url = fake_tv(|ws| {
        assert_eq!(read(ws)["payload"]["client-key"], "abc");
        send(
            ws,
            json!({"type": "registered", "id": "register_0", "payload": {"client-key": "abc"}}),
        );
    });
    let key = Client::connect_url(&url)
        .unwrap()
        .register(Some("abc"), || panic!("prompted"))
        .unwrap();
    assert_eq!(key, "abc");
}

#[test]
fn reports_a_declined_prompt() {
    let url = fake_tv(|ws| {
        read(ws);
        send(
            ws,
            json!({"type": "error", "id": "register_0", "error": "403 User denied access"}),
        );
    });
    let err = Client::connect_url(&url)
        .unwrap()
        .register(None, || {})
        .unwrap_err();
    assert!(err.to_string().contains("403 User denied access"));
}

#[test]
fn matches_replies_and_reports_errors() {
    let url = fake_tv(|ws| {
        send(
            ws,
            json!({"type": "response", "id": "stale", "payload": {"volume": 99}}),
        );
        reply(
            ws,
            "audio/getVolume",
            json!({"returnValue": true, "volume": 12, "muted": true}),
        );
        reply(
            ws,
            "audio/getVolume",
            json!({"returnValue": true, "volumeStatus": {"volume": 7, "muteStatus": false}}),
        );
        let msg = read(ws);
        send(
            ws,
            json!({"type": "error", "id": msg["id"], "error": "404 no such service or method", "payload": {}}),
        );
        reply(
            ws,
            "tv/switchInput",
            json!({"returnValue": false, "errorText": "no such input"}),
        );
    });
    let mut tv = Client::connect_url(&url).unwrap();
    assert_eq!(tv.volume().unwrap(), (12, true));
    assert_eq!(tv.volume().unwrap(), (7, false));
    let err = tv.request("no/such", json!({})).unwrap_err();
    assert!(err.to_string().contains("404"));
    let err = tv.request("tv/switchInput", json!({})).unwrap_err();
    assert!(err.to_string().contains("no such input"));
}

#[test]
fn never_sends_power_off_to_a_tv_in_standby() {
    let (tx, rx) = mpsc::channel();
    let url = fake_tv(move |ws| {
        reply(
            ws,
            "com.webos.service.tvpower/power/getPowerState",
            json!({"returnValue": true, "state": "Active Standby"}),
        );
        // The next read fails when the client disconnects without sending more.
        tx.send(ws.read().is_ok_and(|msg| msg.is_text())).unwrap();
    });
    let mut tv = Client::connect_url(&url).unwrap();
    assert!(!tv.power_off().unwrap());
    drop(tv);
    assert!(!rx.recv().unwrap(), "sent a command to a TV in standby");
}

#[test]
fn presses_every_button_in_order() {
    let (tx, rx) = mpsc::channel();
    let input_url = fake_tv(move |ws| {
        while let Ok(msg) = ws.read() {
            if msg.is_text() {
                tx.send(msg.to_text().unwrap().to_owned()).unwrap();
            }
        }
    });
    let url = fake_tv(move |ws| {
        reply(
            ws,
            "com.webos.service.networkinput/getPointerInputSocket",
            json!({"returnValue": true, "socketPath": input_url}),
        );
    });
    Client::connect_url(&url)
        .unwrap()
        .press(&["HOME".into(), "ENTER".into()])
        .unwrap();
    let sent: Vec<String> = rx.iter().collect();
    assert_eq!(
        sent,
        ["type:button\nname:HOME\n\n", "type:button\nname:ENTER\n\n"]
    );
}

#[test]
fn a_tv_that_stalls_during_the_tls_handshake_is_an_error() {
    // A TV that is shutting down accepts connections but never answers.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("wss://{}", listener.local_addr().unwrap());
    assert!(Client::connect_url(&url).is_err());
}

#[test]
fn guide_leaves_out_programmes_that_have_finished() {
    let url = fake_tv(|ws| {
        reply(
            ws,
            "tv/getChannelList",
            json!({"channelLogoServerUrl": "http://logos.example/get?path=/img", "channelList": [
                {"channelId": "a", "channelNumber": "101", "imgUrl": "/mnt/tv/logos/one.png", "channelName": "BBC ONE", "TV": true},
                {"channelId": "b", "channelNumber": "700", "channelName": "Radio 1", "TV": false},
            ]}),
        );
        reply(
            ws,
            "com.webos.service.tv.time/getCurrentTime",
            json!({"time":
            {"year": 2026, "month": 12, "day": 31, "hour": 23, "minute": 30, "second": 0}}),
        );
        let on = |name, start, end| json!({"programName": name, "localStartTime": start, "localEndTime": end});
        reply(
            ws,
            "tv/getChannelProgramInfo",
            json!({"programList": [
                on("Finished", "2026,12,31,22,00,00", "2026,12,31,23,30,00"),
                on("Next", "2027,01,01,00,10,00", "2027,01,01,01,00,00"),
                on("Now &...", "2026,12,31,23,30,00", "2027,01,01,00,10,00"),
            ]}),
        );
        let mut now = on("Now &...", "2026,12,31,23,30,00", "2027,01,01,00,10,00");
        now["description"] = "...Then. A show.".into();
        reply(ws, "tv/getChannelCurrentProgramInfo", now);
        reply(
            ws,
            "tv/getChannelCurrentProgramInfo",
            json!({"returnValue": true, "programName": ""}),
        );
    });
    let mut tv = Client::connect_url(&url).unwrap();
    let channels = guide::channels(&mut tv).unwrap();
    assert_eq!([channels[0].is_tv, channels[1].is_tv], [true, false]);
    let logo = "https://logos.example/get?path=/img/one.png";
    assert_eq!(channels[0].logo.as_deref(), Some(logo));
    assert_eq!(channels[1].logo, None);
    let programmes = guide::upcoming(&mut tv, &channels[0]).unwrap();
    let titles: Vec<_> = programmes.iter().map(|p| p.title.as_str()).collect();
    assert_eq!(titles, ["Now & Then", "Next"]);
    assert_eq!(guide::current(&mut tv, &channels[0]).unwrap(), None);
}

#[test]
fn tuning_leaves_an_open_app_for_live_tv() {
    let foreground = "com.webos.applicationManager/getForegroundAppInfo";
    let url = fake_tv(move |ws| {
        let msg = read(ws);
        assert_eq!(msg["uri"], "ssap://tv/openChannel");
        assert_eq!(msg["payload"]["channelId"], "a");
        send(
            ws,
            json!({"type": "response", "id": msg["id"], "payload": {"returnValue": true}}),
        );
        reply(ws, foreground, json!({"appId": "youtube.leanback.v4"}));
        reply(ws, "system.launcher/launch", json!({"returnValue": true}));
        // Already on live TV, so nothing is launched.
        reply(ws, "tv/openChannel", json!({"returnValue": true}));
        reply(ws, foreground, json!({"appId": "com.webos.app.livetv"}));
    });
    let mut tv = Client::connect_url(&url).unwrap();
    let channel = guide::Channel {
        id: "a".into(),
        number: "101".into(),
        name: "BBC ONE".into(),
        is_tv: true,
        logo: None,
    };
    guide::tune(&mut tv, &channel).unwrap();
    guide::tune(&mut tv, &channel).unwrap();
}

#[test]
fn screenshots_are_downloaded_and_named() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let image_url = format!("http://{}/capture.jpg", server.local_addr().unwrap());
    thread::spawn(move || {
        let mut tcp = BufReader::new(server.accept().unwrap().0);
        let mut line = String::new();
        while tcp.read_line(&mut line).unwrap() > 2 {
            line.clear();
        }
        let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\njpeg";
        tcp.get_mut().write_all(reply).unwrap();
    });
    let url = fake_tv(move |ws| {
        let time =
            json!({"year": 2027, "month": 1, "day": 1, "hour": 0, "minute": 5, "second": 12});
        let clock = "com.webos.service.tv.time/getCurrentTime";
        reply(ws, clock, json!({"time": time}));
        reply(ws, "tv/executeOneShot", json!({"imageUri": image_url}));
    });
    let screenshot = Screenshot::take(&mut Client::connect_url(&url).unwrap()).unwrap();
    assert_eq!(screenshot.jpeg, b"jpeg");
    assert_eq!(screenshot.file_name(), "tv-2027-01-01-000512.jpg");
}

/// Never saved by these tests, which would overwrite the real one.
fn config(sonos: Option<SocketAddr>) -> Config {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    Config {
        host: String::new(),
        client_key: String::new(),
        macs: Vec::new(),
        sonos,
        sonos_ruled_out: Some(now.as_secs()),
    }
}

fn sound_output(ws: &mut Server, output: &str) {
    reply(
        ws,
        "com.webos.service.apiadapter/audio/getSoundOutput",
        json!({"returnValue": true, "soundOutput": output}),
    );
}

/// A Sonos that answers once, saying what it is playing.
fn sonos_playing(uri: &'static str) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let mut tcp = listener.accept().unwrap().0;
        let mut request = String::new();
        while !request.ends_with("</s:Envelope>") {
            let mut byte = [0];
            tcp.read_exact(&mut byte).unwrap();
            request.push(byte[0].into());
        }
        write!(tcp, "HTTP/1.1 200 OK\r\n\r\n<CurrentURI>{uri}</CurrentURI>").unwrap();
    });
    addr
}

#[test]
fn uses_a_sonos_only_while_it_plays_the_tv() {
    let tv_sound = "x-sonos-htastream:RINCON_1:spdif";
    for (output, playing, expected) in [
        ("external_arc", tv_sound, Some("Sonos")),
        (
            "external_arc",
            "x-rincon-queue:RINCON_1",
            Some("External speaker"),
        ),
        ("tv_speaker", tv_sound, None),
    ] {
        let url = fake_tv(move |ws| sound_output(ws, output));
        let mut tv = Client::connect_url(&url).unwrap();
        let config = config(Some(sonos_playing(playing)));
        let speaker = Speaker::find(&mut tv, &config).unwrap();
        assert_eq!(speaker.name(), expected, "{output} {playing}");
    }
}

#[test]
fn another_external_speaker_only_takes_steps() {
    let url = fake_tv(|ws| {
        sound_output(ws, "external_arc");
        reply(
            ws,
            "audio/getVolume",
            json!({"returnValue": true, "volume": 1, "muted": true}),
        );
        // The refused changes below must not get here.
        reply(ws, "audio/volumeUp", json!({"returnValue": true}));
    });
    let mut tv = Client::connect_url(&url).unwrap();
    let mut config = config(None);
    let mut speaker = Speaker::find(&mut tv, &config).unwrap();
    assert_eq!(speaker.volume(&mut tv).unwrap(), (None, true));
    for change in [Volume::To(20), Volume::By(5)] {
        assert!(speaker.change_volume(&mut tv, &mut config, change).is_err());
    }
    speaker
        .change_volume(&mut tv, &mut config, Volume::Up)
        .unwrap();
    assert_eq!(speaker.name(), Some("External speaker"));
}
