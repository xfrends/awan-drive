//! Talking in a host's room: encrypted messages to everyone else in it.
//!
//! The room is on public Nostr relays, several at once, or on the user's own server. They all see
//! the devices' network addresses and when they are there, but not what is said.

use super::pairing::{hex, RoomKey};
use super::tunnel::random;
use crate::error::{AppError, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use k256::schnorr::SigningKey;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as Frame};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

/// Of Nostr events: one of those that are not stored (20000 to 29999).
const KIND: u32 = 24077;
const MAX_FRAME: usize = 64 * 1024;
/// How long a message waits for a server that is still connecting.
const FRESH: Duration = Duration::from_secs(15);
const RETRY_FIRST: Duration = Duration::from_secs(2);
const RETRY_MOST: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The user's own server answers these without waking up. Often enough to keep routers from forgetting the
/// connection, and to notice that it is gone.
const PING_EVERY: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Message {
    /// A device wants to connect to the host, and may be found at `addresses`.
    /// `call` is random and comes back in the answer, so that an old answer cannot be used again.
    Call { call: String, from: String, name: String, token: Option<String>, addresses: Vec<SocketAddr> },
    /// The host lets it in, and may be found at `addresses`.
    Answer { to: String, call: String, name: String, addresses: Vec<SocketAddr> },
    /// The host does not know the device, or its code is used up.
    Refused { to: String, call: String },
}

struct Sealer(LessSafeKey);

impl Sealer {
    fn new(room: &RoomKey) -> Self {
        Self(LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &room.derive("messages")).expect("a 32-byte key")))
    }

    fn seal(&self, message: &Message) -> Vec<u8> {
        let nonce: [u8; NONCE_LEN] = random();
        let mut text = serde_json::to_vec(message).expect("plain data");
        self.0.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut text).expect("a short message");
        [&nonce[..], &text].concat()
    }

    fn open(&self, sealed: &[u8]) -> Option<Message> {
        let (nonce, text) = sealed.split_at_checked(NONCE_LEN)?;
        let mut text = text.to_vec();
        let text = self.0.open_in_place(Nonce::try_assume_unique_for_key(nonce).ok()?, Aad::empty(), &mut text).ok()?;
        serde_json::from_slice(text).ok()
    }
}

/// One server the room is on.
#[derive(Clone)]
enum Place {
    /// The user's own one (`server/`).
    Own { url: String, key: String },
    /// A Nostr relay: it passes signed events on to everyone who asked for their tag.
    Relay { url: String, tag: String },
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn failed(err: WsError) -> AppError {
    match err {
        WsError::Http(answer) => match answer.status().as_u16() {
            401 => AppError::new("net_server_refused", "the server does not accept this key"),
            503 => AppError::new("net_server_setup", "SERVER_KEY is not set on the server"),
            404 => AppError::new("net_server_url", "there is no Awan Drive server at this address"),
            status => AppError::new("net_server", format!("the server answered {status}")),
        },
        err => AppError::new("net_server", err.to_string()),
    }
}

/// What came from a server.
enum Heard {
    Sealed(Vec<u8>),
    /// The relay knows what to pass on from here.
    Ready,
    Nothing,
}

impl Place {
    fn all(room: &RoomKey) -> Vec<Self> {
        let name = hex(&room.derive("name"));
        match room.relays() {
            Some(relays) => relays.into_iter().map(|url| Self::Relay { url, tag: name.clone() }).collect(),
            None => vec![Self::Own { url: format!("{}/v1/room/{name}", room.server.replacen("http", "ws", 1)), key: room.server_key.clone() }],
        }
    }

    async fn connect(&self) -> Result<Socket> {
        let (Self::Own { url, .. } | Self::Relay { url, .. }) = self;
        let mut request = url.as_str().into_client_request().map_err(failed)?;
        if let Self::Own { key, .. } = self {
            let key = format!("Bearer {key}").parse().map_err(|_| AppError::new("net_server_key", "not usable in a header"))?;
            request.headers_mut().insert("Authorization", key);
        }
        let limits = WebSocketConfig::default().max_message_size(Some(MAX_FRAME)).max_frame_size(Some(MAX_FRAME));
        let tls = Connector::Rustls(Arc::new(crate::s3::tls()));
        let (mut socket, _) = tokio_tungstenite::connect_async_tls_with_config(request, Some(limits), true, Some(tls)).await.map_err(failed)?;
        if let Self::Relay { tag, .. } = self {
            let ask = json!(["REQ", "awan", { "kinds": [KIND], "#x": [tag] }]).to_string();
            socket.send(Frame::Text(ask.into())).await.map_err(failed)?;
            loop {
                let frame = socket.next().await.ok_or_else(|| AppError::new("net_server", "the relay hung up"))?.map_err(failed)?;
                if let Heard::Ready = self.read(frame)? {
                    break;
                }
            }
        }
        Ok(socket)
    }

