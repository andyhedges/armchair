//! Wake-on-LAN, the only way to reach a TV that is off.

use std::{net::UdpSocket, thread::sleep, time::Duration};

use anyhow::{Context, Result};

/// Broadcast magic packets for each MAC address. There is no reply, so success
/// only means the packets were sent.
pub fn wake(macs: &[String]) -> Result<()> {
    let packets = macs
        .iter()
        .map(|mac| magic_packet(mac).with_context(|| format!("invalid MAC address {mac}")))
        .collect::<Result<Vec<_>>>()?;
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    // A TV in deep standby can miss a single packet.
    for _ in 0..3 {
        for packet in &packets {
            socket.send_to(packet, "255.255.255.255:9")?;
        }
        sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn magic_packet(mac: &str) -> Option<[u8; 102]> {
    let mut parts = mac.split([':', '-']);
    let mut address = [0; 6];
    for byte in &mut address {
        *byte = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    let mut packet = [0xff; 102];
    packet[6..].as_chunks_mut().0.fill(address);
    Some(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_magic_packets() {
        let packet = magic_packet("01:23:45:67:89:ab").unwrap();
        assert_eq!(packet[..6], [0xff; 6]);
        assert_eq!(packet[6..12], [0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);
        assert_eq!(packet[96..], [0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);
        assert!(magic_packet("01:23:45:67:89").is_none());
        assert!(magic_packet("01:23:45:67:89:ab:cd").is_none());
        assert!(magic_packet("nonsense").is_none());
    }
}
