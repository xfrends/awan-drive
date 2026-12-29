//! File browsers: the files of a saved host over SFTP, FTP or FTPS, and the files of this
//! computer, and the transfers between them.
//!
//! A browser session logs in once and is kept for the window that opened it. SFTP runs over an
//! SSH connection made like a terminal's (same login, same server key checks, see `ssh.rs`); FTP
//! keeps one control connection for browsing and opens one more for each transfer, so browsing
//! goes on while files move. FTPS certificates that a public authority vouches for are trusted;
//! any other certificate is trusted on first use, like an SSH server key, and its fingerprint is
//! kept with the server keys.
//!
//! Remote paths are POSIX paths (`/home/user/file`). Every listed entry carries its full path,
//! so the window never joins paths itself.

use crate::error::{AppError, Result};
use crate::buckets::Buckets;
use crate::random_hex;
use crate::s3::S3Client;
use crate::ssh::{ssh_error, Client, Protocol, SshManager, CONNECT_TIMEOUT};
use russh::client;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, StatusCode};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};
use suppaftp::list::ListParser;
use suppaftp::types::FileType as FtpFileType;
use suppaftp::{FtpError, RustlsConnector, RustlsFtpStream, Status};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long an FTP server may take to answer one command.
const FTP_TIMEOUT: Duration = Duration::from_secs(30);
/// Size of the pieces a transfer reads and writes.
const CHUNK: usize = 256 * 1024;
/// How often a transfer reports its progress.
const PROGRESS_EVERY: Duration = Duration::from_millis(150);

/// One file or folder in a listing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    /// Full path, to open, rename, delete or transfer it.
    pub path: String,
    /// A folder, or a link to one.
    pub is_dir: bool,
    /// A symbolic link (to a folder when `is_dir`).
    pub is_link: bool,
    pub size: u64,
    /// Unix seconds of the last change, when known.
    pub modified: Option<i64>,
    /// Unix permission bits (`0o755`), when known.
    pub permissions: Option<u32>,
}

/// A folder's content.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// The folder's full path, as the other side spells it.
    pub path: String,
    /// The folder above, or none at the top.
    pub parent: Option<String>,
    pub entries: Vec<Entry>,
}

/// What opening a browser session gives the window.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub session_id: String,
    /// The folder the login starts in.
    pub home: String,
    pub protocol: Protocol,
}

/// Which way files move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    /// From this computer to the host.
    Upload,
    /// From the host to this computer.
    Download,
}

/// One file or folder to copy, and the full path of its copy (a folder is copied with all it
/// holds). An existing file at `target` is replaced.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferItem {
    pub source: String,
    pub target: String,
}

/// What a transfer reports, ending with exactly one of `Done`, `Failed` or `Cancelled`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TransferEvent {
    #[serde(rename_all = "camelCase")]
    Progress { bytes_done: u64, bytes_total: u64, files_done: u32, files_total: u32, current: String },
    Done,
    Failed { error: AppError },
    Cancelled,
}

pub type TransferSink = Arc<dyn Fn(TransferEvent) + Send + Sync>;

/// How to log in to an FTP server again, for each transfer and after a dropped connection.
struct FtpLogin {
    host: String,
    port: u16,
    username: String,
    password: String,
    /// TLS for FTPS, none for plain FTP.
    tls: Option<Arc<ClientConfig>>,
}

/// The browsing connection of an FTP session, opened again when the server dropped it.
struct FtpBrowser {
    conn: Option<RustlsFtpStream>,
    /// The server lists folders with `MLSD` (exact, machine-readable); `None` until tried.
    mlsd: Option<bool>,
}

enum Remote {
    Sftp {
        sftp: Arc<SftpSession>,
        /// The SSH connection under it, ended when the session is closed.
        ssh: Arc<client::Handle<Client>>,
    },
    Ftp {
        login: Arc<FtpLogin>,
        browser: Arc<Mutex<FtpBrowser>>,
    },
    /// A bucket, in the app (see `buckets.rs`). It has no connection to keep or end.
    S3(Arc<S3Client>),
}

struct FileSession {
    /// Who opened it (a file window's label), so its sessions end with it.
    owner: String,
    remote: Remote,
    /// The async runtime it was opened on, for work started outside it (a window closing).
    runtime: tokio::runtime::Handle,
}

struct Transfer {
    owner: String,
    cancel: Arc<AtomicBool>,
}

/// Open browser sessions and running transfers.
#[derive(Default)]
pub struct FileSessions {
    sessions: Mutex<HashMap<String, Arc<FileSession>>>,
    /// Shared with the tasks that run them, which remove them when done.
    transfers: Arc<Mutex<HashMap<String, Transfer>>>,
}

impl FileSessions {
    fn session(&self, session_id: &str) -> Result<Arc<FileSession>> {
        self.sessions
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .ok_or_else(|| AppError::new("files_closed", "the connection has been closed"))
    }

    /// Log in to a host for browsing. SSH hosts are browsed over SFTP. The server key (SSH) or
    /// a certificate no authority vouches for (FTPS) must be known, or `trust_new` given: see
    /// `SshManager::open` about `hostkey_unknown` and `hostkey_changed`.
    pub async fn open(&self, ssh: &SshManager, host_id: &str, owner: &str, trust_new: bool) -> Result<Opened> {
        let host = ssh.host(host_id)?;
        let (remote, home) = match host.protocol {
            Protocol::Ssh => {
                let handle = ssh.connect(host_id, trust_new).await?;
                let start = async {
                    let channel = handle.channel_open_session().await.map_err(ssh_error)?;
                    channel.request_subsystem(true, "sftp").await.map_err(ssh_error)?;
                    let sftp = SftpSession::new(channel.into_stream())
                        .await
                        .map_err(|err| AppError::new("sftp_unavailable", err.to_string()))?;
                    let home = sftp.canonicalize(".").await.map_err(sftp_error)?;
                    Ok::<_, AppError>((sftp, home))
                };
                let (sftp, home) = tokio::time::timeout(CONNECT_TIMEOUT, start)
                    .await
                    .map_err(|_| AppError::new("ssh_timeout", "the server did not start SFTP in time"))??;
                (Remote::Sftp { sftp: Arc::new(sftp), ssh: Arc::new(handle) }, home)
            }
            Protocol::Ftp | Protocol::Ftps => {
                let password = ssh
                    .saved_secret(host_id)?
                    .ok_or_else(|| AppError::new("ssh_secret_missing", "no saved password for this host"))?;
                let address = host.address();
                let secure = host.protocol == Protocol::Ftps;
                let known = if secure { ssh.known_fingerprint(&address)? } else { None };
                let seen = Arc::new(Mutex::new(None::<String>));
                let login = |tls| FtpLogin {
                    host: host.host.clone(),
                    port: host.port,
                    username: host.username.clone(),
                    password: password.clone(),
                    tls,
                };
                let first = login(secure.then(|| tls_config(known.clone(), trust_new, seen.clone())));
                let (conn, home) = blocking(move || {
                    let mut conn = first.connect()?;
                    let home = conn.pwd().map_err(ftp_error)?;
                    Ok((conn, home))
                })
                .await
                .map_err(|err| cert_problem(err, &seen, known.is_some()))?;
                // A certificate trusted just now is remembered, and expected from here on.
                let fingerprint = seen.lock().unwrap().clone().or(known);
                if let Some(fingerprint) = &fingerprint {
                    if ssh.known_fingerprint(&address)?.as_ref() != Some(fingerprint) {
                        ssh.remember_fingerprint(&address, fingerprint)?;
                    }
                }
                let login = Arc::new(login(secure.then(|| tls_config(fingerprint, false, Arc::default()))));
                let browser = Arc::new(Mutex::new(FtpBrowser { conn: Some(conn), mlsd: None }));
                (Remote::Ftp { login, browser }, home)
            }
            Protocol::S3 => return Err(AppError::invalid("a bucket is not a host")),
        };
        Ok(Opened { session_id: self.keep(owner, remote), home, protocol: host.protocol })
    }

