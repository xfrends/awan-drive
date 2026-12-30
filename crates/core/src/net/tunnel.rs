//! WireGuard inside the app: TCP connections between the user's devices, with neither a network
//! adapter nor administrator rights.
//!
//! One UDP socket carries everything. Encrypted packets go through `boringtun`; the IP packets
//! inside them belong to a small TCP/IP stack (`smoltcp`) that only this app uses. Each device
//! has an address in the tunnel, and a packet is only accepted from the peer that owns its source
//! address, so the address of a connection says for certain which device opened it.
//!
//! Peers rarely have an address that can simply be sent to. `connect_peer` is given every address
//! a peer may be at, and sends handshakes to all of them for a while. When both sides do that at
//! the same time, each side's packets open its own router for the other's (hole punching). The
//! address of the last authentic packet is where the peer is.

use super::stun;
use crate::error::{AppError, Result};
use boringtun::noise::handshake::parse_handshake_anon;
use boringtun::noise::{Packet, Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, Notify};

/// Every device's tunnel address is in this network.
const PREFIX_LEN: u8 = 16;
/// The smallest packet every IPv6 network carries; fits any path once encrypted.
const MTU: usize = 1280;
/// Room for a packet and what WireGuard adds to it.
const PACKET: usize = 2048;
const TCP_BUFFER: usize = 256 * 1024;
/// Connections to a port that may be half open at the same time.
const BACKLOG: usize = 64;
/// Keeps routers' ports open; many forget a quiet one after 30 seconds.
const KEEPALIVE_SECS: u16 = 15;
/// A connected peer is never quieter than its keepalives, give or take a lost one.
const SILENCE: Duration = Duration::from_secs(KEEPALIVE_SECS as u64 * 2 + 5);
const PUNCH_EVERY: Duration = Duration::from_secs(1);
/// How long one `connect_peer` keeps trying.
pub const PUNCH_FOR: Duration = Duration::from_secs(30);
/// A peer still heard at its old place this long after the search began has not moved.
const STILL_THERE: Duration = Duration::from_secs(2);
/// Datagrams taken from the system that still wait to be decrypted, at most: about 5 MB.
const WAITING: usize = 4096;
/// Datagrams sent in one go; more at once overflow the buffers on the way.
const BURST: usize = 32;
const TICK: Duration = Duration::from_millis(250);
/// A TCP connection whose other end stopped answering is given up after this long.
/// Long enough to notice that a device changed networks (`SILENCE`) and find it again.
const TCP_TIMEOUT: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(120);
const TCP_KEEPALIVE: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(20);

/// The packets between the TCP/IP stack and the peers.
#[derive(Default)]
struct Queues {
    received: VecDeque<Vec<u8>>,
    to_send: VecDeque<Vec<u8>>,
}

struct Received(Vec<u8>);
struct ToSend<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Received {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for ToSend<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        self.0.push_back(packet);
        result
    }
}

impl Device for Queues {
    type RxToken<'a> = Received;
    type TxToken<'a> = ToSend<'a>;

    fn receive(&mut self, _: smoltcp::time::Instant) -> Option<(Received, ToSend<'_>)> {
        Some((Received(self.received.pop_front()?), ToSend(&mut self.to_send)))
    }

    fn transmit(&mut self, _: smoltcp::time::Instant) -> Option<ToSend<'_>> {
        Some(ToSend(&mut self.to_send))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = MTU;
        capabilities
    }
}

struct Peer {
    ip: Ipv4Addr,
    key: PublicKey,
    wireguard: Tunn,
    /// Where its last authentic packet came from, and when.
    endpoint: Option<(SocketAddr, Instant)>,
    /// Where it may be.
    candidates: Vec<SocketAddr>,
    /// Since when it is looked for, until it is found.
    searching: Option<Instant>,
    next_punch: Instant,
}

impl Peer {
    fn connected(&self, now: Instant) -> Option<SocketAddr> {
        self.endpoint.filter(|(_, heard)| now.duration_since(*heard) < SILENCE).map(|(address, _)| address)
    }

    fn punching(&self, now: Instant) -> bool {
        self.searching.is_some_and(|since| now.duration_since(since) < PUNCH_FOR)
    }

    /// Where a packet for this peer goes: where it is, or everywhere it may be.
    fn targets(&self, now: Instant) -> Vec<SocketAddr> {
        match self.connected(now) {
            Some(address) => vec![address],
            None if self.punching(now) => self.candidates.clone(),
            None => Vec::new(),
        }
    }
}

