//! A host waiting in its room for paired devices, and a device connecting to a host.

use super::pairing::{device_ip, hex, unhex, Invite, RoomKey, HOST_IP};
use super::room::{Message, Room};
use super::tunnel::{random, Tunnel, TunnelStream, PUNCH_FOR};
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a pairing code can be used.
pub const INVITE_FOR: Duration = Duration::from_secs(10 * 60);
/// How long the host may take to answer in the room: it may be off, or without a network.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_FIRST: Duration = Duration::from_secs(2);
const RETRY_MOST: Duration = Duration::from_secs(60);

/// A device that may connect to this host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// Its WireGuard key, in hex.
    pub key: String,
    pub name: String,
}

/// The public key of a device's secret one.
pub fn device_key(secret: &[u8; 32]) -> [u8; 32] {
    boringtun::x25519::PublicKey::from(&boringtun::x25519::StaticSecret::from(*secret)).to_bytes()
}

/// Told when a device was paired, to save it. An error keeps the device out.
pub type OnPaired = Box<dyn Fn(&Device) -> Result<()> + Send + Sync>;

struct HostState {
    devices: Vec<Device>,
    /// The token of the current code, until when it counts.
    invite: Option<(String, Instant)>,
    /// Why the room cannot be reached right now.
    problem: Option<AppError>,
}

/// This computer, reachable for its paired devices until it is dropped.
pub struct Host {
    pub tunnel: Arc<Tunnel>,
    room: RoomKey,
    name: String,
    state: Arc<Mutex<HostState>>,
    waiting: tokio::task::JoinHandle<()>,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.waiting.abort();
    }
}

/// A name another device gave itself, fit to be shown.
fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    if name.trim().is_empty() { "?".into() } else { name.trim().into() }
}

impl Host {
    pub fn start(secret: [u8; 32], room: RoomKey, name: &str, devices: Vec<Device>, on_paired: OnPaired) -> Result<Self> {
        room.validate()?;
        let tunnel = Arc::new(Tunnel::open(secret, HOST_IP)?);
        for device in &devices {
            if let Some(key) = unhex(&device.key) {
                tunnel.add_peer(key, device_ip(&key));
            }
        }
        let state = Arc::new(Mutex::new(HostState { devices, invite: None, problem: Some(AppError::new("net_connecting", "")) }));
        let waiting = tokio::spawn(wait(tunnel.clone(), room.clone(), name.to_string(), state.clone(), on_paired));
        Ok(Self { tunnel, room, name: name.to_string(), state, waiting })
    }

    /// A new pairing code. The one before it no longer counts.
    pub fn invite(&self) -> String {
        let token = hex(&random::<16>());
        self.state.lock().unwrap().invite = Some((token.clone(), Instant::now() + INVITE_FOR));
        Invite { room: self.room.clone(), host_key: hex(&self.tunnel.public_key()), host_name: self.name.clone(), token }.code()
    }

    pub fn cancel_invite(&self) {
        self.state.lock().unwrap().invite = None;
    }

    /// The paired devices, and whether each is connected.
    pub fn devices(&self) -> Vec<(Device, bool)> {
        let devices = self.state.lock().unwrap().devices.clone();
        let connected = |device: &Device| unhex(&device.key).is_some_and(|key| self.tunnel.endpoint(device_ip(&key)).is_some());
        devices.into_iter().map(|device| (device.clone(), connected(&device))).collect()
    }

    /// Why devices cannot find this computer right now, if they cannot.
    pub fn problem(&self) -> Option<AppError> {
        self.state.lock().unwrap().problem.clone()
    }

    /// Keep a device out from now on, ending its connections.
    pub fn revoke(&self, key: &str) {
        self.state.lock().unwrap().devices.retain(|device| device.key != key);
        if let Some(key) = unhex(key) {
            self.tunnel.remove_peer(device_ip(&key));
        }
    }
}

async fn wait(tunnel: Arc<Tunnel>, room: RoomKey, name: String, state: Arc<Mutex<HostState>>, on_paired: OnPaired) {
    let mut pause = RETRY_FIRST;
    loop {
        let problem = match Room::join(&room).await {
            Ok(mut connection) => {
                state.lock().unwrap().problem = None;
                pause = RETRY_FIRST;
                loop {
                    let result = match connection.receive().await {
                        Ok(Message::Call { call, from, name: device, token, addresses }) => {
                            let answer = if admit(&tunnel, &state, &on_paired, &from, &device, token.as_deref()) {
                                let mine = tunnel.addresses().await;
                                // Revoked meanwhile: there is no such peer any more, and nothing happens.
                                if let Some(key) = unhex(&from) {
                                    tunnel.connect_peer(device_ip(&key), addresses);
                                }
                                Message::Answer { to: from, call, name: name.clone(), addresses: mine }
                            } else {
                                Message::Refused { to: from, call }
                            };
                            connection.send(&answer);
                            Ok(())
                        }
                        Ok(_) => Ok(()),
                        Err(err) => Err(err),
                    };
                    if let Err(err) = result {
                        break err;
                    }
                }
            }
            Err(err) => err,
        };
        state.lock().unwrap().problem = Some(problem);
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(RETRY_MOST);
    }
}

