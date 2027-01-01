//! Runs the Sonos client against a fake speaker.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    thread::{self, JoinHandle},
};

use lgtv::Sonos;

/// Answer one request per reply, then return the requests received.
fn fake_sonos(replies: &'static [(u16, &str)]) -> (SocketAddr, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let answer = |(status, body): &(u16, &str)| {
            let mut tcp = BufReader::new(listener.accept().unwrap().0);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                tcp.read_line(&mut request).unwrap();
            }
            let length = request
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length: "))
                .unwrap();
            let mut content = vec![0; length.parse().unwrap()];
            tcp.read_exact(&mut content).unwrap();
            request += std::str::from_utf8(&content).unwrap();
            write!(tcp.get_mut(), "HTTP/1.1 {status} X\r\n\r\n{body}").unwrap();
            request
        };
        replies.iter().map(answer).collect()
    });
    (addr, server)
}

#[test]
fn reads_volume_and_mute() {
    let (addr, server) = fake_sonos(&[
        (200, "<s:Body><CurrentVolume>24</CurrentVolume></s:Body>"),
        (200, "<s:Body><CurrentMute>1</CurrentMute></s:Body>"),
    ]);
    assert_eq!(Sonos::new(addr).volume().unwrap(), (24, true));
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("POST /MediaRenderer/RenderingControl/Control "));
    assert!(requests[0].contains("RenderingControl:1#GetVolume\""));
    assert!(requests[1].contains("RenderingControl:1#GetMute\""));
}

#[test]
fn sends_changes() {
    let (addr, server) = fake_sonos(&[(200, ""), (200, ""), (200, "")]);
    let sonos = Sonos::new(addr);
    sonos.set_volume(30).unwrap();
    sonos.change_volume(-2).unwrap();
    sonos.set_mute(true).unwrap();
    let requests = server.join().unwrap();
    for (request, expected) in requests.iter().zip([
        "<DesiredVolume>30</DesiredVolume>",
        "<Adjustment>-2</Adjustment>",
        "<DesiredMute>1</DesiredMute>",
    ]) {
        assert!(request.contains(expected), "{request}");
    }
}

#[test]
fn reports_a_rejected_request() {
    let (addr, _server) = fake_sonos(&[(500, "<errorCode>402</errorCode>")]);
    let err = Sonos::new(addr).set_volume(30).unwrap_err();
    assert!(format!("{err:#}").contains("500"), "{err:#}");
}

/// A speaker that always answers, with its current level.
fn speaker(level: &Arc<AtomicI64>) -> Sonos {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let level = level.clone();
    thread::spawn(move || {
        for tcp in listener.incoming() {
            let mut tcp = BufReader::new(tcp.unwrap());
            let mut request = String::new();
            while !request.ends_with("</s:Envelope>") {
                let mut byte = [0];
                tcp.read_exact(&mut byte).unwrap();
                request.push(byte[0].into());
            }
            let level = level.load(Ordering::SeqCst);
            write!(
                tcp.get_mut(),
                "HTTP/1.1 200 OK\r\n\r\n<CurrentVolume>{level}</CurrentVolume><CurrentMute>0</CurrentMute>"
            )
            .unwrap();
        }
    });
    Sonos::new(addr)
}

/// Returns which of two speakers, if any, is found when a step changes their
/// levels like this, and whether that settles it.
fn search(before: [i64; 2], after: [i64; 2]) -> (Option<usize>, bool) {
    let levels = before.map(|level| Arc::new(AtomicI64::new(level)));
    let speakers = [speaker(&levels[0]), speaker(&levels[1])];
    let addrs = speakers.each_ref().map(Sonos::addr);
    let search = Sonos::that_moves(speakers.into(), || {
        for (level, after) in levels.iter().zip(after) {
            level.store(after, Ordering::SeqCst);
        }
        Ok(())
    })
    .unwrap();
    let found = search.found.map(|sonos| sonos.addr());
    let found = found.map(|found| addrs.iter().position(|addr| *addr == found).unwrap());
    (found, search.is_conclusive)
}

#[test]
fn finds_the_speaker_that_a_step_moves() {
    assert_eq!(search([20, 24], [20, 26]), (Some(1), true));
    assert_eq!(search([20, 24], [18, 24]), (Some(0), true));
}

#[test]
fn rules_out_speakers_that_do_not_move() {
    assert_eq!(search([20, 24], [20, 24]), (None, true));
}

#[test]
fn is_unsure_when_it_cannot_tell() {
    // Both moved, so at least one was not moved by this TV.
    assert_eq!(search([20, 24], [22, 26]), (None, false));
    // This one could not have gone any lower.
    assert_eq!(search([0, 24], [0, 24]), (None, false));
}

#[test]
fn reads_the_room_from_a_reply_in_chunks() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let mut tcp = BufReader::new(listener.accept().unwrap().0);
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            tcp.read_line(&mut request).unwrap();
        }
        let chunks = "a\r\n<roomName>\r\nb\r\nLiving Room\r\nb\r\n</roomName>\r\n0\r\n\r\n";
        write!(
            tcp.get_mut(),
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}"
        )
        .unwrap();
    });
    assert_eq!(Sonos::new(addr).room().unwrap(), "Living Room");
}
