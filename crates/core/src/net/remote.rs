//! What the app sees of remote access: whether this computer lets others in and which devices may
//! (`HostView`), and the computers this device can reach (`ComputerView`).
//!
//! Settings are in `remote.json`. Keys, the server's password and the room secrets are with the
//! other secrets (`secrets.rs`): `net-host` for this computer and `net-<id>` for each other one.

use super::link::Link;
#[cfg(not(target_os = "android"))]
use super::link::{device_key, Device, Host};
#[cfg(not(target_os = "android"))]
use super::pairing::device_ip;
use super::pairing::{hex, unhex, Invite, RoomKey};
#[cfg(not(target_os = "android"))]
use super::serve::Services;
#[cfg(not(target_os = "android"))]
use super::share::Offers;
use super::share::{self, Parcel, Shared, Waiting, DONE, PEEK, QUESTION, TAKE};
use super::tunnel::{random, TunnelStream};
use crate::buckets::Buckets;
use crate::db::DbConnections;
use crate::error::{AppError, Result};
use crate::random_hex;
use crate::secrets::SecretStore;
use crate::ssh::SshManager;
use crate::storage::Storage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::{AbortHandle, JoinSet};

const FILE: &str = "remote.json";
#[cfg(not(target_os = "android"))]
const HOST_SECRET: &str = "net-host";
/// How often a link is looked after, and how long an unused one is kept.
const WATCH: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(120);

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    version: u32,
    host: HostSettings,
    computers: Vec<Computer>,
}

/// Android keeps none of this, but reads the same document.
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct HostSettings {
    enabled: bool,
    name: String,
    server: String,
    web_ports: Vec<u16>,
    devices: Vec<super::link::Device>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Computer {
    id: String,
    name: String,
    host_key: String,
}

/// This device's key for one host, and the host's room.
#[derive(Serialize, Deserialize)]
struct Keys {
    secret: String,
    room: RoomKey,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub key: String,
    pub name: String,
    pub connected: bool,
    /// Connections shared with it wait to be taken.
    pub sharing: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    pub enabled: bool,
    pub name: String,
    pub server: String,
    pub web_ports: Vec<u16>,
    pub devices: Vec<DeviceView>,
    /// Why devices cannot find this computer right now.
    pub problem: Option<AppError>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerView {
    pub id: String,
    pub name: String,
    pub connected: bool,
}

/// What the page sends to let others in.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInput {
    pub name: String,
    /// Empty for the public relays, see `RoomKey`.
    #[serde(default)]
    pub server: String,
    /// `None` keeps the saved one.
    #[serde(default)]
    pub server_key: Option<String>,
    #[serde(default)]
    pub web_ports: Vec<u16>,
}

#[cfg(not(target_os = "android"))]
struct Running {
    host: Host,
    _services: Services,
}

type Links = Arc<Mutex<HashMap<String, Arc<Link>>>>;

pub struct Remote {
    storage: Arc<dyn Storage>,
    secrets: Box<dyn SecretStore>,
    /// Held while the settings are read, changed and written back.
    store_lock: Arc<Mutex<()>>,
    /// This device's name, for the computers it connects to.
    name: String,
    #[cfg(not(target_os = "android"))]
    running: Mutex<Option<Running>>,
    #[cfg(not(target_os = "android"))]
    offers: Arc<Offers>,
    links: Links,
    /// Web servers of other computers opened here: (computer, port) and the port on this device.
    webs: Mutex<HashMap<(String, u16), (u16, AbortHandle)>>,
}

fn load(storage: &dyn Storage) -> Result<Settings> {
    let Some(text) = storage.read(FILE)? else { return Ok(Settings { version: 1, ..Settings::default() }) };
    serde_json::from_str(&text).map_err(|err| AppError::new("config_corrupt", format!("{FILE}: {err}")))
}

fn save(storage: &dyn Storage, settings: &Settings) -> Result<()> {
    let text = serde_json::to_string_pretty(settings).map_err(|err| AppError::new("io", err.to_string()))?;
    storage.write(FILE, &(text + "\n"))
}

fn valid_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(AppError::invalid("name is not valid"));
    }
    Ok(name.into())
}