    fn keep(&self, owner: &str, remote: Remote) -> String {
        let session_id = format!("f{}", random_hex(6));
        let runtime = tokio::runtime::Handle::current();
        let session = Arc::new(FileSession { owner: owner.to_string(), remote, runtime });
        self.sessions.lock().unwrap().insert(session_id.clone(), session);
        session_id
    }

    /// Browse a saved bucket.
    pub async fn open_bucket(&self, buckets: &Buckets, bucket_id: &str, owner: &str) -> Result<Opened> {
        let client = buckets.client(bucket_id)?;
        client.check().await?;
        Ok(Opened { session_id: self.keep(owner, Remote::S3(client)), home: "/".into(), protocol: Protocol::S3 })
    }

    /// The content of a remote folder, folders first, then by name.
    pub async fn list(&self, session_id: &str, path: &str) -> Result<Listing> {
        let session = self.session(session_id)?;
        let mut listing = match &session.remote {
            Remote::Sftp { sftp, .. } => sftp_list(sftp, path).await?,
            Remote::S3(client) => client.list(path).await?,
            Remote::Ftp { login, browser } => {
                let (login, browser, path) = (login.clone(), browser.clone(), path.to_string());
                blocking(move || with_ftp(&login, &browser, |conn, mlsd| ftp_list(conn, mlsd, &path))).await?
            }
        };
        sort_entries(&mut listing.entries);
        Ok(listing)
    }

    pub async fn mkdir(&self, session_id: &str, path: &str) -> Result<()> {
        let session = self.session(session_id)?;
        match &session.remote {
            Remote::Sftp { sftp, .. } => sftp.create_dir(path).await.map_err(sftp_error),
            Remote::S3(client) => client.mkdir(path).await,
            Remote::Ftp { login, browser } => {
                let (login, browser, path) = (login.clone(), browser.clone(), path.to_string());
                blocking(move || with_ftp(&login, &browser, |conn, _| conn.mkdir(&path).map_err(ftp_error))).await
            }
        }
    }

    pub async fn rename(&self, session_id: &str, from: &str, to: &str) -> Result<()> {
        let session = self.session(session_id)?;
        match &session.remote {
            Remote::Sftp { sftp, .. } => sftp.rename(from, to).await.map_err(sftp_error),
            Remote::S3(client) => client.rename(from, to).await,
            Remote::Ftp { login, browser } => {
                let (login, browser, from, to) = (login.clone(), browser.clone(), from.to_string(), to.to_string());
                blocking(move || with_ftp(&login, &browser, |conn, _| conn.rename(&from, &to).map_err(ftp_error))).await
            }
        }
    }

    /// Delete files, and folders with everything in them.
    pub async fn remove(&self, session_id: &str, paths: Vec<String>) -> Result<()> {
        let session = self.session(session_id)?;
        match &session.remote {
            Remote::Sftp { sftp, .. } => {
                for path in paths {
                    sftp_remove(sftp, path).await?;
                }
                Ok(())
            }
            Remote::S3(client) => {
                for path in paths {
                    client.remove(&path).await?;
                }
                Ok(())
            }
            Remote::Ftp { login, browser } => {
                let (login, browser) = (login.clone(), browser.clone());
                blocking(move || {
                    with_ftp(&login, &browser, |conn, mlsd| {
                        for path in &paths {
                            ftp_remove(conn, mlsd, path)?;
                        }
                        Ok(())
                    })
                })
                .await
            }
        }
    }

    /// Change a remote file's permission bits (`0o644`). FTP servers may not support it.
    pub async fn chmod(&self, session_id: &str, path: &str, mode: u32) -> Result<()> {
        if mode > 0o7777 {
            return Err(AppError::invalid("permissions are out of range"));
        }
        let session = self.session(session_id)?;
        match &session.remote {
            Remote::Sftp { sftp, .. } => {
                let attrs = FileAttributes { permissions: Some(mode), ..FileAttributes::empty() };
                sftp.set_metadata(path, attrs).await.map_err(sftp_error)
            }
            Remote::S3(_) => Err(AppError::new("remote_unsupported", "buckets have no file permissions")),
            Remote::Ftp { login, browser } => {
                let (login, browser, path) = (login.clone(), browser.clone(), path.to_string());
                blocking(move || {
                    with_ftp(&login, &browser, |conn, _| {
                        conn.site(format!("CHMOD {mode:o} {path}")).map(|_| ()).map_err(ftp_error)
                    })
                })
                .await
            }
        }
    }

    /// Start copying `items` between this computer and the host; progress and the outcome go to
    /// `sink`. Returns the transfer id, to cancel it.
    pub fn transfer(&self, session_id: &str, owner: &str, direction: Direction, items: Vec<TransferItem>, sink: TransferSink) -> Result<String> {
        let session = self.session(session_id)?;
        if items.is_empty() {
            return Err(AppError::invalid("nothing to transfer"));
        }
        let id = format!("t{}", random_hex(6));
        let cancel = Arc::new(AtomicBool::new(false));
        self.transfers.lock().unwrap().insert(id.clone(), Transfer { owner: owner.to_string(), cancel: cancel.clone() });
        let job = Job { direction, items, cancel, sink: sink.clone() };
        let transfers = self.transfers.clone();
        let transfer_id = id.clone();
        let runtime = session.runtime.clone();
        runtime.spawn(async move {
            let outcome = match &session.remote {
                Remote::Sftp { sftp, .. } => job.run_sftp(sftp).await,
                Remote::S3(client) => job.run_s3(client).await,
                Remote::Ftp { login, .. } => {
                    let login = login.clone();
                    let job = job.clone();
                    blocking(move || job.run_ftp(&login)).await
                }
            };
            transfers.lock().unwrap().remove(&transfer_id);
            sink(match outcome {
                Ok(()) => TransferEvent::Done,
                Err(err) if err.code == "transfer_cancelled" => TransferEvent::Cancelled,
                Err(error) => TransferEvent::Failed { error },
            });
        });
        Ok(id)
    }

