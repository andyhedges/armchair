//! Find webOS TVs and other devices on the local network with SSDP.

use std::{
    collections::BTreeMap,
    io::ErrorKind,
    net::{IpAddr, UdpSocket},
    time::{Duration, Instant},
};

use anyhow::Result;

const SSDP_ADDR: &str = "239.255.255.250:1900";
const WEBOS: &str = "urn:lge-com:service:webos-second-screen:1";
/// Only this service's replies carry the TV's name.
const RENDERER: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";

#[derive(Clone, Debug, PartialEq)]
pub struct Tv {
    pub ip: IpAddr,
    pub name: Option<String>,
}

pub fn discover(wait: Duration) -> Result<Vec<Tv>> {
    let mut found: BTreeMap<IpAddr, (bool, Option<String>)> = BTreeMap::new();
    for (ip, reply) in search(&[WEBOS, RENDERER], wait)? {
        let (is_webos, name) = found.entry(ip).or_default();
        *is_webos |= header(&reply, "ST") == Some(WEBOS);
        if let Some(value) = header(&reply, "DLNADeviceName.lge.com") {
            *name = Some(percent_decode(value));
        }
    }
    Ok(found
        .into_iter()
        .filter(|(_, (is_webos, _))| *is_webos)
        .map(|(ip, (_, name))| Tv { ip, name })
        .collect())
}

/// Collect every reply to a search for the given device or service types. A
/// device may reply more than once.
pub(crate) fn search(targets: &[&str], wait: Duration) -> Result<Vec<(IpAddr, String)>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    // UDP gets lost, so ask twice.
    for target in targets.iter().chain(targets) {
        let search = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: {SSDP_ADDR}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {target}\r\n\r\n"
        );
        socket.send_to(search.as_bytes(), SSDP_ADDR)?;
    }

    let mut replies = Vec::new();
    let deadline = Instant::now() + wait;
    let mut buf = [0; 4096];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((len, from)) => {
                let reply = String::from_utf8_lossy(&buf[..len]).into_owned();
                replies.push((from.ip(), reply));
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(replies)
}

fn header<'a>(reply: &'a str, name: &str) -> Option<&'a str> {
    reply.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(escaped.unwrap_or(bytes[i]));
        i += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_headers_and_names() {
        let reply = "HTTP/1.1 200 OK\r\nst: urn:x:1\r\nDLNADeviceName.lge.com: %5bLG%5d%20webOS%20TV\r\n\r\n";
        assert_eq!(header(reply, "ST"), Some("urn:x:1"));
        assert_eq!(header(reply, "USN"), None);
        let name = header(reply, "dlnadevicename.lge.com").unwrap();
        assert_eq!(percent_decode(name), "[LG] webOS TV");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%é"), "%é");
    }
}