impl Remote {
    /// `name` is what other computers show for this device.
    pub fn new(storage: Arc<dyn Storage>, secrets: Box<dyn SecretStore>, name: &str) -> Self {
        Self {
            storage,
            secrets,
            store_lock: Arc::default(),
            name: name.to_string(),
            #[cfg(not(target_os = "android"))]
            running: Mutex::default(),
            #[cfg(not(target_os = "android"))]
            offers: Arc::default(),
            links: Arc::default(),
            webs: Mutex::default(),
        }
    }

    fn change<T>(&self, work: impl FnOnce(&mut Settings) -> Result<T>) -> Result<T> {
        let _guard = self.store_lock.lock().unwrap();
        let mut settings = load(&*self.storage)?;
        let result = work(&mut settings)?;
        save(&*self.storage, &settings)?;
        Ok(result)
    }

    fn keys(&self, id: &str) -> Result<([u8; 32], RoomKey)> {
        let keys: Keys = serde_json::from_str(&self.secrets.get(id)?).map_err(|_| AppError::new("config_corrupt", id))?;
        Ok((unhex(&keys.secret).ok_or_else(|| AppError::new("config_corrupt", id))?, keys.room))
    }

    fn save_keys(&self, id: &str, secret: [u8; 32], room: RoomKey) -> Result<()> {
        let text = serde_json::to_string(&Keys { secret: hex(&secret), room }).map_err(|err| AppError::new("io", err.to_string()))?;
        self.secrets.set(id, &text)
    }

    // ---------- The computers this device can reach ----------

    pub fn computers(&self) -> Result<Vec<ComputerView>> {
        let links = self.links.lock().unwrap();
        let connected = |id: &str| links.get(id).is_some_and(|link| link.connected());
        Ok(load(&*self.storage)?.computers.into_iter().map(|computer| ComputerView { connected: connected(&computer.id), id: computer.id, name: computer.name }).collect())
    }

    pub fn computer_name(&self, id: &str) -> Result<String> {
        Ok(self.computer(id)?.name)
    }

    fn computer(&self, id: &str) -> Result<Computer> {
        let computers = load(&*self.storage)?.computers;
        computers.into_iter().find(|computer| computer.id == id).ok_or_else(|| AppError::new("host_not_found", "the computer is no longer paired"))
    }

    /// Pair with the computer that shows this code. It must be on.
    pub async fn pair(&self, code: &str) -> Result<ComputerView> {
        let invite = Invite::parse(code)?;
        let secret = random();
        let link = Arc::new(Link::new(secret, invite.room.clone(), &invite.host_key, &self.name)?);
        link.connect(Some(&invite.token)).await?;
        let name = valid_name(&invite.host_name).unwrap_or_else(|_| "?".into());
        let id = random_hex(6);
        self.save_keys(&format!("net-{id}"), secret, invite.room)?;
        // Pairing again replaces what was there.
        let old = self.change(|settings| {
            let old: Vec<String> = settings.computers.iter().filter(|other| other.host_key == invite.host_key).map(|other| other.id.clone()).collect();
            settings.computers.retain(|other| other.host_key != invite.host_key);
            settings.computers.push(Computer { id: id.clone(), name: name.clone(), host_key: invite.host_key.clone() });
            Ok(old)
        })?;
        for old in old {
            self.disconnect(&old);
            let _ = self.secrets.delete(&format!("net-{old}"));
        }
        self.keep(&id, link);
        Ok(ComputerView { id, name, connected: true })
    }