struct Listener {
    /// One socket that listens (unless the backlog is full), and those half open.
    waiting: Vec<SocketHandle>,
    accepted: mpsc::UnboundedSender<SocketHandle>,
}

struct State {
    secret: StaticSecret,
    public: PublicKey,
    interface: Interface,
    queues: Queues,
    sockets: SocketSet<'static>,
    /// By the number WireGuard puts in the packets meant for this device.
    peers: BTreeMap<u32, Peer>,
    next_peer: u32,
    listeners: HashMap<u16, Listener>,
    /// Sockets nobody holds any more, still saying goodbye.
    closing: Vec<SocketHandle>,
    stun: HashMap<stun::TransactionId, oneshot::Sender<SocketAddr>>,
    next_port: u16,
    started: Instant,
    /// Encrypted packets ready to leave.
    outbox: Vec<(Vec<u8>, SocketAddr)>,
}

struct Shared {
    state: Mutex<State>,
    /// There is something for the driver to send.
    wake: Notify,
    udp: UdpSocket,
    arrived: Mutex<VecDeque<(Vec<u8>, SocketAddr)>>,
    /// The socket speaks IPv6 (and IPv4 through it), not IPv4 only.
    dual: bool,
}

/// This device's end of the tunnel. Dropping it ends every connection.
pub struct Tunnel {
    shared: Arc<Shared>,
    driver: tokio::task::JoinHandle<()>,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.driver.abort();
        self.reader.abort();
        let mut state = self.shared.state.lock().unwrap();
        for (_, socket) in state.sockets.iter_mut() {
            let smoltcp::socket::Socket::Tcp(socket) = socket;
            socket.abort();
        }
        state.listeners.clear();
    }
}

fn new_socket() -> tcp::Socket<'static> {
    let buffer = || tcp::SocketBuffer::new(vec![0; TCP_BUFFER]);
    let mut socket = tcp::Socket::new(buffer(), buffer());
    socket.set_congestion_control(tcp::CongestionControl::Cubic);
    socket.set_nagle_enabled(false);
    socket.set_timeout(Some(TCP_TIMEOUT));
    socket.set_keep_alive(Some(TCP_KEEPALIVE));
    socket
}

fn listening_socket(port: u16) -> tcp::Socket<'static> {
    let mut socket = new_socket();
    let _ = socket.listen(port);
    socket
}

