//! FTP file browsing end to end, against a small FTP server started by the test itself (passive
//! mode, one folder on disk, optionally FTPS with the self-signed certificate in `data/`). It
//! speaks just enough of the protocol for the app: AUTH TLS/PBSZ/PROT, login, PWD/CWD, MLSD or
//! LIST, RETR/STOR, SIZE, MKD/RMD/DELE, RNFR/RNTO and SITE CHMOD.

use awan_core::error::AppError;
use awan_core::files::{Direction, FileSessions, TransferEvent, TransferItem, TransferSink};
use awan_core::random_hex;
use awan_core::secrets::MemoryStore;
use awan_core::ssh::{HostSource, Protocol, SshAuth, SshHostInput, SshManager};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const USER: &str = "awan";
const PASSWORD: &str = "rahasia";

/// The certificate in `tests/data` (self-signed for 127.0.0.1), for FTPS.
fn tls_config() -> Arc<ServerConfig> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let cert = CertificateDer::from_pem_file(data.join("ftps-cert.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_file(data.join("ftps-key.pem")).unwrap();
    #[allow(deprecated)] // ring lacks post-quantum key exchange; irrelevant for a test
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    Arc::new(config)
}

/// Serves `root` on a free port until the test ends. `mlsd: false` makes it an older server
/// that only lists with `LIST`; `tls` makes it accept `AUTH TLS`.
fn start_server(root: PathBuf, mlsd: bool, tls: Option<Arc<ServerConfig>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (root, tls) = (root.clone(), tls.clone());
            std::thread::spawn(move || {
                let session = Session { root, cwd: "/".into(), passive: None, rename_from: None, mlsd, tls, private: false };
                let _ = session.run(stream);
            });
        }
    });
    port
}

/// A connection, plain or inside TLS.
enum Conn {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ServerConnection, TcpStream>>),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(stream) => stream.read(buf),
            // A peer that closes without saying goodbye in TLS has still finished.
            Conn::Tls(stream) => match stream.read(buf) {
                Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
                other => other,
            },
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(stream) => stream.write(buf),
            Conn::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Plain(stream) => stream.flush(),
            Conn::Tls(stream) => stream.flush(),
        }
    }
}

impl Conn {
    fn secure(stream: TcpStream, tls: &Arc<ServerConfig>) -> std::io::Result<Self> {
        let session = ServerConnection::new(tls.clone()).map_err(std::io::Error::other)?;
        Ok(Conn::Tls(Box::new(StreamOwned::new(session, stream))))
    }

    /// End a data connection the way TLS wants it.
    fn close(mut self) -> std::io::Result<()> {
        if let Conn::Tls(stream) = &mut self {
            stream.conn.send_close_notify();
            stream.flush()?;
        }
        Ok(())
    }
}

fn send(conn: &mut BufReader<Conn>, text: &str) -> std::io::Result<()> {
    let conn = conn.get_mut();
    conn.write_all(format!("{text}\r\n").as_bytes())?;
    conn.flush()
}

struct Session {
    root: PathBuf,
    /// Always absolute, always without a trailing slash (except `/`).
    cwd: String,
    passive: Option<TcpListener>,
    rename_from: Option<PathBuf>,
    mlsd: bool,
    tls: Option<Arc<ServerConfig>>,
    /// `PROT P`: data connections use TLS too.
    private: bool,
}

impl Session {
    fn resolve(&self, arg: &str) -> String {
        let joined = if arg.starts_with('/') { arg.to_string() } else { format!("{}/{arg}", self.cwd) };
        let mut parts: Vec<&str> = Vec::new();
        for part in joined.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        format!("/{}", parts.join("/"))
    }

    fn local(&self, arg: &str) -> PathBuf {
        self.root.join(self.resolve(arg).trim_start_matches('/'))
    }

    fn data(&mut self) -> std::io::Result<Conn> {
        let listener = self.passive.take().ok_or_else(|| std::io::Error::other("no PASV"))?;
        let stream = listener.accept()?.0;
        match (&self.tls, self.private) {
            (Some(tls), true) => Conn::secure(stream, tls),
            _ => Ok(Conn::Plain(stream)),
        }
    }