    /// Forget a computer. It keeps this device in its list until that is revoked there.
    pub fn forget(&self, id: &str) -> Result<()> {
        self.disconnect(id);
        self.change(|settings| {
            settings.computers.retain(|computer| computer.id != id);
            Ok(())
        })?;
        self.secrets.delete(&format!("net-{id}"))
    }

    fn disconnect(&self, id: &str) {
        self.webs.lock().unwrap().retain(|(computer, _), (_, task)| {
            if computer == id {
                task.abort();
            }
            computer != id
        });
        self.links.lock().unwrap().remove(id);
    }

    fn link(&self, id: &str) -> Result<Arc<Link>> {
        if let Some(link) = self.links.lock().unwrap().get(id) {
            return Ok(link.clone());
        }
        let computer = self.computer(id)?;
        let (secret, room) = self.keys(&format!("net-{id}"))?;
        Ok(self.keep(id, Arc::new(Link::new(secret, room, &computer.host_key, &self.name)?)))
    }

    /// Hold on to a link while it is used, and find the computer again when a network changed.
    fn keep(&self, id: &str, link: Arc<Link>) -> Arc<Link> {
        // Two at once: both use the first.
        let link = self.links.lock().unwrap().entry(id.to_string()).or_insert(link).clone();
        let (links, id, watched) = (self.links.clone(), id.to_string(), Arc::downgrade(&link));
        tokio::spawn(async move {
            let mut used = Instant::now();
            loop {
                tokio::time::sleep(WATCH).await;
                let Some(link) = watched.upgrade() else { return };
                if link.busy() {
                    used = Instant::now();
                    if !link.connected() {
                        let _ = link.connect(None).await;
                    }
                } else if used.elapsed() > IDLE {
                    let mut links = links.lock().unwrap();
                    if links.get(&id).is_some_and(|current| Arc::ptr_eq(current, &link)) {
                        links.remove(&id);
                    }
                    return;
                }
            }
        });
        link
    }

    /// Open a connection to a port of a computer, finding the computer first if need be.
    pub async fn dial(&self, id: &str, port: u16) -> Result<TunnelStream> {
        self.link(id)?.dial(port).await
    }