/// An IPv4 address that arrived through an IPv6 socket, as itself.
fn plain(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

fn bind() -> io::Result<(UdpSocket, bool)> {
    use socket2::{Domain, Socket, Type};
    let open = |domain: Domain, address: IpAddr| {
        let socket = Socket::new(domain, Type::DGRAM, None)?;
        if domain == Domain::IPV6 {
            socket.set_only_v6(false)?;
        }
        socket.set_nonblocking(true)?;
        // Bursts of a fast transfer; the system may give less.
        let _ = socket.set_recv_buffer_size(1024 * 1024);
        socket.bind(&SocketAddr::new(address, 0).into())?;
        UdpSocket::from_std(socket.into())
    };
    match open(Domain::IPV6, Ipv6Addr::UNSPECIFIED.into()) {
        Ok(socket) => Ok((socket, true)),
        Err(_) => Ok((open(Domain::IPV4, Ipv4Addr::UNSPECIFIED.into())?, false)),
    }
}

impl State {
    fn now(&self) -> smoltcp::time::Instant {
        smoltcp::time::Instant::from_micros(self.started.elapsed().as_micros() as i64)
    }

    /// Queue what `wireguard` wants sent for a peer.
    fn post(outbox: &mut Vec<(Vec<u8>, SocketAddr)>, packet: &[u8], targets: &[SocketAddr]) {
        outbox.extend(targets.iter().map(|target| (packet.to_vec(), *target)));
    }

    /// The peer an encrypted packet is from, before it is known to be authentic.
    fn sender(&self, datagram: &[u8]) -> Option<u32> {
        let index = |receiver: u32| Some(receiver >> 8);
        match Tunn::parse_incoming_packet(datagram).ok()? {
            Packet::HandshakeInit(init) => {
                let key = parse_handshake_anon(&self.secret, &self.public, &init).ok()?.peer_static_public;
                self.peers.iter().find(|(_, peer)| peer.key.as_bytes() == &key).map(|(index, _)| *index)
            }
            Packet::HandshakeResponse(packet) => index(packet.receiver_idx),
            Packet::PacketCookieReply(packet) => index(packet.receiver_idx),
            Packet::PacketData(packet) => index(packet.receiver_idx),
        }
    }

    fn datagram(&mut self, datagram: &[u8], from: SocketAddr) {
        if let Some((id, address)) = stun::parse(datagram) {
            if let Some(answer) = self.stun.remove(&id) {
                let _ = answer.send(address);
            }
            return;
        }
        let Some(index) = self.sender(datagram) else { return };
        let Some(peer) = self.peers.get_mut(&index) else { return };
        let mut buffer = [0; PACKET];
        let cookie = matches!(Tunn::parse_incoming_packet(datagram), Ok(Packet::PacketCookieReply(_)));
        match peer.wireguard.decapsulate(Some(from.ip()), datagram, &mut buffer) {
            TunnResult::Err(_) => return,
            TunnResult::Done => {}
            TunnResult::WriteToNetwork(packet) => {
                Self::post(&mut self.outbox, packet, &[from]);
                // A cookie for a peer that sends too many handshakes: nothing was authenticated.
                if packet.first() == Some(&3) {
                    return;
                }
                while let TunnResult::WriteToNetwork(packet) = peer.wireguard.decapsulate(None, &[], &mut buffer) {
                    Self::post(&mut self.outbox, packet, &[from]);
                }
            }
            TunnResult::WriteToTunnelV4(packet, source) if source == peer.ip => self.queues.received.push_back(packet.to_vec()),
            TunnResult::WriteToTunnelV4(..) | TunnResult::WriteToTunnelV6(..) => {}
        }
        if !cookie {
            let now = Instant::now();
            // From where it was: that may have been its last packet before it moved.
            let moved = peer.endpoint.is_none_or(|(address, _)| address != from);
            if moved || peer.searching.is_some_and(|since| now.duration_since(since) > STILL_THERE) {
                peer.searching = None;
            }
            peer.endpoint = Some((from, now));
        }
    }

    /// WireGuard's own timers, and handshakes to peers that are being looked for.
    fn tick(&mut self) {
        let now = Instant::now();
        let mut buffer = [0; PACKET];
        for peer in self.peers.values_mut() {
            if let TunnResult::WriteToNetwork(packet) = peer.wireguard.update_timers(&mut buffer) {
                Self::post(&mut self.outbox, packet, &peer.targets(now));
            }
            if peer.punching(now) && now >= peer.next_punch {
                peer.next_punch = now + PUNCH_EVERY;
                if let TunnResult::WriteToNetwork(packet) = peer.wireguard.format_handshake_initiation(&mut buffer, true) {
                    // Also where it was: it may not have moved at all.
                    let known = peer.connected(now).filter(|address| !peer.candidates.contains(address));
                    let everywhere: Vec<SocketAddr> = peer.candidates.iter().copied().chain(known).collect();
                    Self::post(&mut self.outbox, packet, &everywhere);
                }
            }
        }
        self.stun.retain(|_, answer| !answer.is_closed());
    }

    /// Hand over the connections that are complete, and keep a socket listening on each port.
    fn accept(&mut self) {
        for (port, listener) in &mut self.listeners {
            let mut listening = false;
            listener.waiting.retain(|handle| {
                let state = self.sockets.get::<tcp::Socket>(*handle).state();
                match state {
                    tcp::State::Listen => listening = true,
                    tcp::State::SynReceived => {}
                    // Gone before it was accepted, or nobody accepts any more.
                    _ if state == tcp::State::Closed || listener.accepted.send(*handle).is_err() => {
                        self.sockets.get_mut::<tcp::Socket>(*handle).abort();
                        self.closing.push(*handle);
                        return false;
                    }
                    _ => return false,
                }
                true
            });
            if !listening && listener.waiting.len() < BACKLOG {
                listener.waiting.push(self.sockets.add(listening_socket(*port)));
            }
        }
    }

    /// Run the TCP/IP stack and encrypt what it wants sent.
    fn run_stack(&mut self) {
        let now = self.now();
        // One packet at a time: a listening socket takes one connection, so the next one to arrive
        // needs a new socket. Browsers open several at once.
        while !self.queues.received.is_empty() {
            self.interface.poll_ingress_single(now, &mut self.queues, &mut self.sockets);
            self.accept();
        }
        self.interface.poll(now, &mut self.queues, &mut self.sockets);
        self.accept();

        let sockets = &mut self.sockets;
        self.closing.retain(|handle| {
            let done = matches!(sockets.get::<tcp::Socket>(*handle).state(), tcp::State::Closed | tcp::State::TimeWait);
            if done {
                sockets.remove(*handle);
            }
            !done
        });

        let now = Instant::now();
        let mut buffer = [0; PACKET];
        while let Some(packet) = self.queues.to_send.pop_front() {
            let Some(IpAddr::V4(target)) = Tunn::dst_address(&packet) else { continue };
            let Some(peer) = self.peers.values_mut().find(|peer| peer.ip == target) else { continue };
            let targets = peer.targets(now);
            // TCP sends it again; queuing for a peer that is away would only grow.
            if targets.is_empty() {
                continue;
            }
            if let TunnResult::WriteToNetwork(packet) = peer.wireguard.encapsulate(&packet, &mut buffer) {
                Self::post(&mut self.outbox, packet, &targets);
            }
        }
    }

    /// How long the driver may sleep.
    fn pause(&mut self) -> Duration {
        let now = self.now();
        self.interface.poll_delay(now, &self.sockets).map_or(TICK, |delay| Duration::from_micros(delay.total_micros()).min(TICK))
    }
}

impl Shared {
    async fn send(&self, packet: &[u8], target: SocketAddr) {
        let target = match target {
            SocketAddr::V4(v4) if self.dual => SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port()),
            SocketAddr::V6(_) if !self.dual => return,
            other => other,
        };
        // An address out of reach from here; another one may work.
        let _ = self.udp.send_to(packet, target).await;
    }

    /// Take datagrams as they come and do nothing else: the system only keeps a few dozen, and
    /// TCP recovers slowly from losing many at once.
    async fn read(self: Arc<Self>) {
        let mut buffer = vec![0; 65536];
        loop {
            match self.udp.recv_from(&mut buffer).await {
                Ok((length, from)) => {
                    let mut arrived = self.arrived.lock().unwrap();
                    if arrived.len() < WAITING {
                        arrived.push_back((buffer[..length].to_vec(), plain(from)));
                    }
                }
                // Windows reports an earlier packet nobody took as an error here; the socket is fine.
                Err(_) => tokio::time::sleep(Duration::from_millis(1)).await,
            }
            self.wake.notify_one();
        }
    }

    async fn drive(self: Arc<Self>) {
        let mut next_tick = Instant::now();
        loop {
            let (outbox, pause) = {
                let mut state = self.state.lock().unwrap();
                if Instant::now() >= next_tick {
                    state.tick();
                    next_tick = Instant::now() + TICK;
                }
                let mut arrived = std::mem::take(&mut *self.arrived.lock().unwrap());
                // A few at a time, so that answers go out in between.
                for (datagram, from) in arrived.drain(..arrived.len().min(64)) {
                    state.datagram(&datagram, from);
                }
                let more = !arrived.is_empty();
                if more {
                    let mut later = self.arrived.lock().unwrap();
                    arrived.append(&mut later);
                    *later = arrived;
                }
                state.run_stack();
                (std::mem::take(&mut state.outbox), if more { Duration::ZERO } else { state.pause() })
            };
            for burst in outbox.chunks(BURST) {
                for (packet, target) in burst {
                    self.send(packet, *target).await;
                }
                // Let `read` have its turn on a computer with a single core.
                tokio::task::yield_now().await;
            }
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(pause) => {}
            }
        }
    }
}