    fn write(&self, author: &SigningKey, sealed: Vec<u8>) -> Frame {
        match self {
            Self::Own { .. } => Frame::Binary(sealed.into()),
            Self::Relay { tag, .. } => Frame::Text(json!(["EVENT", event(author, tag, &STANDARD.encode(sealed))]).to_string().into()),
        }
    }

    fn ping(&self) -> Frame {
        match self {
            Self::Own { .. } => Frame::Text("ping".into()),
            Self::Relay { .. } => Frame::Ping(Default::default()),
        }
    }

    fn read(&self, frame: Frame) -> Result<Heard> {
        match (self, frame) {
            (_, Frame::Close(_)) => Err(AppError::new("net_server", "the server hung up")),
            (Self::Own { .. }, Frame::Binary(sealed)) => Ok(Heard::Sealed(sealed.to_vec())),
            (Self::Relay { .. }, Frame::Text(text)) => {
                let message: Value = serde_json::from_str(&text).unwrap_or_default();
                let said = |at: usize| AppError::new("net_server", message[at].as_str().unwrap_or_default().chars().take(200).collect::<String>());
                match message[0].as_str() {
                    Some("EVENT") => Ok(message[2]["content"].as_str().and_then(|text| STANDARD.decode(text).ok()).map_or(Heard::Nothing, Heard::Sealed)),
                    Some("EOSE") => Ok(Heard::Ready),
                    Some("CLOSED") => Err(said(2)),
                    Some("OK") if message[2] == false => Err(said(3)),
                    _ => Ok(Heard::Nothing),
                }
            }
            _ => Ok(Heard::Nothing),
        }
    }

    /// Pass messages both ways until the connection ends; says why it did.
    async fn talk(&self, mut socket: Socket, outgoing: &mut mpsc::Receiver<Outgoing>, events: &mpsc::Sender<(usize, Event)>, at: usize) -> AppError {
        let author = author();
        let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
        // A ping was sent and nothing has come since.
        let mut waiting = false;
        loop {
            let sent = tokio::select! {
                frame = socket.next() => {
                    waiting = false;
                    let heard = match frame {
                        Some(Ok(frame)) => self.read(frame),
                        Some(Err(err)) => Err(failed(err)),
                        None => Err(AppError::new("net_server", "the server hung up")),
                    };
                    match heard {
                        Ok(Heard::Sealed(sealed)) => {
                            let _ = events.send((at, Event::Sealed(sealed))).await;
                        }
                        Ok(_) => {}
                        Err(err) => return err,
                    }
                    continue;
                }
                Some((sealed, since)) = outgoing.recv() => {
                    // From before this connection, and nobody is waiting for it any more.
                    if since.elapsed() > FRESH {
                        continue;
                    }
                    socket.send(self.write(&author, sealed)).await
                }
                _ = ping.tick() => {
                    if std::mem::replace(&mut waiting, true) {
                        return AppError::new("net_server", "the server went silent");
                    }
                    socket.send(self.ping()).await
                }
            };
            if let Err(err) = sent {
                return failed(err);
            }
        }
    }