    /// The ports a computer shares, as its owner chose them.
    pub async fn web_ports(&self, id: &str) -> Result<Vec<u16>> {
        let mut list = Vec::new();
        let stream = self.dial(id, super::INFO_PORT).await?;
        let mut stream = stream.take(4096);
        let reading = tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut list));
        let failed = || AppError::new("net_offline", "the computer did not answer");
        reading.await.map_err(|_| failed())?.map_err(|_| failed())?;
        serde_json::from_slice(&list).map_err(|_| failed())
    }

    async fn ask_shared<T: for<'de> Deserialize<'de>>(&self, id: &str, op: u8, offer: &str) -> Result<Option<T>> {
        let mut question = [op; QUESTION];
        question[1..].copy_from_slice(&unhex::<{ QUESTION - 1 }>(offer).unwrap_or_default());
        let mut stream = self.dial(id, super::SHARE_PORT).await?;
        let mut answer = Vec::new();
        let asking = async {
            stream.write_all(&question).await?;
            stream.take(share::MAX_SIZE).read_to_end(&mut answer).await
        };
        let failed = || AppError::new("net_offline", "the computer did not answer");
        tokio::time::timeout(Duration::from_secs(30), asking).await.map_err(|_| failed())?.map_err(|_| failed())?;
        serde_json::from_slice(&answer).map_err(|_| failed())
    }

    /// What a computer wants to share with this device, if anything.
    pub async fn shared(&self, id: &str) -> Result<Option<Waiting>> {
        self.ask_shared(id, PEEK, "").await
    }

    /// Fetch it. The computer keeps it until `shared_done`.
    pub async fn take_shared(&self, id: &str) -> Result<Parcel> {
        self.ask_shared(id, TAKE, "").await?.ok_or_else(|| AppError::new("share_expired", "nothing is shared any more"))
    }

    pub async fn shared_done(&self, id: &str, parcel: &Parcel) -> Result<()> {
        self.ask_shared::<()>(id, DONE, &parcel.offer).await.map(|_| ())
    }

    /// Save what was fetched from a computer. A desktop has no `buckets`.
    pub fn save_shared(&self, id: &str, parcel: &Parcel, ssh: &SshManager, db: &DbConnections, buckets: Option<&Buckets>) -> Result<Shared> {
        let from = self.computer(id)?.host_key;
        share::unpack(parcel, &from, id, &*self.storage, ssh, db, buckets)
    }

    /// Make a web server of a computer reachable on this device. Returns its port here: the same
    /// one if it is free, since some sites only work at their own address.
    pub async fn open_web(&self, id: &str, port: u16) -> Result<u16> {
        // Says now if the computer is off or does not share the port.
        drop(self.dial(id, port).await?);
        let key = (id.to_string(), port);
        if let Some((local, _)) = self.webs.lock().unwrap().get(&key) {
            return Ok(*local);
        }
        let listener = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind(("127.0.0.1", 0)).await.map_err(|err| AppError::io("opening a port", err))?,
        };
        let local = listener.local_addr().map_err(|err| AppError::io("opening a port", err))?.port();
        let link = self.link(id)?;
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                let Ok((mut browser, _)) = listener.accept().await else {
                    // Too many open files, say.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                while connections.try_join_next().is_some() {}
                let link = link.clone();
                connections.spawn(async move {
                    if let Ok(mut stream) = link.dial(port).await {
                        let _ = tokio::io::copy_bidirectional(&mut browser, &mut stream).await;
                    }
                });
            }
        });
        // Opened twice at once: the later one is used, the other ends.
        if let Some((_, other)) = self.webs.lock().unwrap().insert(key, (local, task.abort_handle())) {
            other.abort();
        }
        Ok(local)
    }

    /// Close the web servers opened here.
    pub fn close_webs(&self) {
        for (_, (_, task)) in self.webs.lock().unwrap().drain() {
            task.abort();
        }
    }
}

// ---------- This computer, for others ----------

#[cfg(not(target_os = "android"))]
impl Remote {
    pub fn host(&self) -> Result<HostView> {
        let settings = load(&*self.storage)?.host;
        let running = self.running.lock().unwrap();
        let connected: Vec<String> = running
            .iter()
            .flat_map(|running| running.host.devices())
            .filter_map(|(device, connected)| connected.then_some(device.key))
            .collect();
        Ok(HostView {
            enabled: settings.enabled,
            name: if settings.name.is_empty() { self.name.clone() } else { settings.name },
            server: settings.server,
            web_ports: settings.web_ports,
            devices: settings.devices.into_iter().map(|device| DeviceView { connected: connected.contains(&device.key), sharing: unhex(&device.key).is_some_and(|key| self.offers.waits_for(device_ip(&key))), key: device.key, name: device.name }).collect(),
            problem: match &*running {
                Some(running) => running.host.problem(),
                None if settings.enabled => Some(AppError::new("net_stopped", "remote access is not running")),
                None => None,
            },
        })
    }

    /// Let paired devices in, if that was turned on. For when the app starts.
    pub fn resume(&self) -> Result<()> {
        let settings = load(&*self.storage)?.host;
        if settings.enabled { self.run(settings) } else { Ok(()) }
    }