    fn run(mut self, stream: TcpStream) -> std::io::Result<()> {
        let mut reader = BufReader::new(Conn::Plain(stream));
        send(&mut reader, "220 test server ready")?;
        let mut user_ok = false;
        let mut logged_in = false;
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                return Ok(());
            }
            let line = line.trim_end_matches(['\r', '\n']);
            let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
            let cmd = cmd.to_ascii_uppercase();
            if !logged_in && !matches!(cmd.as_str(), "USER" | "PASS" | "QUIT" | "AUTH" | "PBSZ" | "PROT") {
                send(&mut reader, "530 log in first")?;
                continue;
            }
            match cmd.as_str() {
                "AUTH" => match (&self.tls, reader.into_inner()) {
                    (Some(tls), Conn::Plain(stream)) => {
                        let mut plain = BufReader::new(Conn::Plain(stream.try_clone()?));
                        send(&mut plain, "234 go ahead")?;
                        reader = BufReader::new(Conn::secure(stream, tls)?);
                    }
                    (_, conn) => {
                        reader = BufReader::new(conn);
                        send(&mut reader, "502 no TLS here")?;
                    }
                },
                "PBSZ" => send(&mut reader, "200 ok")?,
                "PROT" => {
                    self.private = arg.eq_ignore_ascii_case("P");
                    send(&mut reader, "200 ok")?;
                }
                "USER" => {
                    user_ok = arg == USER;
                    send(&mut reader, "331 password please")?;
                }
                "PASS" if user_ok && arg == PASSWORD => {
                    logged_in = true;
                    send(&mut reader, "230 welcome")?;
                }
                "PASS" => send(&mut reader, "530 login incorrect")?,
                "TYPE" | "NOOP" => send(&mut reader, "200 ok")?,
                "PWD" => send(&mut reader, &format!("257 \"{}\" is the current folder", self.cwd))?,
                "CWD" => {
                    if self.local(arg).is_dir() {
                        self.cwd = self.resolve(arg);
                        send(&mut reader, "250 ok")?;
                    } else {
                        send(&mut reader, "550 no such folder")?;
                    }
                }
                "PASV" => {
                    let listener = TcpListener::bind("127.0.0.1:0")?;
                    let port = listener.local_addr()?.port();
                    self.passive = Some(listener);
                    send(&mut reader, &format!("227 Entering Passive Mode (127,0,0,1,{},{})", port / 256, port % 256))?;
                }
                "MLSD" | "LIST" => {
                    if cmd == "MLSD" && !self.mlsd {
                        send(&mut reader, "500 unknown command")?;
                        continue;
                    }
                    let path = if arg.is_empty() || arg.starts_with('-') { "." } else { arg };
                    let Ok(entries) = std::fs::read_dir(self.local(path)) else {
                        send(&mut reader, "550 no such folder")?;
                        continue;
                    };
                    let mut data = self.data()?;
                    send(&mut reader, "150 here it comes")?;
                    for entry in entries.flatten() {
                        let meta = entry.metadata()?;
                        let name = entry.file_name().to_string_lossy().into_owned();
                        let text = if cmd == "MLSD" {
                            let kind = if meta.is_dir() { "dir" } else { "file" };
                            format!("type={kind};size={};modify=20260102030405;UNIX.mode=0640; {name}\r\n", meta.len())
                        } else {
                            let kind = if meta.is_dir() { 'd' } else { '-' };
                            format!("{kind}rwxr-x--- 1 owner group {} Jan 02 03:04 {name}\r\n", meta.len())
                        };
                        data.write_all(text.as_bytes())?;
                    }
                    data.close()?;
                    send(&mut reader, "226 done")?;
                }
                "SIZE" => match std::fs::metadata(self.local(arg)) {
                    Ok(meta) if meta.is_file() => send(&mut reader, &format!("213 {}", meta.len()))?,
                    _ => send(&mut reader, "550 not a file")?,
                },
                "RETR" => {
                    let Ok(mut file) = std::fs::File::open(self.local(arg)).and_then(|file| {
                        if file.metadata()?.is_file() { Ok(file) } else { Err(std::io::Error::other("folder")) }
                    }) else {
                        send(&mut reader, "550 no such file")?;
                        continue;
                    };
                    let mut data = self.data()?;
                    send(&mut reader, "150 sending")?;
                    std::io::copy(&mut file, &mut data)?;
                    data.close()?;
                    send(&mut reader, "226 sent")?;
                }
                "STOR" => {
                    let Ok(mut file) = std::fs::File::create(self.local(arg)) else {
                        send(&mut reader, "553 cannot create")?;
                        continue;
                    };
                    let mut data = self.data()?;
                    send(&mut reader, "150 send it")?;
                    std::io::copy(&mut data, &mut file)?;
                    send(&mut reader, "226 stored")?;
                }
                "MKD" => match std::fs::create_dir(self.local(arg)) {
                    Ok(()) => send(&mut reader, &format!("257 \"{}\" created", self.resolve(arg)))?,
                    Err(_) => send(&mut reader, "550 cannot create")?,
                },
                "RMD" => match std::fs::remove_dir(self.local(arg)) {
                    Ok(()) => send(&mut reader, "250 removed")?,
                    Err(_) => send(&mut reader, "550 cannot remove")?,
                },
                "DELE" => {
                    let path = self.local(arg);
                    if path.is_file() && std::fs::remove_file(path).is_ok() {
                        send(&mut reader, "250 deleted")?;
                    } else {
                        send(&mut reader, "550 not a file")?;
                    }
                }
                "RNFR" => {
                    let path = self.local(arg);
                    if path.exists() {
                        self.rename_from = Some(path);
                        send(&mut reader, "350 ready for RNTO")?;
                    } else {
                        send(&mut reader, "550 no such file")?;
                    }
                }
                "RNTO" => match self.rename_from.take().map(|from| std::fs::rename(from, self.local(arg))) {
                    Some(Ok(())) => send(&mut reader, "250 renamed")?,
                    _ => send(&mut reader, "550 cannot rename")?,
                },
                "SITE" => {
                    let mut words = arg.splitn(3, ' ');
                    match (words.next(), words.next().map(|mode| u32::from_str_radix(mode, 8)), words.next()) {
                        (Some(site), Some(Ok(mode)), Some(path)) if site.eq_ignore_ascii_case("CHMOD") => {
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::PermissionsExt;
                                std::fs::set_permissions(self.local(path), std::fs::Permissions::from_mode(mode))?;
                            }
                            let _ = (mode, path);
                            send(&mut reader, "200 mode changed")?;
                        }
                        _ => send(&mut reader, "501 bad SITE command")?,
                    }
                }
                "QUIT" => {
                    send(&mut reader, "221 bye")?;
                    return Ok(());
                }
                _ => send(&mut reader, "502 not implemented")?,
            }
        }
    }
}