    /// Stay connected for as long as the room is used.
    async fn stay(self, mut outgoing: mpsc::Receiver<Outgoing>, events: mpsc::Sender<(usize, Event)>, at: usize) {
        let mut pause = RETRY_FIRST;
        loop {
            let started = Instant::now();
            let problem = match tokio::time::timeout(CONNECT_TIMEOUT, self.connect()).await {
                Ok(Ok(socket)) => {
                    let _ = events.send((at, Event::Up)).await;
                    self.talk(socket, &mut outgoing, &events, at).await
                }
                Ok(Err(err)) => err,
                Err(_) => AppError::new("net_server", "the server did not answer in time"),
            };
            if events.send((at, Event::Down(problem))).await.is_err() {
                return;
            }
            if started.elapsed() > RETRY_MOST {
                pause = RETRY_FIRST;
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(RETRY_MOST);
        }
    }
}

/// Who signs this connection's events. Relays insist on a signature, but it says nothing here: the
/// messages prove themselves. A new one each time gives relays less to recognise.
fn author() -> SigningKey {
    loop {
        // One in 2^128 is not a key.
        if let Ok(key) = SigningKey::from_slice(&random::<32>()) {
            return key;
        }
    }
}

/// An event as in NIP-01, of a kind that relays pass on and do not store.
fn event(author: &SigningKey, tag: &str, content: &str) -> Value {
    let from = hex(&author.verifying_key().to_bytes());
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let tags = json!([["x", tag]]);
    let id = digest(&SHA256, json!([0, from, now, KIND, tags, content]).to_string().as_bytes());
    let signature = author.sign_raw(id.as_ref(), &random()).expect("a valid key signs");
    json!({ "id": hex(id.as_ref()), "pubkey": from, "created_at": now, "kind": KIND, "tags": tags, "content": content, "sig": hex(&signature.to_bytes()) })
}

type Outgoing = (Vec<u8>, Instant);

enum Event {
    Up,
    Down(AppError),
    Sealed(Vec<u8>),
}

/// The room on all its servers at once: it works as long as one of them does.
pub struct Room {
    sealer: Sealer,
    events: mpsc::Receiver<(usize, Event)>,
    /// For each server, where its messages go and whether it is connected; `None` before it is known.
    places: Vec<(mpsc::Sender<Outgoing>, Option<bool>)>,
    /// The last messages, by their nonces: each one comes through several servers.
    seen: VecDeque<Vec<u8>>,
    /// Ends the connections with the room.
    _tasks: JoinSet<()>,
}

impl Room {
    /// Returns once the first server is connected; the others follow.
    pub async fn join(room: &RoomKey) -> Result<Self> {
        room.validate()?;
        let (sender, events) = mpsc::channel(64);
        let mut tasks = JoinSet::new();
        let places = Place::all(room).into_iter().enumerate().map(|(at, place)| {
            let (outgoing, queue) = mpsc::channel(16);
            tasks.spawn(place.stay(queue, sender.clone(), at));
            (outgoing, None)
        });
        let mut joined = Self { sealer: Sealer::new(room), places: places.collect(), events, seen: VecDeque::new(), _tasks: tasks };
        while !joined.places.iter().any(|(_, up)| *up == Some(true)) {
            joined.next().await?;
        }
        Ok(joined)
    }

    /// Say something on every server, also on those that connect within the next seconds.
    pub fn send(&self, message: &Message) {
        // The same bytes everywhere, so that they are recognised as one message.
        let sealed = self.sealer.seal(message);
        for (outgoing, _) in &self.places {
            // Full: this server has been away for long.
            let _ = outgoing.try_send((sealed.clone(), Instant::now()));
        }
    }

    /// The next message. Anything not encrypted with the room's key is skipped. Safe to cancel.
    /// Fails once no server is left.
    pub async fn receive(&mut self) -> Result<Message> {
        loop {
            if let Some(message) = self.next().await? {
                return Ok(message);
            }
        }
    }