    /// Stop a transfer; the file being copied is removed. Stopping one that ended is no error.
    pub fn cancel(&self, transfer_id: &str) {
        if let Some(transfer) = self.transfers.lock().unwrap().get(transfer_id) {
            transfer.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// End a session; its running transfers stop.
    pub fn close(&self, session_id: &str) {
        let session = self.sessions.lock().unwrap().remove(session_id);
        if let Some(session) = session {
            self.cancel_owned_by(&session.owner);
            end(session);
        }
    }

    fn cancel_owned_by(&self, owner: &str) {
        for transfer in self.transfers.lock().unwrap().values().filter(|transfer| transfer.owner == owner) {
            transfer.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// End every session and transfer of `owner` (a file window that went away).
    pub fn close_owned_by(&self, owner: &str) {
        self.cancel_owned_by(owner);
        let ended: Vec<_> = {
            let mut sessions = self.sessions.lock().unwrap();
            let ids: Vec<_> = sessions.iter().filter(|(_, session)| session.owner == owner).map(|(id, _)| id.clone()).collect();
            ids.into_iter().filter_map(|id| sessions.remove(&id)).collect()
        };
        ended.into_iter().for_each(end);
    }

    /// End everything (the app is quitting).
    pub fn close_all(&self) {
        for transfer in self.transfers.lock().unwrap().values() {
            transfer.cancel.store(true, Ordering::Relaxed);
        }
        let ended: Vec<_> = self.sessions.lock().unwrap().drain().map(|(_, session)| session).collect();
        ended.into_iter().for_each(end);
    }

    /// Transfers still running.
    pub fn transfer_count(&self) -> usize {
        self.transfers.lock().unwrap().len()
    }
}

/// Say goodbye to the server, in the background.
fn end(session: Arc<FileSession>) {
    match &session.remote {
        Remote::Sftp { sftp, ssh } => {
            let (sftp, ssh) = (sftp.clone(), ssh.clone());
            session.runtime.spawn(async move {
                let _ = sftp.close().await;
                let _ = ssh.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            });
        }
        Remote::S3(_) => {}
        Remote::Ftp { browser, .. } => {
            let browser = browser.clone();
            std::thread::spawn(move || {
                if let Some(mut conn) = browser.lock().unwrap().conn.take() {
                    let _ = conn.quit();
                }
            });
        }
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|err| AppError::new("internal", err.to_string()))?
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
}

// ---------- Remote paths ----------

/// `/a/b` + `c` -> `/a/b/c`.
pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The folder above a remote path, or none at the top (`/`).
pub fn remote_parent(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".to_string()),
        Some(slash) => Some(trimmed[..slash].to_string()),
        None => None,
    }
}

// ---------- SFTP ----------

fn sftp_error(err: SftpError) -> AppError {
    match &err {
        SftpError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => AppError::new("remote_not_found", status.error_message.clone()),
            StatusCode::PermissionDenied => AppError::new("remote_denied", status.error_message.clone()),
            _ => AppError::new("remote_failed", err.to_string()),
        },
        SftpError::Timeout => AppError::new("remote_timeout", err.to_string()),
        _ => AppError::new("remote_failed", err.to_string()),
    }
}

fn unix_seconds(time: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    time.ok()?.duration_since(UNIX_EPOCH).ok().map(|duration| duration.as_secs() as i64)
}

async fn sftp_list(sftp: &SftpSession, path: &str) -> Result<Listing> {
    let path = sftp.canonicalize(path).await.map_err(sftp_error)?;
    let mut entries = Vec::new();
    for entry in sftp.read_dir(path.clone()).await.map_err(sftp_error)? {
        let mut metadata = entry.metadata();
        let full = remote_join(&path, &entry.file_name());
        let is_link = metadata.is_symlink();
        if is_link {
            // What the link points to decides whether it opens like a folder. A broken link
            // stays a file.
            if let Ok(target) = sftp.metadata(full.clone()).await {
                metadata = target;
            }
        }
        entries.push(Entry {
            name: entry.file_name(),
            path: full,
            is_dir: metadata.is_dir(),
            is_link,
            size: metadata.size.unwrap_or(0),
            modified: metadata.mtime.map(i64::from),
            permissions: metadata.permissions.map(|mode| mode & 0o7777),
        });
    }
    Ok(Listing { parent: remote_parent(&path), path, entries })
}

/// Delete a file, or a folder with all it holds (links are removed, never followed).
fn sftp_remove(sftp: &SftpSession, path: String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + '_>> {
    Box::pin(async move {
        let metadata = sftp.symlink_metadata(path.clone()).await.map_err(sftp_error)?;
        if metadata.is_dir() {
            for entry in sftp.read_dir(path.clone()).await.map_err(sftp_error)? {
                sftp_remove(sftp, remote_join(&path, &entry.file_name())).await?;
            }
            sftp.remove_dir(path).await.map_err(sftp_error)
        } else {
            sftp.remove_file(path).await.map_err(sftp_error)
        }
    })
}

// ---------- FTP ----------

fn ftp_error(err: FtpError) -> AppError {
    match err {
        FtpError::UnexpectedResponse(response) => {
            let text = String::from_utf8_lossy(&response.body).trim().to_string();
            let code = match response.status {
                Status::NotLoggedIn => "ftp_auth",
                Status::FileUnavailable | Status::BadFilename => "remote_not_found",
                Status::CommandNotImplemented | Status::NotImplemented | Status::NotImplementedParameter => "remote_unsupported",
                _ => "remote_failed",
            };
            AppError::new(code, text)
        }
        FtpError::ConnectionError(err) => AppError::new("ftp_connect", err.to_string()),
        FtpError::SecureError(text) => AppError::new("ftps_tls", text),
        other => AppError::new("remote_failed", other.to_string()),
    }
}

/// Whether the connection itself went away (worth one more try on a new one).
fn is_dropped(err: &AppError) -> bool {
    err.code == "ftp_connect"
}

impl FtpLogin {
    /// Connect, secure the connection for FTPS, log in, and switch to binary transfers.
    fn connect(&self) -> Result<RustlsFtpStream> {
        let address = (self.host.as_str(), self.port)
            .to_socket_addrs()
            .map_err(|err| AppError::new("ftp_connect", format!("{}: {err}", self.host)))?
            .next()
            .ok_or_else(|| AppError::new("ftp_connect", format!("{} has no address", self.host)))?;
        let mut conn = RustlsFtpStream::connect_timeout(address, FTP_TIMEOUT).map_err(ftp_error)?;
        // Servers behind NAT often announce a private address for passive transfers: use the
        // address the control connection reached instead.
        conn.set_passive_nat_workaround(true);
        let _ = conn.get_ref().set_read_timeout(Some(FTP_TIMEOUT));
        let _ = conn.get_ref().set_write_timeout(Some(FTP_TIMEOUT));
        if let Some(tls) = &self.tls {
            conn = conn.into_secure(RustlsConnector::from(tls.clone()), &self.host).map_err(ftp_error)?;
        }
        conn.login(self.username.as_str(), self.password.as_str()).map_err(|err| match ftp_error(err) {
            // Some servers refuse a wrong password with another code than 530.
            error if error.code == "remote_failed" => AppError::new("ftp_auth", error.detail),
            error => error,
        })?;
        conn.transfer_type(FtpFileType::Binary).map_err(ftp_error)?;
        Ok(conn)
    }
}

/// Run `op` on the browsing connection, connecting again (once) when the server dropped it.
fn with_ftp<T>(
    login: &FtpLogin,
    browser: &Mutex<FtpBrowser>,
    mut op: impl FnMut(&mut RustlsFtpStream, &mut Option<bool>) -> Result<T>,
) -> Result<T> {
    let mut browser = browser.lock().unwrap();
    let browser = &mut *browser;
    for attempt in 0..2 {
        if browser.conn.is_none() {
            browser.conn = Some(login.connect()?);
        }
        let conn = browser.conn.as_mut().expect("connected above");
        match op(conn, &mut browser.mlsd) {
            Err(err) if attempt == 0 && is_dropped(&err) => browser.conn = None,
            result => return result,
        }
    }
    unreachable!("the second attempt returns")
}

/// List a folder: `MLSD` where the server has it (exact sizes and times), `LIST` otherwise.
fn ftp_list(conn: &mut RustlsFtpStream, mlsd: &mut Option<bool>, path: &str) -> Result<Listing> {
    conn.cwd(path).map_err(ftp_error)?;
    let path = conn.pwd().map_err(ftp_error)?;
    let entries = ftp_entries(conn, mlsd, &path)?;
    Ok(Listing { parent: remote_parent(&path), path, entries })
}

fn ftp_entries(conn: &mut RustlsFtpStream, mlsd: &mut Option<bool>, path: &str) -> Result<Vec<Entry>> {
    let lines = if *mlsd != Some(false) {
        match conn.mlsd(Some(path)) {
            Ok(lines) => {
                *mlsd = Some(true);
                Some(lines)
            }
            Err(FtpError::UnexpectedResponse(response)) if mlsd.is_none() && response.status.code() >= 500 => {
                *mlsd = Some(false);
                None
            }
            Err(err) => return Err(ftp_error(err)),
        }
    } else {
        None
    };
    let (lines, machine) = match lines {
        Some(lines) => (lines, true),
        None => (conn.list(Some(path)).map_err(ftp_error)?, false),
    };
    let mut entries = Vec::new();
    for line in lines {
        let parsed = if machine {
            ListParser::parse_mlsd(&line)
        } else {
            ListParser::parse_posix(&line).or_else(|_| ListParser::parse_dos(&line))
        };
        // Lines that are no entry ("total 12", the folder itself) are skipped.
        let Ok(file) = parsed else { continue };
        let name = file.name().to_string();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let permissions = if machine { mlsd_mode(&line) } else { posix_mode(&line) };
        entries.push(Entry {
            path: remote_join(path, &name),
            name,
            is_dir: file.is_directory(),
            is_link: file.is_symlink(),
            size: file.size() as u64,
            modified: unix_seconds(Ok(file.modified())),
            permissions,
        });
    }
    Ok(entries)
}

/// The `UNIX.mode` fact of an `MLSD` line, when the server sends it.
fn mlsd_mode(line: &str) -> Option<u32> {
    let facts = line.split("; ").next()?;
    let value = facts.split(';').find_map(|fact| {
        let (key, value) = fact.split_once('=')?;
        key.eq_ignore_ascii_case("unix.mode").then_some(value)
    })?;
    u32::from_str_radix(value, 8).ok().filter(|mode| *mode <= 0o7777)
}

/// The permission bits of a `LIST` line like `drwxr-xr-x 2 user group ...`.
fn posix_mode(line: &str) -> Option<u32> {
    let flags = line.get(1..10)?;
    let mut mode = 0;
    for (index, flag) in flags.chars().enumerate() {
        let expected = ['r', 'w', 'x'][index % 3];
        let set = flag == expected || (expected == 'x' && matches!(flag, 's' | 't'));
        if !set && flag != '-' && !matches!(flag, 'S' | 'T') {
            return None;
        }
        if set {
            mode |= 1 << (8 - index);
        }
    }
    Some(mode)
}

fn ftp_remove(conn: &mut RustlsFtpStream, mlsd: &mut Option<bool>, path: &str) -> Result<()> {
    // Try it as a file first: most deletions are files, and a folder refuses `DELE`.
    if conn.rm(path).is_ok() {
        return Ok(());
    }
    for entry in ftp_entries(conn, mlsd, path)? {
        if entry.is_dir && !entry.is_link {
            ftp_remove(conn, mlsd, &entry.path)?;
        } else {
            conn.rm(&entry.path).map_err(ftp_error)?;
        }
    }
    conn.rmdir(path).map_err(ftp_error)
}

// ---------- FTPS certificates ----------

/// The certificate of an FTPS server is accepted when a public authority vouches for it, or
/// when its fingerprint is the one trusted before (or `trust_new`, for an unknown one).
#[derive(Debug)]
struct CertCheck {
    authorities: Arc<WebPkiServerVerifier>,
    provider: Arc<CryptoProvider>,
    expected: Option<String>,
    trust_new: bool,
    /// The fingerprint of a certificate that no authority vouched for.
    seen: Arc<Mutex<Option<String>>>,
}

fn fingerprint(cert: &CertificateDer<'_>) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, cert.as_ref());
    let hex: Vec<String> = digest.as_ref().iter().map(|byte| format!("{byte:02X}")).collect();
    format!("SHA256:{}", hex.join(":"))
}

impl ServerCertVerifier for CertCheck {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if self.authorities.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now).is_ok() {
            return Ok(ServerCertVerified::assertion());
        }
        let seen = fingerprint(end_entity);
        *self.seen.lock().unwrap() = Some(seen.clone());
        match &self.expected {
            Some(expected) if *expected == seen => Ok(ServerCertVerified::assertion()),
            None if self.trust_new => Ok(ServerCertVerified::assertion()),
            _ => Err(rustls::Error::General("the certificate is not trusted".into())),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn tls_config(expected: Option<String>, trust_new: bool, seen: Arc<Mutex<Option<String>>>) -> Arc<ClientConfig> {
    // Deprecated only for lacking post-quantum key exchange, which ring does not offer; FTP
    // servers rarely do either.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = Arc::new(RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() });
    let authorities = WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
        .build()
        .expect("the bundled authorities are valid");
    let check = CertCheck { authorities, provider: provider.clone(), expected, trust_new, seen };
    Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("ring supports the default TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(check))
            .with_no_client_auth(),
    )
}

/// A TLS failure caused by a certificate no one vouches for becomes the same question an
/// unknown or changed SSH server key asks.
fn cert_problem(err: AppError, seen: &Mutex<Option<String>>, known: bool) -> AppError {
    match (err.code.as_str(), seen.lock().unwrap().clone()) {
        ("ftps_tls" | "ftp_connect", Some(fingerprint)) if err.detail.contains("not trusted") => {
            AppError::new(if known { "hostkey_changed" } else { "hostkey_unknown" }, fingerprint)
        }
        _ => err,
    }
}

// ---------- Transfers ----------

/// One file to copy, found while planning.
struct FilePlan {
    source: String,
    target: String,
    size: u64,
}

/// Everything a transfer will do: folders to create (parents first), then files.
#[derive(Default)]
struct Plan {
    dirs: Vec<String>,
    files: Vec<FilePlan>,
}

#[derive(Clone)]
struct Job {
    direction: Direction,
    items: Vec<TransferItem>,
    cancel: Arc<AtomicBool>,
    sink: TransferSink,
}

/// Counts bytes and reports them now and then.
struct Meter<'a> {
    sink: &'a TransferSink,
    cancel: &'a AtomicBool,
    bytes_done: u64,
    bytes_total: u64,
    files_done: u32,
    files_total: u32,
    current: String,
    last: Instant,
}

impl Meter<'_> {
    fn report(&mut self, force: bool) {
        if force || self.last.elapsed() >= PROGRESS_EVERY {
            self.last = Instant::now();
            (self.sink)(TransferEvent::Progress {
                bytes_done: self.bytes_done,
                bytes_total: self.bytes_total,
                files_done: self.files_done,
                files_total: self.files_total,
                current: self.current.clone(),
            });
        }
    }

    fn start_file(&mut self, name: &str) -> Result<()> {
        self.current = name.to_string();
        self.report(true);
        self.check()
    }

    fn add(&mut self, bytes: usize) -> Result<()> {
        self.bytes_done += bytes as u64;
        self.report(false);
        self.check()
    }

    fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(AppError::new("transfer_cancelled", "the transfer was cancelled"))
        } else {
            Ok(())
        }
    }
}