impl Tunnel {
    /// Open this device's end, at `ip` in the tunnel. Needs a Tokio runtime.
    pub fn open(secret: [u8; 32], ip: Ipv4Addr) -> Result<Self> {
        let (udp, dual) = bind().map_err(|err| AppError::io("UDP", err))?;
        let secret = StaticSecret::from(secret);
        let started = Instant::now();
        let mut queues = Queues::default();
        let mut config = Config::new(HardwareAddress::Ip);
        config.random_seed = u64::from_le_bytes(random());
        let mut interface = Interface::new(config, &mut queues, smoltcp::time::Instant::ZERO);
        interface.update_ip_addrs(|addresses| {
            let _ = addresses.push(IpCidr::new(IpAddress::Ipv4(ip), PREFIX_LEN));
        });
        let state = State {
            public: PublicKey::from(&secret),
            secret,
            interface,
            queues,
            sockets: SocketSet::new(Vec::new()),
            peers: BTreeMap::new(),
            next_peer: 0,
            listeners: HashMap::new(),
            closing: Vec::new(),
            stun: HashMap::new(),
            next_port: 49152 + u16::from_le_bytes(random()) % 16384,
            started,
            outbox: Vec::new(),
        };
        let shared = Arc::new(Shared { state: Mutex::new(state), wake: Notify::new(), udp, arrived: Mutex::default(), dual });
        let driver = tokio::spawn(shared.clone().drive());
        let reader = tokio::spawn(shared.clone().read());
        Ok(Self { shared, driver, reader })
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.shared.state.lock().unwrap().public.to_bytes()
    }