/// Whether a caller may connect: it is paired, or has the current code and is paired now.
fn admit(tunnel: &Tunnel, state: &Mutex<HostState>, on_paired: &OnPaired, from: &str, name: &str, token: Option<&str>) -> bool {
    let Some(key) = unhex::<32>(from) else { return false };
    let mut state = state.lock().unwrap();
    if state.devices.iter().any(|device| device.key == from) {
        return true;
    }
    let current = state.invite.as_ref().is_some_and(|(invite, until)| Some(invite.as_str()) == token && Instant::now() < *until);
    let ip = device_ip(&key);
    // Two devices with one address (1 in 65,000): the new one tries again with another key.
    let taken = state.devices.iter().filter_map(|device| unhex(&device.key)).any(|other| device_ip(&other) == ip);
    if !current || taken {
        return false;
    }
    let device = Device { key: hex(&key), name: clean_name(name) };
    if on_paired(&device).is_err() {
        return false;
    }
    state.invite = None;
    state.devices.push(device);
    tunnel.add_peer(key, ip);
    true
}

/// This device's connection to a host.
pub struct Link {
    tunnel: Tunnel,
    room: RoomKey,
    name: String,
    /// One call at a time.
    calling: tokio::sync::Mutex<()>,
}

impl Link {
    /// `secret` is this device's key for this host. Nothing is sent until `connect`.
    pub fn new(secret: [u8; 32], room: RoomKey, host_key: &str, name: &str) -> Result<Self> {
        let host_key = unhex(host_key).ok_or_else(|| AppError::invalid("host key"))?;
        let tunnel = Tunnel::open(secret, device_ip(&device_key(&secret)))?;
        tunnel.add_peer(host_key, HOST_IP);
        Ok(Self { tunnel, room, name: name.to_string(), calling: Default::default() })
    }

    pub fn connected(&self) -> bool {
        self.tunnel.endpoint(HOST_IP).is_some()
    }

    /// Find the host and connect to it, unless it is connected. `token` is the one of a pairing
    /// code, the first time. Returns once the tunnel works.
    pub async fn connect(&self, token: Option<&str>) -> Result<()> {
        let _calling = self.calling.lock().await;
        if self.connected() {
            return Ok(());
        }
        let me = hex(&self.tunnel.public_key());
        let (room, addresses) = tokio::join!(Room::join(&self.room), self.tunnel.addresses());
        let mut room = room?;
        let call = hex(&random::<16>());
        room.send(&Message::Call { call: call.clone(), from: me.clone(), name: self.name.clone(), token: token.map(Into::into), addresses });
        let answer = async {
            loop {
                match room.receive().await? {
                    Message::Answer { to, call: answered, addresses, .. } if to == me && answered == call => return Ok(addresses),
                    Message::Refused { to, call: answered } if to == me && answered == call => return Err(AppError::new("net_refused", "the computer does not accept this device")),
                    _ => {}
                }
            }
        };
        let addresses = tokio::time::timeout(ANSWER_TIMEOUT, answer).await.map_err(|_| AppError::new("net_offline", "the computer did not answer"))??;
        self.tunnel.connect_peer(HOST_IP, addresses);
        let started = Instant::now();
        while !self.connected() {
            if started.elapsed() > PUNCH_FOR {
                return Err(AppError::new("net_no_path", "the networks in between do not let the devices through"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }

    /// Open a connection to a port of the host.
    pub async fn dial(&self, port: u16) -> Result<TunnelStream> {
        self.connect(None).await?;
        let dialing = tokio::time::timeout(Duration::from_secs(15), self.tunnel.dial(HOST_IP, port));
        match dialing.await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(err)) => Err(AppError::new("net_port_closed", format!("port {port}: {err}"))),
            Err(_) => Err(AppError::new("net_offline", "the computer did not answer")),
        }
    }

    /// Whether a connection is open, or being opened.
    pub fn busy(&self) -> bool {
        self.tunnel.busy()
    }
}