fn local_error(context: &str, path: &str, err: std::io::Error) -> AppError {
    let code = match err.kind() {
        std::io::ErrorKind::NotFound => "local_not_found",
        std::io::ErrorKind::PermissionDenied => "local_denied",
        _ => "io",
    };
    AppError::new(code, format!("{context} {path}: {err}"))
}

/// Every file and folder under a local path, with their copies' paths under `target`.
fn plan_local(source: &Path, target: &str, plan: &mut Plan) -> Result<()> {
    let shown = source.display().to_string();
    let metadata = fs::metadata(source).map_err(|err| local_error("reading", &shown, err))?;
    if metadata.is_dir() {
        plan.dirs.push(target.to_string());
        let mut children: Vec<_> = fs::read_dir(source)
            .map_err(|err| local_error("reading", &shown, err))?
            .filter_map(|entry| entry.ok())
            .collect();
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let name = child.file_name().to_string_lossy().into_owned();
            plan_local(&child.path(), &remote_join(target, &name), plan)?;
        }
    } else {
        plan.files.push(FilePlan { source: shown, target: target.to_string(), size: metadata.len() });
    }
    Ok(())
}

fn local_target(dir: &str, name: &str) -> String {
    Path::new(dir).join(name).display().to_string()
}

impl Job {
    fn meter(&self, plan: &Plan) -> Meter<'_> {
        Meter {
            sink: &self.sink,
            cancel: &self.cancel,
            bytes_done: 0,
            bytes_total: plan.files.iter().map(|file| file.size).sum(),
            files_done: 0,
            files_total: plan.files.len() as u32,
            current: String::new(),
            last: Instant::now(),
        }
    }

    async fn run_sftp(&self, sftp: &SftpSession) -> Result<()> {
        let mut plan = Plan::default();
        for item in &self.items {
            match self.direction {
                Direction::Upload => plan_local(Path::new(&item.source), &item.target, &mut plan)?,
                Direction::Download => sftp_plan(sftp, item.source.clone(), item.target.clone(), &mut plan).await?,
            }
        }
        let mut meter = self.meter(&plan);
        for dir in &plan.dirs {
            meter.check()?;
            match self.direction {
                Direction::Upload => {
                    if !sftp.try_exists(dir.clone()).await.unwrap_or(false) {
                        sftp.create_dir(dir.clone()).await.map_err(sftp_error)?;
                    }
                }
                Direction::Download => fs::create_dir_all(dir).map_err(|err| local_error("creating", dir, err))?,
            }
        }
        let mut buffer = vec![0u8; CHUNK];
        for file in &plan.files {
            meter.start_file(&file.source)?;
            let copied = match self.direction {
                Direction::Upload => sftp_upload(sftp, file, &mut buffer, &mut meter).await,
                Direction::Download => sftp_download(sftp, file, &mut buffer, &mut meter).await,
            };
            if let Err(err) = copied {
                // Leave no half-copied file behind.
                match self.direction {
                    Direction::Upload => {
                        let _ = sftp.remove_file(file.target.clone()).await;
                    }
                    Direction::Download => {
                        let _ = fs::remove_file(&file.target);
                    }
                }
                return Err(err);
            }
            meter.files_done += 1;
        }
        meter.report(true);
        Ok(())
    }

    async fn run_s3(&self, client: &S3Client) -> Result<()> {
        let mut plan = Plan::default();
        for item in &self.items {
            match self.direction {
                Direction::Upload => plan_local(Path::new(&item.source), &item.target, &mut plan)?,
                Direction::Download => s3_plan(client, item, &mut plan).await?,
            }
        }
        let mut meter = self.meter(&plan);
        for dir in &plan.dirs {
            meter.check()?;
            match self.direction {
                // Folders with files in them exist by themselves; only an empty one needs a marker.
                Direction::Upload if !plan.files.iter().any(|file| file.target.starts_with(&remote_join(dir, ""))) => client.mkdir(dir).await?,
                Direction::Upload => {}
                Direction::Download => fs::create_dir_all(dir).map_err(|err| local_error("creating", dir, err))?,
            }
        }
        for file in &plan.files {
            meter.start_file(&file.source)?;
            let mut on_bytes = |bytes| meter.add(bytes);
            match self.direction {
                // An upload that fails leaves nothing behind in the bucket.
                Direction::Upload => client.upload(Path::new(&file.source), &file.target, &mut on_bytes).await?,
                Direction::Download => {
                    if let Err(err) = client.download(&file.source, Path::new(&file.target), &mut on_bytes).await {
                        let _ = fs::remove_file(&file.target);
                        return Err(err);
                    }
                }
            }
            meter.files_done += 1;
        }
        meter.report(true);
        Ok(())
    }

    fn run_ftp(&self, login: &FtpLogin) -> Result<()> {
        // A connection of its own, so browsing goes on meanwhile.
        let mut conn = login.connect()?;
        let mut mlsd = None;
        let mut plan = Plan::default();
        for item in &self.items {
            match self.direction {
                Direction::Upload => plan_local(Path::new(&item.source), &item.target, &mut plan)?,
                Direction::Download => ftp_plan(&mut conn, &mut mlsd, &item.source, &item.target, &mut plan)?,
            }
        }
        let mut meter = self.meter(&plan);
        for dir in &plan.dirs {
            meter.check()?;
            match self.direction {
                // Refused when it exists already, which is fine; a real problem shows at the files.
                Direction::Upload => {
                    let _ = conn.mkdir(dir);
                }
                Direction::Download => fs::create_dir_all(dir).map_err(|err| local_error("creating", dir, err))?,
            }
        }
        let mut buffer = vec![0u8; CHUNK];
        for file in &plan.files {
            meter.start_file(&file.source)?;
            let copied = match self.direction {
                Direction::Upload => ftp_upload(&mut conn, file, &mut buffer, &mut meter),
                Direction::Download => ftp_download(&mut conn, file, &mut buffer, &mut meter),
            };
            if let Err(err) = copied {
                // The data connection may be half-way: start a clean one to tidy up.
                if let Ok(mut fresh) = login.connect() {
                    if self.direction == Direction::Upload {
                        let _ = fresh.rm(&file.target);
                    }
                    let _ = fresh.quit();
                }
                if self.direction == Direction::Download {
                    let _ = fs::remove_file(&file.target);
                }
                return Err(err);
            }
            meter.files_done += 1;
        }
        let _ = conn.quit();
        meter.report(true);
        Ok(())
    }
}