    /// Accept a peer with this key as the owner of `ip`.
    pub fn add_peer(&self, key: [u8; 32], ip: Ipv4Addr) {
        let mut state = self.shared.state.lock().unwrap();
        let (key, now) = (PublicKey::from(key), Instant::now());
        // WireGuard has 24 bits for it.
        let index = state.next_peer & 0xff_ffff;
        state.next_peer += 1;
        let wireguard = Tunn::new(state.secret.clone(), key, None, Some(KEEPALIVE_SECS), index, None);
        state.peers.insert(index, Peer { ip, key, wireguard, endpoint: None, candidates: Vec::new(), searching: None, next_punch: now });
    }

    /// Stop accepting a peer, and end its connections.
    pub fn remove_peer(&self, ip: Ipv4Addr) {
        let mut state = self.shared.state.lock().unwrap();
        state.peers.retain(|_, peer| peer.ip != ip);
        for (_, socket) in state.sockets.iter_mut() {
            let smoltcp::socket::Socket::Tcp(socket) = socket;
            if socket.remote_endpoint().is_some_and(|remote| remote.addr == IpAddress::Ipv4(ip)) {
                socket.abort();
            }
        }
    }

    /// Look for a peer at these addresses for the next `PUNCH_FOR`. The peer must do the same at
    /// about the same time, unless one side can be reached directly. A connection it has stays until
    /// it is heard from elsewhere, so a false address does no harm.
    pub fn connect_peer(&self, ip: Ipv4Addr, candidates: Vec<SocketAddr>) {
        let mut state = self.shared.state.lock().unwrap();
        if let Some(peer) = state.peers.values_mut().find(|peer| peer.ip == ip) {
            peer.candidates = candidates;
            peer.next_punch = Instant::now();
            peer.searching = Some(peer.next_punch);
        }
    }

    /// Where a peer is, while it is connected.
    pub fn endpoint(&self, ip: Ipv4Addr) -> Option<SocketAddr> {
        let state = self.shared.state.lock().unwrap();
        state.peers.values().find(|peer| peer.ip == ip)?.connected(Instant::now())
    }

    /// Whether any TCP connection is open, or being opened.
    pub fn busy(&self) -> bool {
        self.shared.state.lock().unwrap().sockets.iter().any(|(_, smoltcp::socket::Socket::Tcp(socket))| socket.is_active())
    }

    /// The address a STUN server sees this device at.
    pub async fn public_address(&self, server: SocketAddr) -> Result<SocketAddr> {
        let id = random();
        let (sender, mut answer) = oneshot::channel();
        self.shared.state.lock().unwrap().stun.insert(id, sender);
        for _ in 0..3 {
            self.shared.send(&stun::request(&id), server).await;
            if let Ok(Ok(address)) = tokio::time::timeout(Duration::from_millis(500), &mut answer).await {
                return Ok(plain(address));
            }
        }
        Err(AppError::new("net_stun", format!("{server} did not answer")))
    }

    /// This device's addresses in its own network.
    pub fn local_addresses(&self) -> Vec<SocketAddr> {
        let Ok(port) = self.shared.udp.local_addr().map(|address| address.port()) else { return Vec::new() };
        // Connecting a UDP socket sends nothing; it only makes the system choose a source address.
        let source = |from: &str, to: &str| {
            let socket = std::net::UdpSocket::bind(from).ok()?;
            socket.connect(to).ok()?;
            Some(SocketAddr::new(socket.local_addr().ok()?.ip(), port))
        };
        let v4 = source("0.0.0.0:0", "1.1.1.1:53");
        let v6 = source("[::]:0", "[2606:4700:4700::1111]:53").filter(|_| self.shared.dual);
        v4.into_iter().chain(v6).collect()
    }

