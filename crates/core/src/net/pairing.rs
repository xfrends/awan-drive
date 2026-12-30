//! What a device needs to know to reach a host, and the code that carries it there once.

use super::tunnel::random;
use crate::error::{AppError, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// The host's address in its tunnel.
pub const HOST_IP: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 1);
const PREFIX: &str = "awandrive://pair/";
const MIN_SERVER_KEY: usize = 16;
/// Public Nostr relays, used unless the user names others. Devices with different versions of the
/// app still meet as long as one of these stays the same.
const RELAYS: [&str; 5] = ["wss://relay.primal.net", "wss://nos.lol", "wss://relay.snort.social", "wss://purplerelay.com", "wss://nostr.mom"];

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..N).map(|at| u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).ok()).collect();
    bytes?.try_into().ok()
}

/// Where the room of one host is, and its secret. A secret as a whole.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomKey {
    /// Empty for the public relays, other relays as `wss://...` with spaces in between, or the
    /// user's own server as `https://...`. No slashes at the end.
    pub server: String,
    /// The password of the user's own server; empty for relays.
    pub server_key: String,
    /// 32 bytes in hex. The room's name and the key of its messages are made from it.
    pub secret: String,
}

impl RoomKey {
    pub fn new(server: &str, server_key: &str) -> Result<Self> {
        let places: Vec<&str> = server.split([' ', ',', '\n', '\t']).map(|place| place.trim_end_matches('/')).filter(|place| !place.is_empty()).collect();
        let mut key = Self { server: places.join(" "), server_key: server_key.trim().to_string(), secret: hex(&random::<32>()) };
        if key.relays().is_some() {
            key.server_key.clear();
        }
        key.validate()?;
        Ok(key)
    }

    /// The relays the room is on, or `None` if it is on the user's own server.
    pub(super) fn relays(&self) -> Option<Vec<String>> {
        if self.server.is_empty() {
            return Some(RELAYS.map(Into::into).to_vec());
        }
        self.server.starts_with("ws").then(|| self.server.split(' ').map(Into::into).collect())
    }

    pub fn validate(&self) -> Result<()> {
        if unhex::<32>(&self.secret).is_none() {
            return Err(AppError::invalid("room secret"));
        }
        // Only encrypted, since the server's key is sent along; except to this computer, for tests.
        let usable = |address: &str, secure: &str, plain: &str| {
            reqwest::Url::parse(address).is_ok_and(|url| {
                let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
                (url.scheme() == secure || url.scheme() == plain && local) && url.query().is_none() && url.fragment().is_none()
            })
        };
        if let Some(relays) = self.relays() {
            if relays.len() > 10 || !relays.iter().all(|relay| usable(relay, "wss", "ws")) {
                return Err(AppError::new("net_server_url", &*self.server));
            }
            return Ok(());
        }
        if !usable(&self.server, "https", "http") {
            return Err(AppError::new("net_server_url", &*self.server));
        }
        // It goes into a header.
        if self.server_key.len() < MIN_SERVER_KEY || !self.server_key.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
            return Err(AppError::new("net_server_key", "at least 16 letters, digits or signs"));
        }
        Ok(())
    }

    /// Something made from the secret that does not give it away.
    pub(super) fn derive(&self, purpose: &str) -> [u8; 32] {
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, self.secret.as_bytes());
        ring::hmac::sign(&key, purpose.as_bytes()).as_ref().try_into().expect("SHA-256 has 32 bytes")
    }
}

/// What the pairing code says.
#[derive(Clone, PartialEq)]
pub struct Invite {
    pub room: RoomKey,
    /// The host's WireGuard key, so nobody else can answer in its place.
    pub host_key: String,
    pub host_name: String,
    /// Proves to the host that the code is a current one; accepted once.
    pub token: String,
}

impl Invite {
    /// The code is a link: a phone's camera app that reads it as a QR code can open the app.
    pub fn code(&self) -> String {
        let mut bytes = [self.room.secret.as_str(), &self.host_key].iter().filter_map(|text| unhex::<32>(text)).flatten().collect::<Vec<u8>>();
        bytes.extend(unhex::<16>(&self.token).unwrap_or_default());
        for text in [&self.room.server, &self.room.server_key, &self.host_name] {
            bytes.extend((text.len() as u16).to_be_bytes());
            bytes.extend(text.as_bytes());
        }
        PREFIX.to_string() + &URL_SAFE_NO_PAD.encode(bytes)
    }