async fn s3_plan(client: &S3Client, item: &TransferItem, plan: &mut Plan) -> Result<()> {
    if let Some(size) = client.size(&item.source).await? {
        plan.files.push(FilePlan { source: item.source.clone(), target: item.target.clone(), size });
        return Ok(());
    }
    plan.dirs.push(item.target.clone());
    for found in client.walk(&item.source).await? {
        // Keys may hold anything; never let one write outside the chosen folder.
        if found.relative.split('/').any(|part| matches!(part, "" | "." | "..")) {
            continue;
        }
        let target = found.relative.split('/').fold(item.target.clone(), |dir, name| local_target(&dir, name));
        if found.is_dir {
            plan.dirs.push(target);
            continue;
        }
        if let Some(parent) = Path::new(&target).parent().map(|parent| parent.display().to_string()) {
            if !plan.dirs.contains(&parent) {
                plan.dirs.push(parent);
            }
        }
        plan.files.push(FilePlan { source: remote_join(&item.source, &found.relative), target, size: found.size });
    }
    Ok(())
}

/// Every file and folder under a remote path, with their copies' paths on this computer.
fn sftp_plan<'a>(
    sftp: &'a SftpSession,
    source: String,
    target: String,
    plan: &'a mut Plan,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
    Box::pin(async move {
        let metadata = sftp.metadata(source.clone()).await.map_err(sftp_error)?;
        if metadata.is_dir() {
            plan.dirs.push(target.clone());
            let mut children: Vec<_> = sftp.read_dir(source.clone()).await.map_err(sftp_error)?.map(|entry| entry.file_name()).collect();
            children.sort();
            for name in children {
                sftp_plan(sftp, remote_join(&source, &name), local_target(&target, &name), plan).await?;
            }
        } else {
            plan.files.push(FilePlan { source, target, size: metadata.size.unwrap_or(0) });
        }
        Ok(())
    })
}

