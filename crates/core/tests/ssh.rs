//! End-to-end test of SSH sessions against a private OpenSSH server (Linux, needs `sshd` and
//! `ssh-keygen`). The server runs as the current user on a free port and accepts keys only.
//!
//! Run with: `cargo test -p awan-core --test ssh -- --ignored --nocapture`

use awan_core::random_hex;
use awan_core::secrets::MemoryStore;
use awan_core::ssh::{HostSource, Protocol, SshAuth, SshHostInput, SshManager};
use awan_core::terminal::{TermEvent, TermSink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    port: u16,
    dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn keygen(path: &Path, passphrase: &str) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", passphrase, "-f"])
        .arg(path)
        .status()
        .expect("ssh-keygen runs");
    assert!(status.success());
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Start sshd with a fresh host key that trusts the public keys of `client_keys`.
fn start_server(dir: &Path, host_key: &str, client_keys: &[&str]) -> Server {
    let port = free_port();
    let mut authorized = String::new();
    for key in client_keys {
        authorized += &std::fs::read_to_string(dir.join(format!("{key}.pub"))).unwrap();
    }
    std::fs::write(dir.join("authorized_keys"), authorized).unwrap();
    let config = format!(
        "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nPidFile none\nUsePAM no\nStrictModes no\n\
         PasswordAuthentication no\nKbdInteractiveAuthentication no\nPubkeyAuthentication yes\n\
         AuthorizedKeysFile {}\n",
        dir.join(host_key).display(),
        dir.join("authorized_keys").display(),
    );
    std::fs::write(dir.join("sshd_config"), config).unwrap();
    let child = Command::new("/usr/sbin/sshd")
        .args(["-D", "-e", "-f"])
        .arg(dir.join("sshd_config"))
        .spawn()
        .expect("sshd starts");
    let started = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(started.elapsed() < Duration::from_secs(10), "sshd did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    Server { child, port, dir: dir.to_path_buf() }
}

fn user() -> String {
    std::env::var("USER").expect("USER is set")
}

/// Everything a session sent, as text, and whether it ended.
#[derive(Default)]
struct Screen {
    text: String,
    closed: bool,
}

fn sink(screen: &Arc<Mutex<Screen>>) -> TermSink {
    let screen = screen.clone();
    Box::new(move |event| {
        let mut screen = screen.lock().unwrap();
        match event {
            TermEvent::Data { data } => screen.text += &String::from_utf8_lossy(&data),
            TermEvent::Closed { .. } => screen.closed = true,
        }
    })
}

async fn wait_for(screen: &Arc<Mutex<Screen>>, done: impl Fn(&Screen) -> bool) {
    let started = Instant::now();
    while !done(&screen.lock().unwrap()) {
        assert!(started.elapsed() < Duration::from_secs(10), "timed out; screen: {}", screen.lock().unwrap().text);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs sshd and ssh-keygen"]
async fn shell_sessions_over_ssh() {
    let dir = std::env::temp_dir().join(format!("awan-sshd-{}", random_hex(6)));
    std::fs::create_dir_all(&dir).unwrap();
    keygen(&dir.join("host_a"), "");
    keygen(&dir.join("host_b"), "");
    keygen(&dir.join("plain"), "");
    keygen(&dir.join("locked"), "kata sandi");

    let config_dir = dir.join("config");
    let ssh = SshManager::new(&config_dir, None, Box::new(MemoryStore::default()));
    let host = |name: &str, key: &str, port: u16, secret: Option<&str>| SshHostInput {
        id: None,
        name: name.into(),
        host: "127.0.0.1".into(),
        port,
        username: user(),
        auth: SshAuth::Key { key_path: dir.join(key).to_string_lossy().into_owned() },
        protocol: Protocol::Ssh,
        source: HostSource::App,
        secret: secret.map(Into::into),
    };

    let server = start_server(&dir, "host_a", &["plain", "locked"]);
    let plain = ssh.save_host(host("plain", "plain", server.port, None)).unwrap();

    // First contact: the key is unknown until the user trusts it.
    let screen = Arc::new(Mutex::new(Screen::default()));
    let err = ssh.open(&plain.id, "w1", 80, 24, false, sink(&screen)).await.unwrap_err();
    assert_eq!(err.code, "hostkey_unknown");
    assert!(err.detail.starts_with("SHA256:"), "{}", err.detail);

    let session = ssh.open(&plain.id, "w1", 80, 24, true, sink(&screen)).await.unwrap();
    ssh.write(&session, b"echo awan-$((40+2))\n".to_vec()).unwrap();
    wait_for(&screen, |screen| screen.text.contains("awan-42")).await;
    ssh.resize(&session, 120, 40).unwrap();
    ssh.write(&session, b"stty size\n".to_vec()).unwrap();
    wait_for(&screen, |screen| screen.text.contains("40 120")).await;
    ssh.write(&session, b"exit\n".to_vec()).unwrap();
    wait_for(&screen, |screen| screen.closed).await;
    assert_eq!(ssh.session_count(), 0);

    // Known now: no question asked. Closing the owner's window ends its sessions.
    let screen = Arc::new(Mutex::new(Screen::default()));
    ssh.open(&plain.id, "w2", 80, 24, false, sink(&screen)).await.unwrap();
    ssh.close_owned_by("w2");
    wait_for(&screen, |screen| screen.closed).await;

    // A passphrase-protected key: refused without the passphrase, accepted with it.
    let locked = ssh.save_host(host("locked", "locked", server.port, None)).unwrap();
    let err = ssh.open(&locked.id, "w3", 80, 24, false, sink(&screen)).await.unwrap_err();
    assert_eq!(err.code, "ssh_key_passphrase");
    let locked = ssh
        .save_host(SshHostInput { id: Some(locked.id.clone()), ..host("locked", "locked", server.port, Some("kata sandi")) })
        .unwrap();
    let screen = Arc::new(Mutex::new(Screen::default()));
    let session = ssh.open(&locked.id, "w3", 80, 24, false, sink(&screen)).await.unwrap();
    ssh.close(&session);
    wait_for(&screen, |screen| screen.closed).await;

    // A key the server does not trust.
    let stranger = ssh.save_host(host("stranger", "host_b", server.port, None)).unwrap();
    let err = ssh.open(&stranger.id, "w4", 80, 24, false, sink(&screen)).await.unwrap_err();
    assert_eq!(err.code, "ssh_auth");

    // The same address with another server key is refused until the old one is forgotten.
    drop(server);
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["host_b", "plain"] {
        keygen(&dir.join(name), "");
    }
    let server = start_server(&dir, "host_b", &["plain"]);
    let moved = ssh.save_host(host("moved", "plain", server.port, None)).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();
    // Pretend this address was trusted with the first server's key.
    let address = format!("127.0.0.1:{}", server.port);
    let known = config_dir.join("ssh_known_hosts.json");
    let text = serde_json::json!({ "version": 1, "hosts": { address.clone(): "SHA256:old" } });
    std::fs::write(&known, text.to_string()).unwrap();
    let err = ssh.open(&moved.id, "w5", 80, 24, true, sink(&screen)).await.unwrap_err();
    assert_eq!(err.code, "hostkey_changed");
    ssh.forget_host_key(&moved.id).unwrap();
    let screen = Arc::new(Mutex::new(Screen::default()));
    let session = ssh.open(&moved.id, "w5", 80, 24, true, sink(&screen)).await.unwrap();
    ssh.close(&session);
    wait_for(&screen, |screen| screen.closed).await;
    drop(server);
}