    /// Every address this device may be reached at, for a peer's `connect_peer`.
    pub async fn addresses(&self) -> Vec<SocketAddr> {
        let mut found = self.local_addresses();
        // Asking over a network that is not there would only take time.
        let has_v6 = found.iter().any(SocketAddr::is_ipv6);
        let ask = |server: &'static str| async move {
            let resolved: Vec<SocketAddr> = tokio::net::lookup_host(server).await.map(Iterator::collect).unwrap_or_default();
            // Phone networks often share an IPv4 address between customers, but not an IPv6 one.
            let v4 = resolved.iter().find(|address| address.is_ipv4()).copied();
            let v6 = resolved.iter().find(|address| address.is_ipv6()).copied().filter(|_| has_v6);
            let public = |server: Option<SocketAddr>| async move { self.public_address(server?).await.ok() };
            let (v4, v6) = tokio::join!(public(v4), public(v6));
            [v4, v6]
        };
        // Two servers: a router with two ways out shows each of them another address.
        for address in futures_util::future::join_all(stun::SERVERS.iter().map(|server| ask(server))).await.into_iter().flatten().flatten() {
            if !found.contains(&address) {
                found.push(address);
            }
        }
        found
    }

    /// Open a TCP connection to a port of a peer.
    pub async fn dial(&self, ip: Ipv4Addr, port: u16) -> io::Result<TunnelStream> {
        let mut stream = {
            let mut state = self.shared.state.lock().unwrap();
            let state = &mut *state;
            let local = state.next_port;
            state.next_port = if local == u16::MAX { 49152 } else { local + 1 };
            let mut socket = new_socket();
            socket.connect(state.interface.context(), (IpAddress::Ipv4(ip), port), local).map_err(|err| io::Error::other(err.to_string()))?;
            TunnelStream { shared: self.shared.clone(), handle: state.sockets.add(socket) }
        };
        self.shared.wake.notify_one();
        std::future::poll_fn(|context| stream.poll_connected(context)).await?;
        Ok(stream)
    }

    /// Accept connections from peers on a port.
    pub fn listen(&self, port: u16) -> TunnelListener {
        let (accepted, incoming) = mpsc::unbounded_channel();
        let mut state = self.shared.state.lock().unwrap();
        let waiting = vec![state.sockets.add(listening_socket(port))];
        state.listeners.insert(port, Listener { waiting, accepted });
        TunnelListener { shared: self.shared.clone(), port, incoming }
    }
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).expect("the system gives random bytes");
    bytes
}

/// A port peers can connect to, until it is dropped.
pub struct TunnelListener {
    shared: Arc<Shared>,
    port: u16,
    incoming: mpsc::UnboundedReceiver<SocketHandle>,
}

impl TunnelListener {
    /// The next connection and the address of the peer that opened it; `None` once the tunnel is
    /// gone.
    pub async fn accept(&mut self) -> Option<(TunnelStream, Ipv4Addr)> {
        loop {
            let stream = TunnelStream { shared: self.shared.clone(), handle: self.incoming.recv().await? };
            let remote = stream.with(|socket| socket.remote_endpoint());
            if let Some(smoltcp::wire::IpEndpoint { addr: IpAddress::Ipv4(ip), .. }) = remote {
                return Some((stream, ip));
            }
        }
    }
}

impl Drop for TunnelListener {
    fn drop(&mut self) {
        // Connections nobody accepted; dropping the stream closes them.
        while let Ok(handle) = self.incoming.try_recv() {
            drop(TunnelStream { shared: self.shared.clone(), handle });
        }
        let mut state = self.shared.state.lock().unwrap();
        if let Some(listener) = state.listeners.remove(&self.port) {
            for handle in listener.waiting {
                state.sockets.get_mut::<tcp::Socket>(handle).abort();
                state.closing.push(handle);
            }
        }
    }
}

/// A TCP connection through the tunnel.
pub struct TunnelStream {
    shared: Arc<Shared>,
    handle: SocketHandle,
}

impl TunnelStream {
    fn with<T>(&self, work: impl FnOnce(&mut tcp::Socket<'static>) -> T) -> T {
        work(self.shared.state.lock().unwrap().sockets.get_mut(self.handle))
    }

    fn poll_connected(&mut self, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.with(|socket| match socket.state() {
            tcp::State::SynSent | tcp::State::SynReceived => {
                socket.register_send_waker(context.waker());
                Poll::Pending
            }
            tcp::State::Closed => Poll::Ready(Err(io::ErrorKind::ConnectionRefused.into())),
            _ => Poll::Ready(Ok(())),
        })
    }
}

impl AsyncRead for TunnelStream {
    fn poll_read(self: Pin<&mut Self>, context: &mut Context<'_>, buffer: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let result = self.with(|socket| {
            if !socket.can_recv() && socket.may_recv() {
                socket.register_recv_waker(context.waker());
                return Poll::Pending;
            }
            match socket.recv_slice(buffer.initialize_unfilled()) {
                Ok(length) => buffer.advance(length),
                Err(tcp::RecvError::Finished) => {}
                Err(tcp::RecvError::InvalidState) => return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into())),
            }
            Poll::Ready(Ok(()))
        });
        // The other side may be waiting to hear that there is room again.
        if result.is_ready() {
            self.shared.wake.notify_one();
        }
        result
    }
}

