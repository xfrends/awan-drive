//! The little of STUN (RFC 8489) needed to learn the address other computers see this one at: a
//! binding request, and the mapped address in its answer.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// Public servers that answer binding requests, run by different companies.
pub const SERVERS: &[&str] = &["stun.l.google.com:19302", "stun.cloudflare.com:3478"];

const MAGIC: [u8; 4] = 0x2112_A442_u32.to_be_bytes();
const HEADER: usize = 20;
const BINDING_REQUEST: [u8; 2] = [0x00, 0x01];
const BINDING_SUCCESS: [u8; 2] = [0x01, 0x01];
const XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// Pairs an answer with its request.
pub type TransactionId = [u8; 12];

pub fn request(id: &TransactionId) -> [u8; HEADER] {
    let mut packet = [0; HEADER];
    packet[..2].copy_from_slice(&BINDING_REQUEST);
    packet[4..8].copy_from_slice(&MAGIC);
    packet[8..].copy_from_slice(id);
    packet
}

/// The transaction and address of a successful answer; `None` for any other packet.
pub fn parse(packet: &[u8]) -> Option<(TransactionId, SocketAddr)> {
    if packet.len() < HEADER || packet[..2] != BINDING_SUCCESS || packet[4..8] != MAGIC {
        return None;
    }
    let id: TransactionId = packet[8..HEADER].try_into().ok()?;
    let length = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    let mut rest = packet.get(HEADER..HEADER + length)?;
    while rest.len() >= 4 {
        let kind = u16::from_be_bytes([rest[0], rest[1]]);
        let length = u16::from_be_bytes([rest[2], rest[3]]) as usize;
        let value = rest.get(4..4 + length)?;
        if kind == XOR_MAPPED_ADDRESS {
            return Some((id, mapped(value, &packet[4..HEADER])?));
        }
        // Attributes are padded to four bytes.
        rest = rest.get(4 + length.next_multiple_of(4)..).unwrap_or_default();
    }
    None
}

/// The address is XORed with the magic cookie and transaction id (`mask`).
fn mapped(value: &[u8], mask: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes([*value.get(2)? ^ mask[0], *value.get(3)? ^ mask[1]]);
    let bytes: Vec<u8> = value[4..].iter().zip(mask).map(|(byte, mask)| byte ^ mask).collect();
    let ip = match value[1] {
        1 => IpAddr::from(Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?)),
        2 => IpAddr::from(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?)),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sample answers of RFC 5769, sections 2.2 and 2.3 (only the attributes read here, after
    /// another one that has to be skipped).
    fn answer(address: &[u8]) -> Vec<u8> {
        let id = [0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae];
        let software = b"\x80\x22\x00\x0btest vector ";
        let mut packet = vec![0x01, 0x01, 0, (software.len() + address.len()) as u8];
        packet.extend(MAGIC);
        packet.extend(id);
        packet.extend(software);
        packet.extend(address);
        packet
    }

    #[test]
    fn reads_the_mapped_address() {
        let v4 = answer(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]);
        assert_eq!(parse(&v4).unwrap().1, "192.0.2.1:32853".parse().unwrap());
        let v6 = answer(&[
            0x00, 0x20, 0x00, 0x14, 0x00, 0x02, 0xa1, 0x47, 0x01, 0x13, 0xa9, 0xfa, 0xa5, 0xd3, 0xf1, 0x79, 0xbc, 0x25, 0xf4, 0xb5,
            0xbe, 0xd2, 0xb9, 0xd9,
        ]);
        assert_eq!(parse(&v6).unwrap().1, "[2001:db8:1234:5678:11:2233:4455:6677]:32853".parse().unwrap());
    }

    #[test]
    fn refuses_anything_else() {
        let good = answer(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]);
        for length in 0..good.len() {
            assert_eq!(parse(&good[..length]), None);
        }
        assert_eq!(parse(&request(&[1; 12])), None);
        assert_eq!(parse(&answer(&[0x00, 0x20, 0x00, 0x02, 0x00, 0x01, 0, 0])), None);
    }
}