    pub fn parse(code: &str) -> Result<Self> {
        let bad = || AppError::new("net_code_invalid", "this is not a pairing code");
        // Copied text may have been wrapped.
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = URL_SAFE_NO_PAD.decode(code.strip_prefix(PREFIX).ok_or_else(bad)?).map_err(|_| bad())?;
        let mut rest = &bytes[..];
        let mut take = |length: usize| {
            let (taken, after) = rest.split_at_checked(length)?;
            rest = after;
            Some(taken)
        };
        let mut read = || {
            let (secret, host_key, token) = (hex(take(32)?), hex(take(32)?), hex(take(16)?));
            let mut text = || {
                let length = u16::from_be_bytes(take(2)?.try_into().ok()?);
                String::from_utf8(take(length as usize)?.to_vec()).ok()
            };
            let (server, server_key, host_name) = (text()?, text()?, text()?);
            Some(Self { room: RoomKey { server, server_key, secret }, host_key, host_name, token })
        };
        let invite = read().ok_or_else(bad)?;
        invite.room.validate()?;
        Ok(invite)
    }
}

/// A code as a picture (SVG) for another device's camera.
pub fn qr(code: &str) -> Result<String> {
    let qr = qrcode::QrCode::with_error_correction_level(code, qrcode::EcLevel::L).map_err(|err| AppError::invalid(err.to_string()))?;
    Ok(qr.render::<qrcode::render::svg::Color>().min_dimensions(240, 240).build())
}

/// A paired device's address in the host's tunnel. It follows from its key, so both know it.
pub fn device_ip(key: &[u8; 32]) -> Ipv4Addr {
    let hash = digest(&SHA256, key);
    let number = u16::from_be_bytes([hash.as_ref()[0], hash.as_ref()[1]]);
    // Not the network, the host, or the broadcast address.
    let [high, low] = number.clamp(2, u16::MAX - 1).to_be_bytes();
    Ipv4Addr::new(10, 77, high, low)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_survives_being_copied() {
        let room = RoomKey::new(" https://awan.example.workers.dev/ ", "a password of mine").unwrap();
        assert_eq!(room.server, "https://awan.example.workers.dev");
        let invite = Invite { room, host_key: hex(&[7; 32]), host_name: "Laptop é".into(), token: hex(&[1; 16]) };
        let code = invite.code();
        assert!(Invite::parse(&format!(" {}\n{} ", &code[..40], &code[40..])).unwrap() == invite);
        assert!(qr(&code).unwrap().contains("<svg"));
        for bad in ["", PREFIX, "awandrive://pair/zz", "https://example.com", &code[..code.len() - 4], "awandrive://pair/é"] {
            assert_eq!(Invite::parse(bad).err().unwrap().code, "net_code_invalid", "{bad}");
        }
    }

    #[test]
    fn the_server_key_only_travels_encrypted() {
        let code = |server: &str, key: &str| RoomKey::new(server, key).err().map(|err| err.code);
        assert_eq!(code("http://awan.example.com", "a password of mine").as_deref(), Some("net_server_url"));
        assert_eq!(code("awan.example.com", "a password of mine").as_deref(), Some("net_server_url"));
        assert_eq!(code("https://awan.example.com", "short").as_deref(), Some("net_server_key"));
        assert_eq!(code("https://awan.example.com", "with a\nline break in it").as_deref(), Some("net_server_key"));
        assert_eq!(code("http://127.0.0.1:8787", "a password of mine"), None);
    }

    #[test]
    fn relays_need_no_key() {
        let public = RoomKey::new(" ", "left over").unwrap();
        assert_eq!((public.server.as_str(), public.server_key.as_str(), public.relays().unwrap().len()), ("", "", RELAYS.len()));
        let own = RoomKey::new("wss://a.example.com/, wss://b.example.com", "").unwrap();
        assert_eq!(own.relays().unwrap(), ["wss://a.example.com", "wss://b.example.com"]);
        for bad in ["ws://a.example.com", "wss://a.example.com https://b.example.com", "wss://"] {
            assert_eq!(RoomKey::new(bad, "a password of mine").err().unwrap().code, "net_server_url", "{bad}");
        }
    }
}