    async fn next(&mut self) -> Result<Option<Message>> {
        let Some((at, event)) = self.events.recv().await else { return Err(AppError::new("net_server", "not connected")) };
        match event {
            Event::Up => self.places[at].1 = Some(true),
            Event::Down(problem) => {
                self.places[at].1 = Some(false);
                if self.places.iter().all(|(_, up)| *up == Some(false)) {
                    return Err(if self.places.len() == 1 { problem } else { AppError::new("net_relays", problem.detail) });
                }
            }
            Event::Sealed(sealed) => {
                let Some(message) = self.sealer.open(&sealed) else { return Ok(None) };
                let nonce = sealed[..NONCE_LEN].to_vec();
                if self.seen.contains(&nonce) {
                    return Ok(None);
                }
                self.seen.push_back(nonce);
                if self.seen.len() > 256 {
                    self.seen.pop_front();
                }
                return Ok(Some(message));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_room_reads_a_message() {
        let room = |key: &str| RoomKey::new("https://awan.example.com", key).unwrap();
        let (mine, other) = (Sealer::new(&room("a password of mine")), Sealer::new(&room("a password of mine")));
        let message = Message::Call { call: "1".into(), from: "ab".into(), name: "HP".into(), token: None, addresses: vec!["192.0.2.1:5".parse().unwrap()] };
        let sealed = mine.seal(&message);
        assert_eq!(mine.open(&sealed), Some(message.clone()));
        assert_ne!(mine.seal(&message), sealed);
        assert_eq!(other.open(&sealed), None);
        for at in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert_eq!(mine.open(&changed), None);
            assert_eq!(mine.open(&sealed[..at]), None);
        }
    }
    /// A small Nostr relay that checks events like a real one. Returns its address.
    async fn relay() -> String {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (events, _) = tokio::sync::broadcast::channel::<Value>(16);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let events = events.clone();
                tokio::spawn(async move {
                    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                    let (mut incoming, mut tag) = (events.subscribe(), Value::Null);
                    loop {
                        tokio::select! {
                            frame = socket.next() => {
                                let Some(Ok(frame)) = frame else { return };
                                let Frame::Text(text) = frame else { continue };
                                let message: Value = serde_json::from_str(&text).unwrap();
                                let answer = if message[0] == "REQ" {
                                    tag = message[2]["#x"][0].clone();
                                    json!(["EOSE", message[1]])
                                } else {
                                    let event = &message[1];
                                    let id = digest(&SHA256, json!([0, event["pubkey"], event["created_at"], event["kind"], event["tags"], event["content"]]).to_string().as_bytes());
                                    assert_eq!(event["id"], hex(id.as_ref()));
                                    let bytes = |field: &str| event[field].as_str().unwrap().to_string();
                                    let key = k256::schnorr::VerifyingKey::from_slice(&super::super::pairing::unhex::<32>(&bytes("pubkey")).unwrap()).unwrap();
                                    let signature = k256::schnorr::Signature::try_from(&super::super::pairing::unhex::<64>(&bytes("sig")).unwrap()[..]).unwrap();
                                    key.verify_raw(id.as_ref(), &signature).unwrap();
                                    let _ = events.send(event.clone());
                                    json!(["OK", event["id"], true, ""])
                                };
                                socket.send(Frame::Text(answer.to_string().into())).await.unwrap();
                            }
                            Ok(event) = incoming.recv() => if event["tags"][0][1] == tag {
                                socket.send(Frame::Text(json!(["EVENT", "awan", event]).to_string().into())).await.unwrap();
                            }
                        }
                    }
                });
            }
        });
        url
    }

    #[tokio::test]
    async fn relays_stand_in_for_each_other() {
        let (first, second, gone) = (relay().await, relay().await, "ws://127.0.0.1:1");
        let room = RoomKey::new(&format!("{first}, {gone} {second}"), "").unwrap();
        let mut host = Room::join(&room).await.unwrap();
        // This device only reaches one of them.
        let mut phone = Room::join(&RoomKey { server: second, ..room.clone() }).await.unwrap();
        let mut stranger = Room::join(&RoomKey::new(&first, "").unwrap()).await.unwrap();
        let say = |to: &str| Message::Refused { to: to.into(), call: "1".into() };
        phone.send(&say("host"));
        assert_eq!(host.receive().await.unwrap(), say("host"));
        host.send(&say("phone"));
        // Its own message comes back first, as relays do.
        while phone.receive().await.unwrap() != say("phone") {}
        // Through two relays, but heard once.
        host.send(&say("end"));
        let mut heard = Vec::new();
        while heard.last() != Some(&say("end")) {
            heard.push(host.receive().await.unwrap());
        }
        assert_eq!(heard, [say("phone"), say("end")]);
        assert!(tokio::time::timeout(Duration::from_millis(200), host.receive()).await.is_err());
        assert!(tokio::time::timeout(Duration::from_millis(50), stranger.receive()).await.is_err());

        let nowhere = RoomKey::new("ws://127.0.0.1:1 ws://127.0.0.1:2", "").unwrap();
        assert_eq!(Room::join(&nowhere).await.err().unwrap().code, "net_relays");
    }
}