async fn sftp_upload(sftp: &SftpSession, file: &FilePlan, buffer: &mut [u8], meter: &mut Meter<'_>) -> Result<()> {
    let mut local = tokio::fs::File::open(&file.source).await.map_err(|err| local_error("opening", &file.source, err))?;
    let mut remote = sftp.create(file.target.clone()).await.map_err(sftp_error)?;
    loop {
        let read = local.read(buffer).await.map_err(|err| local_error("reading", &file.source, err))?;
        if read == 0 {
            break;
        }
        remote.write_all(&buffer[..read]).await.map_err(|err| AppError::new("remote_failed", err.to_string()))?;
        meter.add(read)?;
    }
    remote.shutdown().await.map_err(|err| AppError::new("remote_failed", err.to_string()))?;
    Ok(())
}

async fn sftp_download(sftp: &SftpSession, file: &FilePlan, buffer: &mut [u8], meter: &mut Meter<'_>) -> Result<()> {
    let mut remote = sftp.open(file.source.clone()).await.map_err(sftp_error)?;
    let mut local = tokio::fs::File::create(&file.target).await.map_err(|err| local_error("creating", &file.target, err))?;
    loop {
        let read = remote.read(buffer).await.map_err(|err| AppError::new("remote_failed", err.to_string()))?;
        if read == 0 {
            break;
        }
        local.write_all(&buffer[..read]).await.map_err(|err| local_error("writing", &file.target, err))?;
        meter.add(read)?;
    }
    local.flush().await.map_err(|err| local_error("writing", &file.target, err))?;
    Ok(())
}

fn ftp_plan(conn: &mut RustlsFtpStream, mlsd: &mut Option<bool>, source: &str, target: &str, plan: &mut Plan) -> Result<()> {
    // A folder is one the server lets us enter.
    if conn.cwd(source).is_ok() {
        plan.dirs.push(target.to_string());
        for entry in ftp_entries(conn, mlsd, source)? {
            ftp_plan(conn, mlsd, &entry.path, &local_target(target, &entry.name), plan)?;
        }
    } else {
        let size = conn.size(source).map(|size| size as u64).unwrap_or(0);
        plan.files.push(FilePlan { source: source.to_string(), target: target.to_string(), size });
    }
    Ok(())
}

fn ftp_upload(conn: &mut RustlsFtpStream, file: &FilePlan, buffer: &mut [u8], meter: &mut Meter<'_>) -> Result<()> {
    let mut local = fs::File::open(&file.source).map_err(|err| local_error("opening", &file.source, err))?;
    let mut remote = conn.put_with_stream(&file.target).map_err(ftp_error)?;
    loop {
        let read = local.read(buffer).map_err(|err| local_error("reading", &file.source, err))?;
        if read == 0 {
            break;
        }
        remote.write_all(&buffer[..read]).map_err(|err| AppError::new("ftp_connect", err.to_string()))?;
        meter.add(read)?;
    }
    remote.finish().map_err(ftp_error)
}

fn ftp_download(conn: &mut RustlsFtpStream, file: &FilePlan, buffer: &mut [u8], meter: &mut Meter<'_>) -> Result<()> {
    let mut remote = conn.retr_as_stream(&file.source).map_err(ftp_error)?;
    let mut local = fs::File::create(&file.target).map_err(|err| local_error("creating", &file.target, err))?;
    loop {
        let read = remote.read(buffer).map_err(|err| AppError::new("ftp_connect", err.to_string()))?;
        if read == 0 {
            break;
        }
        local.write_all(&buffer[..read]).map_err(|err| local_error("writing", &file.target, err))?;
        meter.add(read)?;
    }
    remote.finish().map_err(ftp_error)
}

// ---------- This computer ----------

/// Where a local browser starts: the user's home folder.
pub fn local_home() -> Result<String> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|home| PathBuf::from(home).display().to_string())
        .ok_or_else(|| AppError::new("io", "there is no home folder"))
}

/// The content of a local folder, folders first, then by name. On Windows, an empty path lists
/// the drives.
pub fn local_list(path: &str) -> Result<Listing> {
    if cfg!(windows) && path.is_empty() {
        let entries = ('A'..='Z')
            .map(|letter| format!("{letter}:\\"))
            .filter(|root| Path::new(root).exists())
            .map(|root| Entry {
                name: root.trim_end_matches('\\').to_string(),
                path: root,
                is_dir: true,
                is_link: false,
                size: 0,
                modified: None,
                permissions: None,
            })
            .collect();
        return Ok(Listing { path: String::new(), parent: None, entries });
    }
    let dir = fs::canonicalize(path).map_err(|err| local_error("opening", path, err))?;
    let dir = strip_verbatim(dir);
    let mut entries = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|err| local_error("reading", path, err))? {
        let Ok(entry) = entry else { continue };
        let full = entry.path();
        let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        // Follow links to show what they point to; a broken link shows as an empty file.
        let metadata = fs::metadata(&full).or_else(|_| fs::symlink_metadata(&full));
        let Ok(metadata) = metadata else { continue };
        entries.push(Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: full.display().to_string(),
            is_dir: metadata.is_dir(),
            is_link,
            size: if metadata.is_dir() { 0 } else { metadata.len() },
            modified: unix_seconds(metadata.modified()),
            permissions: permissions_of(&metadata),
        });
    }
    sort_entries(&mut entries);
    let parent = match dir.parent() {
        Some(parent) => Some(parent.display().to_string()),
        // At the top of a Windows drive, go up to the list of drives.
        None if cfg!(windows) => Some(String::new()),
        None => None,
    };
    Ok(Listing { path: dir.display().to_string(), parent, entries })
}