fn manager(dir: &Path) -> SshManager {
    SshManager::new(&dir.join("config"), None, Box::new(MemoryStore::default()))
}

fn ftp_host(port: u16, password: &str) -> SshHostInput {
    SshHostInput {
        id: None,
        name: format!("ftp-{port}"),
        host: "127.0.0.1".into(),
        port,
        username: USER.into(),
        auth: SshAuth::Password,
        protocol: Protocol::Ftp,
        source: HostSource::App,
        secret: Some(password.into()),
    }
}

/// Run a transfer to its end and return how it ended.
async fn transfer(files: &FileSessions, session: &str, direction: Direction, items: Vec<TransferItem>) -> TransferEvent {
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = events.clone();
    let sink: TransferSink = Arc::new(move |event| seen.lock().unwrap().push(event));
    files.transfer(session, "w1", direction, items, sink).unwrap();
    let started = Instant::now();
    loop {
        if let Some(last) = events.lock().unwrap().last().filter(|event| !matches!(event, TransferEvent::Progress { .. })) {
            return last.clone();
        }
        assert!(started.elapsed() < Duration::from_secs(20), "the transfer did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn browse(mlsd: bool) {
    let dir = std::env::temp_dir().join(format!("awan-ftp-{}", random_hex(6)));
    let served = dir.join("served");
    let local = dir.join("local");
    std::fs::create_dir_all(served.join("pub/inner")).unwrap();
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(served.join("pub/hello.txt"), "hello").unwrap();
    std::fs::write(served.join("pub/inner/big.bin"), vec![3u8; 700_000]).unwrap();
    std::fs::write(served.join("top.txt"), "top").unwrap();
    let port = start_server(served.clone(), mlsd, None);

    let ssh = manager(&dir);
    let files = FileSessions::default();

    // A wrong password is refused with a clear reason.
    let wrong = ssh.save_host(SshHostInput { name: "wrong".into(), ..ftp_host(port, "salah") }).unwrap();
    let err: AppError = files.open(&ssh, &wrong.id, "w1", false).await.unwrap_err();
    assert_eq!(err.code, "ftp_auth", "{err:?}");

    let host = ssh.save_host(ftp_host(port, PASSWORD)).unwrap();
    let opened = files.open(&ssh, &host.id, "w1", false).await.unwrap();
    assert_eq!(opened.home, "/");
    let session = opened.session_id.as_str();

    // Folders first, sizes and (with MLSD or LIST) permissions read from the listing.
    let listing = files.list(session, "/").await.unwrap();
    let names: Vec<_> = listing.entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["pub", "top.txt"]);
    assert_eq!(listing.entries[1].size, 3);
    assert_eq!(listing.entries[1].path, "/top.txt");
    assert_eq!(listing.entries[1].permissions, Some(if mlsd { 0o640 } else { 0o750 }));
    let inner = files.list(session, "/pub/inner/..").await.unwrap();
    assert_eq!(inner.path, "/pub");
    assert_eq!(inner.parent.as_deref(), Some("/"));
    assert_eq!(files.list(session, "/nope").await.unwrap_err().code, "remote_not_found");

    // Download a folder tree.
    let target = local.join("pub").display().to_string();
    let done = transfer(&files, session, Direction::Download, vec![TransferItem { source: "/pub".into(), target }]).await;
    assert_eq!(done, TransferEvent::Done);
    assert_eq!(std::fs::read_to_string(local.join("pub/hello.txt")).unwrap(), "hello");
    assert_eq!(std::fs::read(local.join("pub/inner/big.bin")).unwrap().len(), 700_000);

    // Upload it back into a new folder, while browsing on the same session meanwhile.
    files.mkdir(session, "/copy").await.unwrap();
    let source = local.join("pub").display().to_string();
    let done = transfer(&files, session, Direction::Upload, vec![TransferItem { source, target: "/copy/pub".into() }]).await;
    assert_eq!(done, TransferEvent::Done);
    assert_eq!(std::fs::read(served.join("copy/pub/inner/big.bin")).unwrap(), vec![3u8; 700_000]);
    assert!(files.list(session, "/copy").await.is_ok());

    // Rename, permissions, and deleting a folder with everything in it.
    files.rename(session, "/top.txt", "/renamed.txt").await.unwrap();
    assert!(served.join("renamed.txt").exists());
    files.chmod(session, "/renamed.txt", 0o600).await.unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(served.join("renamed.txt")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    files.remove(session, vec!["/copy".into(), "/renamed.txt".into()]).await.unwrap();
    assert!(!served.join("copy").exists());
    assert!(!served.join("renamed.txt").exists());

    // A failed transfer says why; closing the window's sessions ends them.
    let missing = TransferItem { source: "/gone.txt".into(), target: local.join("gone.txt").display().to_string() };
    match transfer(&files, session, Direction::Download, vec![missing]).await {
        TransferEvent::Failed { error } => assert_eq!(error.code, "remote_not_found", "{error:?}"),
        other => panic!("expected a failure, got {other:?}"),
    }
    assert!(!local.join("gone.txt").exists());
    files.close_owned_by("w1");
    assert_eq!(files.list(session, "/").await.unwrap_err().code, "files_closed");
    assert_eq!(files.transfer_count(), 0);

    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn ftp_with_mlsd() {
    browse(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ftp_with_list_only() {
    browse(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ftps_certificates_are_trusted_on_first_use() {
    let dir = std::env::temp_dir().join(format!("awan-ftps-{}", random_hex(6)));
    let served = dir.join("served");
    std::fs::create_dir_all(&served).unwrap();
    std::fs::write(served.join("secret.txt"), "over tls").unwrap();
    let port = start_server(served, true, Some(tls_config()));
    let ssh = manager(&dir);
    let files = FileSessions::default();
    let host = ssh.save_host(SshHostInput { protocol: Protocol::Ftps, ..ftp_host(port, PASSWORD) }).unwrap();

    // Self-signed: no authority vouches for it, so the user is asked first.
    let err = files.open(&ssh, &host.id, "w1", false).await.unwrap_err();
    assert_eq!(err.code, "hostkey_unknown", "{err:?}");
    assert!(err.detail.starts_with("SHA256:") && err.detail.len() == 7 + 32 * 3 - 1, "{}", err.detail);
    let fingerprint = err.detail;

    // Trusted: the listing and a download both go over TLS.
    let opened = files.open(&ssh, &host.id, "w1", true).await.unwrap();
    let listing = files.list(&opened.session_id, "/").await.unwrap();
    assert_eq!(listing.entries[0].name, "secret.txt");
    let target = dir.join("secret.txt");
    let item = TransferItem { source: "/secret.txt".into(), target: target.display().to_string() };
    assert_eq!(transfer(&files, &opened.session_id, Direction::Download, vec![item]).await, TransferEvent::Done);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "over tls");

    // Remembered with the server keys: no question the next time.
    let address = format!("ftps://127.0.0.1:{port}");
    let known = dir.join("config").join("ssh_known_hosts.json");
    assert!(std::fs::read_to_string(&known).unwrap().contains(&fingerprint));
    files.open(&ssh, &host.id, "w1", false).await.unwrap();

    // Another certificate on record: refused even when trusting new ones, until forgotten.
    let text = serde_json::json!({ "version": 1, "hosts": { address: "SHA256:00" } });
    std::fs::write(&known, text.to_string()).unwrap();
    assert_eq!(files.open(&ssh, &host.id, "w1", true).await.unwrap_err().code, "hostkey_changed");
    ssh.forget_host_key(&host.id).unwrap();
    files.open(&ssh, &host.id, "w1", true).await.unwrap();

    files.close_all();
    std::fs::remove_dir_all(dir).unwrap();
}