    /// Turn remote access on, or change its settings. Another server means other codes, so the
    /// devices have to be paired again.
    pub fn enable(&self, input: HostInput) -> Result<()> {
        let name = valid_name(&input.name)?;
        let mut web_ports = input.web_ports;
        web_ports.sort_unstable();
        web_ports.dedup();
        if web_ports.iter().any(|port| [0, super::SSH_PORT, super::INFO_PORT, super::SHARE_PORT].contains(port)) || web_ports.len() > 50 {
            return Err(AppError::invalid("port is not valid"));
        }
        let old = match self.keys(HOST_SECRET) {
            Ok(keys) => Some(keys),
            Err(err) if err.code == "secret_missing" => None,
            Err(err) => return Err(err),
        };
        let key = input.server_key.filter(|key| !key.trim().is_empty()).or_else(|| old.as_ref().map(|(_, room)| room.server_key.clone()));
        let room = RoomKey::new(&input.server, &key.unwrap_or_default())?;
        let same = old.as_ref().is_some_and(|(_, old)| old.server == room.server && old.server_key == room.server_key);
        if !same {
            self.save_keys(HOST_SECRET, old.map_or_else(random, |(secret, _)| secret), room.clone())?;
        }
        let settings = self.change(|settings| {
            let devices = if same { std::mem::take(&mut settings.host.devices) } else { Vec::new() };
            settings.host = HostSettings { enabled: true, name, server: room.server, web_ports, devices };
            Ok(settings.host.clone())
        })?;
        self.run(settings)
    }

    fn run(&self, settings: HostSettings) -> Result<()> {
        let (secret, room) = self.keys(HOST_SECRET)?;
        let mut running = self.running.lock().unwrap();
        // The old one goes first, with its connections.
        *running = None;
        let (storage, lock) = (self.storage.clone(), self.store_lock.clone());
        let on_paired = Box::new(move |device: &Device| {
            let _guard = lock.lock().unwrap();
            let mut settings = load(&*storage)?;
            settings.host.devices.push(device.clone());
            save(&*storage, &settings)
        });
        let host = Host::start(secret, room, &settings.name, settings.devices, on_paired)?;
        *running = Some(Running { _services: Services::start(&host, &settings.web_ports, self.offers.clone()), host });
        Ok(())
    }

    /// Let nobody in. The devices stay paired for when it is turned on again.
    pub fn disable(&self) -> Result<()> {
        *self.running.lock().unwrap() = None;
        self.offers.clear();
        self.change(|settings| {
            settings.host.enabled = false;
            Ok(())
        })
    }

    /// A code to pair one device with, for the next ten minutes.
    pub fn invite(&self) -> Result<String> {
        let running = self.running.lock().unwrap();
        let running = running.as_ref().ok_or_else(|| AppError::new("net_stopped", "remote access is not running"))?;
        match running.host.problem() {
            Some(problem) => Err(problem),
            None => Ok(running.host.invite()),
        }
    }

    pub fn cancel_invite(&self) {
        if let Some(running) = &*self.running.lock().unwrap() {
            running.host.cancel_invite();
        }
    }

    /// Let one paired device take these connections, for the next ten minutes.
    pub fn share(&self, key: &str, parcel: Parcel) -> Result<()> {
        if self.running.lock().unwrap().is_none() {
            return Err(AppError::new("net_stopped", "remote access is not running"));
        }
        let paired = load(&*self.storage)?.host.devices.iter().any(|device| device.key == key);
        let device = unhex(key).filter(|_| paired).ok_or_else(|| AppError::new("net_refused", "the device is not paired"))?;
        self.offers.put(device_ip(&device), parcel);
        Ok(())
    }

    pub fn revoke(&self, key: &str) -> Result<()> {
        if let Some(key) = unhex(key) {
            self.offers.drop_for(device_ip(&key));
        }
        // First from the settings: should that fail, the device is still shown.
        self.change(|settings| {
            settings.host.devices.retain(|device| device.key != key);
            Ok(())
        })?;
        if let Some(running) = &*self.running.lock().unwrap() {
            running.host.revoke(key);
        }
        Ok(())
    }

    /// This computer's own key, to recognise a code of its own.
    pub fn is_own_code(&self, code: &str) -> bool {
        let own = self.keys(HOST_SECRET).map(|(secret, _)| hex(&device_key(&secret)));
        Invite::parse(code).is_ok_and(|invite| own.is_ok_and(|own| own == invite.host_key))
    }
}