/// Windows canonical paths start with `\\?\`, which nobody wants to read.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path,
    }
}

#[cfg(unix)]
fn permissions_of(metadata: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(metadata.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn permissions_of(_metadata: &fs::Metadata) -> Option<u32> {
    None
}

/// A new name or folder must be one name, not a path.
pub fn validate_file_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.chars().any(|c| c.is_control() || c == '/' || (cfg!(windows) && matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')));
    if bad {
        return Err(AppError::new("file_name_invalid", name.to_string()));
    }
    Ok(())
}

pub fn local_mkdir(dir: &str, name: &str) -> Result<()> {
    validate_file_name(name)?;
    let path = local_target(dir, name);
    fs::create_dir(&path).map_err(|err| local_error("creating", &path, err))
}

/// Rename `path` to `name` in the same folder.
pub fn local_rename(path: &str, name: &str) -> Result<()> {
    validate_file_name(name)?;
    let from = Path::new(path);
    let to = from.with_file_name(name);
    if to.exists() {
        return Err(AppError::new("file_exists", to.display().to_string()));
    }
    fs::rename(from, &to).map_err(|err| local_error("renaming", path, err))
}

/// Delete files, and folders with everything in them (links are removed, never followed).
pub fn local_remove(paths: &[String]) -> Result<()> {
    for path in paths {
        let metadata = fs::symlink_metadata(path).map_err(|err| local_error("reading", path, err))?;
        let removed = if metadata.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
        removed.map_err(|err| local_error("deleting", path, err))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths() {
        assert_eq!(remote_join("/", "etc"), "/etc");
        assert_eq!(remote_join("/home/u", "a b"), "/home/u/a b");
        assert_eq!(remote_parent("/home/u"), Some("/home".into()));
        assert_eq!(remote_parent("/home"), Some("/".into()));
        assert_eq!(remote_parent("/home/u/"), Some("/home".into()));
        assert_eq!(remote_parent("/"), None);
    }

    #[test]
    fn list_permissions() {
        assert_eq!(posix_mode("drwxr-xr-x 2 u g 4096 Jan 1 00:00 dir"), Some(0o755));
        assert_eq!(posix_mode("-rw-r----- 1 u g 1 Jan 1 00:00 f"), Some(0o640));
        assert_eq!(posix_mode("-rwsr-xr-t 1 u g 1 Jan 1 00:00 f"), Some(0o755));
        assert_eq!(posix_mode("01-01-26  10:00AM <DIR> dos"), None);
        assert_eq!(mlsd_mode("type=file;size=1;UNIX.mode=0644; a b.txt"), Some(0o644));
        assert_eq!(mlsd_mode("type=file;size=1; unix.mode=0644"), None, "that is the name");
    }

    #[test]
    fn names_are_single_names() {
        for ok in ["notes.txt", "Foto 2026", ".hidden"] {
            assert!(validate_file_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "a\nb"] {
            assert!(validate_file_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn local_folders() {
        let dir = std::env::temp_dir().join(format!("awan-files-{}", random_hex(6)));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("b.txt"), "hello").unwrap();
        fs::write(dir.join("A.txt"), "").unwrap();
        let root = dir.display().to_string();

        let listing = local_list(&root).unwrap();
        let names: Vec<_> = listing.entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["sub", "A.txt", "b.txt"], "folders first, then by name");
        assert_eq!(listing.entries[2].size, 5);
        assert!(listing.parent.is_some());

        local_mkdir(&root, "baru").unwrap();
        assert_eq!(local_mkdir(&root, "a/b").unwrap_err().code, "file_name_invalid");
        local_rename(&dir.join("b.txt").display().to_string(), "c.txt").unwrap();
        assert!(dir.join("c.txt").exists());
        assert_eq!(local_rename(&dir.join("c.txt").display().to_string(), "A.txt").unwrap_err().code, "file_exists");

        let mut plan = Plan::default();
        plan_local(&dir, "/remote/x", &mut plan).unwrap();
        assert_eq!(plan.dirs, ["/remote/x", "/remote/x/baru", "/remote/x/sub"]);
        let files: Vec<_> = plan.files.iter().map(|file| file.target.as_str()).collect();
        assert_eq!(files, ["/remote/x/A.txt", "/remote/x/c.txt"]);

        local_remove(std::slice::from_ref(&root)).unwrap();
        assert!(!dir.exists());
    }

    /// A small SFTP server over a local folder (paths are relative to it), so the SFTP code can
    /// be tested without an SSH server.
    mod server {
        use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode, Version};
        use std::collections::HashMap;
        use std::io::{Read, Seek, SeekFrom, Write};
        use std::path::PathBuf;

        enum Open {
            File(std::fs::File),
            Dir(Option<Vec<File>>),
        }

        pub struct Folder {
            pub root: PathBuf,
            open: HashMap<String, Open>,
            next: u32,
        }

        impl Folder {
            pub fn new(root: PathBuf) -> Self {
                Self { root, open: HashMap::new(), next: 0 }
            }

            fn local(&self, path: &str) -> PathBuf {
                self.root.join(path.trim_start_matches('/'))
            }

            fn handle(&mut self, id: u32, open: Open) -> Handle {
                self.next += 1;
                let handle = format!("h{}", self.next);
                self.open.insert(handle.clone(), open);
                Handle { id, handle: handle.into() }
            }
        }

        fn ok(id: u32) -> Status {
            Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
        }

        fn code(err: std::io::Error) -> StatusCode {
            match err.kind() {
                std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
                std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
                _ => StatusCode::Failure,
            }
        }

        impl russh_sftp::server::Handler for Folder {
            type Error = StatusCode;

            fn unimplemented(&self) -> Self::Error {
                StatusCode::OpUnsupported
            }

            async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, Self::Error> {
                Ok(Version::new())
            }

            async fn open(&mut self, id: u32, filename: String, flags: OpenFlags, _: FileAttributes) -> Result<Handle, Self::Error> {
                let file = std::fs::OpenOptions::new()
                    .read(flags.contains(OpenFlags::READ))
                    .write(flags.contains(OpenFlags::WRITE))
                    .create(flags.contains(OpenFlags::CREATE))
                    .truncate(flags.contains(OpenFlags::TRUNCATE))
                    .open(self.local(&filename))
                    .map_err(code)?;
                Ok(self.handle(id, Open::File(file)))
            }

            async fn close(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<Status, Self::Error> {
                self.open.remove(&String::from_utf8_lossy(handle.as_ref()).into_owned());
                Ok(ok(id))
            }

            async fn read(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
                let Some(Open::File(file)) = self.open.get_mut(&String::from_utf8_lossy(handle.as_ref()).into_owned()) else {
                    return Err(StatusCode::Failure);
                };
                file.seek(SeekFrom::Start(offset)).map_err(code)?;
                let mut data = vec![0; len as usize];
                let read = file.read(&mut data).map_err(code)?;
                if read == 0 {
                    return Err(StatusCode::Eof);
                }
                data.truncate(read);
                Ok(Data { id, data })
            }

            async fn write(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, Self::Error> {
                let Some(Open::File(file)) = self.open.get_mut(&String::from_utf8_lossy(handle.as_ref()).into_owned()) else {
                    return Err(StatusCode::Failure);
                };
                file.seek(SeekFrom::Start(offset)).map_err(code)?;
                file.write_all(&data).map_err(code)?;
                Ok(ok(id))
            }

            async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
                let mut files = Vec::new();
                for entry in std::fs::read_dir(self.local(&path)).map_err(code)? {
                    let entry = entry.map_err(code)?;
                    let metadata = std::fs::symlink_metadata(entry.path()).map_err(code)?;
                    files.push(File::new(entry.file_name().to_string_lossy().into_owned(), FileAttributes::from(&metadata)));
                }
                Ok(self.handle(id, Open::Dir(Some(files))))
            }

            async fn readdir(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<Name, Self::Error> {
                match self.open.get_mut(&String::from_utf8_lossy(handle.as_ref()).into_owned()) {
                    Some(Open::Dir(files)) => match files.take() {
                        Some(files) => Ok(Name { id, files }),
                        None => Err(StatusCode::Eof),
                    },
                    _ => Err(StatusCode::Failure),
                }
            }

            async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
                let path = if path == "." || path.is_empty() { "/".to_string() } else { path };
                let local = std::fs::canonicalize(self.local(&path)).map_err(code)?;
                let root = std::fs::canonicalize(&self.root).map_err(code)?;
                let inside = local.strip_prefix(&root).map_err(|_| StatusCode::PermissionDenied)?;
                let path = format!("/{}", inside.display());
                Ok(Name { id, files: vec![File::dummy(path)] })
            }

            async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
                let metadata = std::fs::metadata(self.local(&path)).map_err(code)?;
                Ok(Attrs { id, attrs: FileAttributes::from(&metadata) })
            }

            async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
                let metadata = std::fs::symlink_metadata(self.local(&path)).map_err(code)?;
                Ok(Attrs { id, attrs: FileAttributes::from(&metadata) })
            }

            async fn setstat(&mut self, id: u32, path: String, attrs: FileAttributes) -> Result<Status, Self::Error> {
                #[cfg(unix)]
                if let Some(mode) = attrs.permissions {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(self.local(&path), std::fs::Permissions::from_mode(mode)).map_err(code)?;
                }
                let _ = (&path, &attrs);
                Ok(ok(id))
            }

            async fn mkdir(&mut self, id: u32, path: String, _: FileAttributes) -> Result<Status, Self::Error> {
                std::fs::create_dir(self.local(&path)).map_err(code)?;
                Ok(ok(id))
            }

            async fn rmdir(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
                std::fs::remove_dir(self.local(&path)).map_err(code)?;
                Ok(ok(id))
            }

            async fn remove(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
                std::fs::remove_file(self.local(&path)).map_err(code)?;
                Ok(ok(id))
            }

            async fn rename(&mut self, id: u32, from: String, to: String) -> Result<Status, Self::Error> {
                std::fs::rename(self.local(&from), self.local(&to)).map_err(code)?;
                Ok(ok(id))
            }
        }
    }

    /// Everything a transfer reported.
    fn recorder() -> (TransferSink, Arc<Mutex<Vec<TransferEvent>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        (Arc::new(move |event| seen.lock().unwrap().push(event)), events)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sftp_browsing_and_transfers() {
        let base = std::env::temp_dir().join(format!("awan-sftp-{}", random_hex(6)));
        let remote_root = base.join("server");
        let local_root = base.join("local");
        fs::create_dir_all(remote_root.join("docs/deep")).unwrap();
        fs::create_dir_all(&local_root).unwrap();
        fs::write(remote_root.join("docs/a.txt"), "alpha").unwrap();
        fs::write(remote_root.join("docs/deep/b.bin"), vec![7u8; 600_000]).unwrap();
        fs::write(remote_root.join("Readme.md"), "hi").unwrap();

        let (client, server) = tokio::io::duplex(1 << 20);
        russh_sftp::server::run(server, server::Folder::new(remote_root.clone())).await;
        let sftp = SftpSession::new(client).await.unwrap();

        // Listing: canonical path, parent, folders first.
        assert_eq!(sftp.canonicalize(".").await.unwrap(), "/");
        let mut listing = sftp_list(&sftp, "/").await.unwrap();
        sort_entries(&mut listing.entries);
        let names: Vec<_> = listing.entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["docs", "Readme.md"]);
        assert_eq!(listing.parent, None);
        assert_eq!(listing.entries[1].path, "/Readme.md");
        assert_eq!(listing.entries[1].size, 2);
        let docs = sftp_list(&sftp, "/docs/deep/..").await.unwrap();
        assert_eq!(docs.path, "/docs");
        assert_eq!(docs.parent.as_deref(), Some("/"));

        // Download a folder with a nested one: same tree, same bytes, progress up to the total.
        let (sink, events) = recorder();
        let job = Job {
            direction: Direction::Download,
            items: vec![TransferItem { source: "/docs".into(), target: local_root.join("docs").display().to_string() }],
            cancel: Arc::default(),
            sink,
        };
        job.run_sftp(&sftp).await.unwrap();
        assert_eq!(fs::read_to_string(local_root.join("docs/a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read(local_root.join("docs/deep/b.bin")).unwrap(), vec![7u8; 600_000]);
        let last = events.lock().unwrap().last().cloned().unwrap();
        assert!(
            matches!(last, TransferEvent::Progress { bytes_done: 600_005, bytes_total: 600_005, files_done: 2, files_total: 2, .. }),
            "{last:?}"
        );

        // Upload it back under another name, into a folder that exists already.
        sftp.create_dir("/copy").await.unwrap();
        let (sink, _) = recorder();
        let job = Job {
            direction: Direction::Upload,
            items: vec![TransferItem { source: local_root.join("docs").display().to_string(), target: "/copy".into() }],
            cancel: Arc::default(),
            sink,
        };
        job.run_sftp(&sftp).await.unwrap();
        assert_eq!(fs::read(remote_root.join("copy/deep/b.bin")).unwrap(), vec![7u8; 600_000]);
        assert_eq!(fs::read_to_string(remote_root.join("copy/a.txt")).unwrap(), "alpha");

        // A cancelled transfer stops and leaves no partial file.
        let (sink, _) = recorder();
        let job = Job {
            direction: Direction::Download,
            items: vec![TransferItem { source: "/copy/deep/b.bin".into(), target: local_root.join("partial.bin").display().to_string() }],
            cancel: Arc::new(AtomicBool::new(true)),
            sink,
        };
        assert_eq!(job.run_sftp(&sftp).await.unwrap_err().code, "transfer_cancelled");
        assert!(!local_root.join("partial.bin").exists());

        // Rename, change permissions, delete a folder with everything in it.
        sftp.rename("/Readme.md", "/README.md").await.unwrap();
        assert!(remote_root.join("README.md").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let attrs = FileAttributes { permissions: Some(0o600), ..FileAttributes::empty() };
            sftp.set_metadata("/README.md", attrs).await.unwrap();
            let mode = fs::metadata(remote_root.join("README.md")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        sftp_remove(&sftp, "/copy".into()).await.unwrap();
        assert!(!remote_root.join("copy").exists());
        assert_eq!(sftp_list(&sftp, "/nope").await.unwrap_err().code, "remote_not_found");

        fs::remove_dir_all(base).unwrap();
    }
}
