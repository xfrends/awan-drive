//! Can two devices reach each other through their networks? Run by `scripts/net-probe.sh`.
//!
//! `net_probe host` waits for the other device, `net_probe client` connects to it and measures.
//! Each prints a `ME <key> <addresses>` line, to be given to the other one as its input. The keys
//! are made for one run only.

use awan_core::net::stun::SERVERS;
use awan_core::net::tunnel::{Tunnel, PUNCH_FOR};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const HOST: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 1);
const CLIENT: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 2);
const PORT: u16 = 7;
const BYTES: usize = 5_000_000;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let bytes: Option<Vec<u8>> = (0..64).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect();
    bytes?.try_into().ok()
}

/// Addresses to tell the other device, with what the router does to them reported on the way.
async fn addresses(tunnel: &Tunnel, name: &str) -> Vec<SocketAddr> {
    let mut found = tunnel.local_addresses();
    let mut v4 = Vec::new();
    for server in SERVERS {
        // Both kinds of address: a phone network often shares its IPv4 address but not its IPv6.
        let resolved: Vec<SocketAddr> = tokio::net::lookup_host(server).await.map(Iterator::collect).unwrap_or_default();
        let picks = [resolved.iter().find(|address| address.is_ipv4()), resolved.iter().find(|address| address.is_ipv6())];
        for server in picks.into_iter().flatten() {
            if let Ok(address) = tunnel.public_address(*server).await {
                if address.is_ipv4() {
                    v4.push(address);
                }
                if !found.contains(&address) {
                    found.push(address);
                }
            }
        }
    }
    let kind = match v4.as_slice() {
        [first, second] if first == second => "easy (same public port for everyone)",
        // More than one way out, each keeping the port: the other device is told about both.
        [first, second] if first.port() == second.port() => "fair (same public port, but more than one public address)",
        [_, _] => "hard (another public port for each destination)",
        _ => "unknown (too few STUN servers answered)",
    };
    eprintln!("[{name}] IPv4 NAT: {kind}; IPv6: {}", if found.iter().any(SocketAddr::is_ipv6) { "yes" } else { "no" });
    found
}

#[tokio::main]
async fn main() {
    let host = match std::env::args().nth(1).as_deref() {
        Some("host") => true,
        Some("client") => false,
        _ => panic!("usage: net_probe host|client"),
    };
    let (name, me, other) = if host { ("host", HOST, CLIENT) } else { ("client", CLIENT, HOST) };
    let mut secret = [0; 32];
    getrandom::getrandom(&mut secret).unwrap();
    let tunnel = Tunnel::open(secret, me).unwrap();
    let mut listener = tunnel.listen(PORT);
    let list: Vec<String> = addresses(&tunnel, name).await.iter().map(ToString::to_string).collect();
    println!("ME {} {}", hex(&tunnel.public_key()), list.join(" "));

    let line = tokio::task::spawn_blocking(|| std::io::stdin().lines().map_while(Result::ok).find(|line| line.starts_with("ME ")));
    let line = line.await.unwrap().expect("the other device's ME line");
    let mut words = line.split_whitespace().skip(1);
    let key = words.next().and_then(unhex).expect("a key");
    tunnel.add_peer(key, other);
    tunnel.connect_peer(other, words.filter_map(|word| word.parse().ok()).collect());

    let started = Instant::now();
    if host {
        let Ok(Some((mut stream, _))) = tokio::time::timeout(PUNCH_FOR + Duration::from_secs(5), listener.accept()).await else {
            return eprintln!("[host] nobody came");
        };
        let mut byte = [0];
        for _ in 0..10 {
            stream.read_exact(&mut byte).await.unwrap();
            stream.write_all(&byte).await.unwrap();
        }
        stream.write_all(&vec![1; BYTES]).await.unwrap();
        // Until the client has read it all and hangs up.
        let _ = stream.read(&mut byte).await;
        return;
    }
    let Ok(Ok(mut stream)) = tokio::time::timeout(PUNCH_FOR, tunnel.dial(HOST, PORT)).await else {
        println!("RESULT failed: no direct path in {PUNCH_FOR:?}");
        std::process::exit(1);
    };
    let connected = started.elapsed();
    let kind = match tunnel.endpoint(HOST).map(|address| address.ip().to_canonical()) {
        Some(std::net::IpAddr::V6(_)) => "IPv6",
        Some(std::net::IpAddr::V4(ip)) if ip.is_private() || ip.is_loopback() => "the local network",
        _ => "IPv4 through the routers",
    };
    let mut byte = [0];
    let echo = Instant::now();
    for _ in 0..10 {
        stream.write_all(&byte).await.unwrap();
        stream.read_exact(&mut byte).await.unwrap();
    }
    let echo = echo.elapsed() / 10;
    let transfer = Instant::now();
    let mut data = vec![0; BYTES];
    stream.read_exact(&mut data).await.unwrap();
    let speed = BYTES as f64 * 8.0 / 1e6 / transfer.elapsed().as_secs_f64();
    println!("RESULT connected over {kind} in {connected:.1?}; round trip {echo:.0?}; {speed:.1} Mbit/s");
}