impl AsyncWrite for TunnelStream {
    fn poll_write(self: Pin<&mut Self>, context: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        let result = self.with(|socket| {
            if !socket.may_send() {
                return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
            }
            if !socket.can_send() {
                socket.register_send_waker(context.waker());
                return Poll::Pending;
            }
            Poll::Ready(socket.send_slice(data).map_err(|_| io::ErrorKind::BrokenPipe.into()))
        });
        if result.is_ready() {
            self.shared.wake.notify_one();
        }
        result
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.with(|socket| socket.close());
        self.shared.wake.notify_one();
        Poll::Ready(Ok(()))
    }
}

impl Drop for TunnelStream {
    fn drop(&mut self) {
        {
            let mut state = self.shared.state.lock().unwrap();
            let socket = state.sockets.get_mut::<tcp::Socket>(self.handle);
            // Without a reader, more data from the other side would hold the socket open forever.
            if socket.recv_queue() > 0 {
                socket.abort();
            } else {
                socket.close();
            }
            state.closing.push(self.handle);
        }
        self.shared.wake.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const LAPTOP: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 1);
    const TABLET: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 2);

    fn loopback(tunnel: &Tunnel) -> Vec<SocketAddr> {
        let port = tunnel.shared.udp.local_addr().unwrap().port();
        // One nobody is at, as in real life.
        vec!["127.0.0.1:9".parse().unwrap(), SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port)]
    }

    fn pair() -> (Tunnel, Tunnel) {
        let laptop = Tunnel::open(random(), LAPTOP).unwrap();
        let tablet = Tunnel::open(random(), TABLET).unwrap();
        laptop.add_peer(tablet.public_key(), TABLET);
        tablet.add_peer(laptop.public_key(), LAPTOP);
        laptop.connect_peer(TABLET, loopback(&tablet));
        tablet.connect_peer(LAPTOP, loopback(&laptop));
        (laptop, tablet)
    }

    async fn within<T>(work: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(20), work).await.expect("in time")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn carries_connections_both_ways() {
        let (laptop, tablet) = pair();
        let mut listener = laptop.listen(22);
        let server = tokio::spawn(async move {
            while let Some((stream, from)) = listener.accept().await {
                assert_eq!(from, TABLET);
                tokio::spawn(async move {
                    let (mut reader, mut writer) = tokio::io::split(stream);
                    let _ = tokio::io::copy(&mut reader, &mut writer).await;
                    let _ = writer.shutdown().await;
                });
            }
        });
        // Several at once, each larger than the buffers.
        let tablet = Arc::new(tablet);
        let mut clients = Vec::new();
        for seed in 0..12u8 {
            let tablet = tablet.clone();
            clients.push(tokio::spawn(async move {
                let stream = tablet.dial(LAPTOP, 22).await.unwrap();
                let data: Vec<u8> = (0..2_000_000u32).map(|i| (i % 251) as u8 ^ seed).collect();
                let (mut reader, mut writer) = tokio::io::split(stream);
                let sent = data.clone();
                let writing = tokio::spawn(async move {
                    writer.write_all(&sent).await.unwrap();
                    writer.shutdown().await.unwrap();
                });
                let mut back = Vec::new();
                reader.read_to_end(&mut back).await.unwrap();
                writing.await.unwrap();
                assert!(back == data, "the data came back changed");
            }));
        }
        for client in clients {
            within(client).await.unwrap();
        }
        assert!(tablet.endpoint(LAPTOP).is_some() && laptop.endpoint(TABLET).is_some());
        // Told of a place where it is not, as a relay repeating an old message would.
        laptop.connect_peer(TABLET, vec!["127.0.0.1:9".parse().unwrap()]);
        assert!(laptop.endpoint(TABLET).is_some());
        let mut stream = within(tablet.dial(LAPTOP, 22)).await.unwrap();
        stream.write_all(b"x").await.unwrap();
        assert_eq!(within(stream.read_u8()).await.unwrap(), b'x');
        // Nothing listens there.
        let refused = within(tablet.dial(LAPTOP, 23)).await.err().unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
        drop(laptop);
        within(server).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ignores_strangers() {
        let laptop = Tunnel::open(random(), LAPTOP).unwrap();
        let stranger = Tunnel::open(random(), TABLET).unwrap();
        // The laptop knows a device at that address, but with another key.
        laptop.add_peer(PublicKey::from(&StaticSecret::from(random::<32>())).to_bytes(), TABLET);
        stranger.add_peer(laptop.public_key(), LAPTOP);
        stranger.connect_peer(LAPTOP, loopback(&laptop));
        let _listener = laptop.listen(22);
        let dialed = tokio::time::timeout(Duration::from_secs(3), stranger.dial(LAPTOP, 22)).await;
        assert!(dialed.is_err(), "a stranger got an answer");
        assert_eq!(laptop.endpoint(TABLET), None);
        assert_eq!(stranger.endpoint(LAPTOP), None);
    }

    /// Stands between two tunnels like a mobile network: `delay` each way, `rate` bytes per second
    /// from the laptop with a queue of `queue` bytes, and every `lose`th packet lost.
    async fn network(laptop: &Tunnel, tablet: &Tunnel, delay: Duration, rate: f64, queue: f64, lose: u64) {
        // Each side sends to a socket of the network, which passes it on from the other one's.
        let sides = [UdpSocket::bind("127.0.0.1:0").await.unwrap(), UdpSocket::bind("127.0.0.1:0").await.unwrap()];
        let sides = Arc::new(sides);
        let real = [loopback(laptop)[1], loopback(tablet)[1]];
        laptop.connect_peer(TABLET, vec![sides[0].local_addr().unwrap()]);
        tablet.connect_peer(LAPTOP, vec![sides[1].local_addr().unwrap()]);
        for side in 0..2 {
            let sides = sides.clone();
            tokio::spawn(async move {
                let (mut buffer, mut free, mut count) = (vec![0; 2048], Instant::now(), 0u64);
                while let Ok((length, _)) = sides[side].recv_from(&mut buffer).await {
                    let now = Instant::now();
                    let mut at = now;
                    if side == 0 {
                        count += 1;
                        free = free.max(now);
                        let waiting = (free - now).as_secs_f64() * rate;
                        if waiting > queue || count % lose == 0 {
                            continue;
                        }
                        free += Duration::from_secs_f64(length as f64 / rate);
                        at = free;
                    }
                    let (sides, packet, target) = (sides.clone(), buffer[..length].to_vec(), real[1 - side]);
                    tokio::spawn(async move {
                        tokio::time::sleep_until((at + delay).into()).await;
                        let _ = sides[1 - side].send_to(&packet, target).await;
                    });
                }
            });
        }
    }

    /// `cargo test --release -p awan-core --lib speed -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "measures"]
    async fn speed_on_a_mobile_network() {
        for (mbit, queue, lose) in [(20.0, 256_000.0, u64::MAX), (20.0, 64_000.0, u64::MAX), (20.0, 256_000.0, 1000), (20.0, 256_000.0, 100)] {
            let laptop = Tunnel::open(random(), LAPTOP).unwrap();
            let tablet = Tunnel::open(random(), TABLET).unwrap();
            laptop.add_peer(tablet.public_key(), TABLET);
            tablet.add_peer(laptop.public_key(), LAPTOP);
            network(&laptop, &tablet, Duration::from_millis(30), mbit * 125_000.0, queue, lose).await;
            let mut listener = laptop.listen(22);
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.write_all(&vec![7; 100_000_000]).await;
            });
            let mut stream = within(tablet.dial(LAPTOP, 22)).await.unwrap();
            let (started, mut total, mut buffer, mut longest, mut last) = (Instant::now(), 0, vec![0; 65536], Duration::ZERO, Instant::now());
            while started.elapsed() < Duration::from_secs(8) {
                if let Ok(Ok(length)) = tokio::time::timeout(Duration::from_secs(1), stream.read(&mut buffer)).await {
                    total += length;
                    longest = longest.max(last.elapsed());
                    last = Instant::now();
                }
            }
            println!("{mbit} Mbit/s, queue {queue}, one lost in {lose}: {:.1} Mbit/s, longest wait {} ms", total as f64 / 125_000.0 / started.elapsed().as_secs_f64(), longest.as_millis());
        }
    }
}
