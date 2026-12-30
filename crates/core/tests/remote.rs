//! Pairing and connecting through the public relays, and through the user's own server, run on this
//! computer by `wrangler dev`:
//!
//!   (cd server && npm install)
//!   cargo test -p awan-core --test remote -- --ignored
//!
//! Also asks the public STUN servers, as the app does.
#![cfg(unix)]

use awan_core::net::link::{Device, Host, Link};
use awan_core::db::DbConnections;
use awan_core::files::FileSessions;
use awan_core::net::pairing::{Invite, RoomKey};
use awan_core::net::remote::{HostInput, Remote};
use awan_core::net::share::{pack, Selection};
use awan_core::secrets::MemoryStore;
use awan_core::ssh::SshManager;
use awan_core::storage::FileStorage;
use awan_core::terminal::{TermEvent, TermSink};
use std::net::{TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const KEY: &str = "only for this test run";

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        // The whole group: wrangler starts the runtime as another process.
        let _ = Command::new("kill").args(["--", &format!("-{}", self.0.id())]).status();
        let _ = self.0.wait();
    }
}

fn serve() -> (Server, String) {
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let child = Command::new("node_modules/.bin/wrangler")
        .args(["dev", "--ip", "127.0.0.1", "--inspector-port", "0", "--port", &port.to_string(), "--var", &format!("SERVER_KEY:{KEY}")])
        .current_dir("../../server")
        .envs([("WRANGLER_SEND_METRICS", "false"), ("CI", "1")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("run `npm install` in server/ first");
    let server = Server(child);
    let started = Instant::now();
    // It opens the port before it can answer.
    let answers = || {
        use std::io::{Read, Write};
        let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        stream.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
        let mut start = [0; 12];
        stream.read_exact(&mut start).ok()?;
        (&start == b"HTTP/1.1 200").then_some(())
    };
    while answers().is_none() {
        assert!(started.elapsed() < Duration::from_secs(45), "the server did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    (server, format!("http://127.0.0.1:{port}"))
}

fn secret(byte: u8) -> [u8; 32] {
    [byte; 32]
}

fn link(byte: u8, code: &str) -> (Link, String) {
    let invite = Invite::parse(code).unwrap();
    (Link::new(secret(byte), invite.room, &invite.host_key, "HP").unwrap(), invite.token)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs npm install in server/, and the internet"]
async fn pairs_once_connects_and_revokes() {
    let (_server, url) = serve();
    let room = RoomKey::new(&url, KEY).unwrap();
    let saved: Arc<Mutex<Vec<Device>>> = Arc::default();
    let paired = saved.clone();
    let start = |devices| {
        let paired = paired.clone();
        let save = Box::new(move |device: &Device| {
            paired.lock().unwrap().push(device.clone());
            Ok(())
        });
        Host::start(secret(1), room.clone(), "Laptop", devices, save).unwrap()
    };
    let host = start(Vec::new());
    let started = Instant::now();
    while let Some(problem) = host.problem() {
        assert!(started.elapsed() < Duration::from_secs(10), "{problem}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut listener = host.tunnel.listen(22);
    tokio::spawn(async move {
        while let Some((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut byte = [0];
                while stream.read_exact(&mut byte).await.is_ok() && stream.write_all(&byte).await.is_ok() {}
            });
        }
    });

    // A code that was replaced by a newer one does not count.
    let old = host.invite();
    let code = host.invite();
    let (stranger, token) = link(9, &old);
    assert_eq!(stranger.connect(Some(&token)).await.unwrap_err().code, "net_refused");

    let (phone, token) = link(2, &code);
    phone.connect(Some(&token)).await.unwrap();
    assert_eq!(saved.lock().unwrap().iter().map(|device| device.name.as_str()).collect::<Vec<_>>(), ["HP"]);
    let mut stream = phone.dial(22).await.unwrap();
    stream.write_all(b"x").await.unwrap();
    assert_eq!(stream.read_u8().await.unwrap(), b'x');
    assert_eq!(phone.dial(23).await.err().unwrap().code, "net_port_closed");
    assert!(host.devices()[0].1);

    // Used up.
    let (second, token) = link(3, &code);
    assert_eq!(second.connect(Some(&token)).await.unwrap_err().code, "net_refused");

    // Paired devices come back without a code, also to a host that was restarted.
    drop((phone, stream, host));
    let host = start(saved.lock().unwrap().clone());
    let _listener = host.tunnel.listen(22);
    while host.problem().is_some() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (phone, _) = link(2, &code);
    let mut stream = phone.dial(22).await.unwrap();

    // Revoking ends what is open and keeps the device out.
    host.revoke(&saved.lock().unwrap()[0].key);
    assert!(host.devices().is_empty());
    let ended = tokio::time::timeout(Duration::from_secs(5), stream.read_u8()).await;
    assert!(!matches!(ended, Ok(Ok(_))), "data came from a host that revoked the device");
    let (again, _) = link(2, &code);
    assert_eq!(again.connect(None).await.unwrap_err().code, "net_refused");

    // Without the server's key there is nothing to join.
    let other = RoomKey::new(&url, "some other password").unwrap();
    let lost = Link::new(secret(4), other, &Invite::parse(&code).unwrap().host_key, "HP").unwrap();
    assert_eq!(lost.connect(None).await.unwrap_err().code, "net_server_refused");
}

fn remote(dir: &std::path::Path, name: &str) -> Arc<Remote> {
    Arc::new(Remote::new(Arc::new(FileStorage::new(&dir.join(name))), Box::new(MemoryStore::default()), name))
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(15), "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A web server that tells which path was asked for.
async fn web_server() -> u16 {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let length = stream.read(&mut request).await.unwrap_or(0);
                let path = String::from_utf8_lossy(&request[..length]).split(' ').nth(1).unwrap_or_default().to_string();
                let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{path}", path.len());
                let _ = stream.write_all(answer.as_bytes()).await;
            });
        }
    });
    port
}

async fn get(port: u16, path: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
    let mut answer = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), stream.read_to_string(&mut answer)).await.unwrap();
    answer
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs npm install in server/, and the internet"]
async fn terminal_files_and_web_of_a_paired_computer() {
    let (_server, url) = serve();
    use_a_paired_computer(&url, Some(KEY)).await;
}

/// The app as it comes, without any setup.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the public relays"]
async fn terminal_files_and_web_through_public_relays() {
    use_a_paired_computer("", None).await;
}

async fn use_a_paired_computer(url: &str, key: Option<&str>) {
    let dir = std::env::temp_dir().join(format!("awan-remote-{}", awan_core::random_hex(6)));
    let (laptop, phone) = (remote(&dir, "Laptop"), remote(&dir, "HP"));
    let (shared, private) = (web_server().await, web_server().await);
    let input = |ports: &[u16]| HostInput { name: "Laptop kerja".into(), server: url.into(), server_key: key.map(Into::into), web_ports: ports.to_vec() };

    assert!(!laptop.host().unwrap().enabled);
    assert_eq!(laptop.invite().unwrap_err().code, "net_stopped");
    laptop.enable(input(&[shared])).unwrap();
    let started = Instant::now();
    while let Some(problem) = laptop.host().unwrap().problem {
        assert!(started.elapsed() < Duration::from_secs(15), "{problem}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let code = laptop.invite().unwrap();
    assert!(laptop.is_own_code(&code) && !phone.is_own_code(&code));
    let computer = phone.pair(&code).await.unwrap();
    assert_eq!(computer.name, "Laptop kerja");
    until("the device in the list", || laptop.host().unwrap().devices.iter().any(|device| device.name == "HP" && device.connected)).await;
    // Neither the server's key nor a secret is in the settings.
    let settings = std::fs::read_to_string(dir.join("Laptop/remote.json")).unwrap() + &std::fs::read_to_string(dir.join("HP/remote.json")).unwrap();
    assert!(!settings.contains(KEY) && !settings.contains("secret"), "{settings}");

    let ssh = SshManager::new(&dir.join("HP"), None, Box::new(MemoryStore::default()));
    ssh.use_remote(phone.clone());
    let host = format!("r:{}", computer.id);

    // A terminal, with its size, and more output than fits in the buffers.
    let screen: Arc<Mutex<(String, Option<Option<u32>>)>> = Arc::default();
    let seen = screen.clone();
    let sink: TermSink = Box::new(move |event| match event {
        TermEvent::Data { data } => seen.lock().unwrap().0.push_str(&String::from_utf8_lossy(&data)),
        TermEvent::Closed { exit_status } => seen.lock().unwrap().1 = Some(exit_status),
    });
    let session = ssh.open(&host, "w", 100, 30, false, sink).await.unwrap();
    ssh.write(&session, b"stty size; echo awan-$((40+2))\n".to_vec()).unwrap();
    until("the shell", || screen.lock().unwrap().0.contains("awan-42") && screen.lock().unwrap().0.contains("30 100")).await;
    ssh.resize(&session, 120, 40).unwrap();
    ssh.write(&session, b"stty size; seq 1 200000 | tail -c 1200000; echo do''ne; exit 3\n".to_vec()).unwrap();
    until("the end of the shell", || screen.lock().unwrap().1.is_some()).await;
    let (text, exit) = std::mem::take(&mut *screen.lock().unwrap());
    assert!(text.contains("40 120") && text.contains("199999") && text.contains("done") && text.len() > 1_200_000, "{} bytes", text.len());
    assert_eq!(exit, Some(Some(3)));

    // Files, starting in the home folder.
    let files = FileSessions::default();
    std::fs::write(dir.join("hello.txt"), "halo").unwrap();
    let opened = files.open(&ssh, &host, "w", false).await.unwrap();
    assert_eq!(opened.home, std::fs::canonicalize(std::env::var("HOME").unwrap()).unwrap().display().to_string());
    let listing = files.list(&opened.session_id, &dir.display().to_string()).await.unwrap();
    assert_eq!(listing.entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), ["HP", "Laptop", "hello.txt"]);

    assert_eq!(phone.web_ports(&computer.id).await.unwrap(), [shared]);
    assert_eq!(ssh.all_hosts().unwrap().iter().map(|host| host.id.as_str()).collect::<Vec<_>>(), [host.as_str()]);
    // Connections handed to the phone; a database on the laptop itself is reached through it.
    let ours = SshManager::new(&dir.join("Laptop"), None, Box::new(MemoryStore::default()));
    let (laptop_db, phone_db) = (DbConnections::new(&dir.join("Laptop"), Box::new(MemoryStore::default())), DbConnections::new(&dir.join("HP"), Box::new(MemoryStore::default())));
    let lokal = serde_json::json!({ "name": "Lokal", "engine": "postgres", "host": "localhost", "port": 5432, "username": "app", "secret": "rahasia" });
    let local_db = laptop_db.save(serde_json::from_value(lokal).unwrap(), &ours).unwrap().id;
    assert!(phone.shared(&computer.id).await.unwrap().is_none());
    assert_eq!(phone.take_shared(&computer.id).await.err().unwrap().code, "share_expired");
    let (parcel, _) = pack(&Selection { databases: vec![local_db], ..Selection::default() }, &ours, &laptop_db, |_| unreachable!());
    let device = laptop.host().unwrap().devices[0].key.clone();
    laptop.share(&device, parcel).unwrap();
    assert!(laptop.host().unwrap().devices[0].sharing);
    assert_eq!(phone.shared(&computer.id).await.unwrap().unwrap().names, ["Lokal"]);
    let parcel = phone.take_shared(&computer.id).await.unwrap();
    assert_eq!(phone.save_shared(&computer.id, &parcel, &ssh, &phone_db, None).unwrap().count, 1);
    phone.shared_done(&computer.id, &parcel).await.unwrap();
    assert!(!laptop.host().unwrap().devices[0].sharing);
    let copy = phone_db.list().unwrap().remove(0);
    assert_eq!((copy.ssh_host_id.as_ref(), phone_db.password(&copy.id).unwrap().as_deref()), (Some(&host), Some("rahasia")));

    // The shared web server, several requests at once like a browser; not the other one.
    let local = phone.open_web(&computer.id, shared).await.unwrap();
    assert_eq!(phone.open_web(&computer.id, shared).await.unwrap(), local);
    let pages = futures_util::future::join_all((0..12).map(|page| async move { (page, get(local, &format!("/page{page}")).await) })).await;
    for (page, answer) in pages {
        assert!(answer.ends_with(&format!("/page{page}")), "{answer}");
    }
    assert_eq!(phone.open_web(&computer.id, private).await.unwrap_err().code, "net_port_closed");

    // Off is off, and on again needs no new code.
    laptop.disable().unwrap();
    until("the phone noticing", || std::net::TcpStream::connect(("127.0.0.1", local)).is_ok()).await;
    assert!(files.list(&opened.session_id, "/").await.is_err());
    laptop.enable(HostInput { server_key: None, ..input(&[]) }).unwrap();
    until("the room again", || laptop.host().unwrap().problem.is_none()).await;
    let fresh = remote(&dir, "HP2");
    fresh.pair(&laptop.invite().unwrap()).await.unwrap();
    assert_eq!(laptop.host().unwrap().devices.len(), 2);
    let key = laptop.host().unwrap().devices[1].key.clone();
    laptop.revoke(&key).unwrap();
    assert_eq!(laptop.host().unwrap().devices.len(), 1);

    phone.forget(&computer.id).unwrap();
    assert!(phone.computers().unwrap().is_empty());
    assert_eq!(ssh.host(&host).unwrap_err().code, "host_not_found");
    std::fs::remove_dir_all(&dir).unwrap();
}
