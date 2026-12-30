//! Saved hosts and the remote terminal sessions opened to them.
//!
//! Most hosts are SSH servers: they open terminals here and file browsers over SFTP (see
//! `files.rs`). A host kept by the app may also be an FTP or FTPS server, which only opens a file
//! browser. Everything below about `~/.ssh/config`, keys and server keys is about SSH hosts.
//!
//! Hosts come from two places. Most live in the user's `~/.ssh/config`, the same file the `ssh`
//! command reads, and the app reads and changes them there (see `ssh_config.rs`); their id is
//! `c:<alias>`. Hosts kept by the app only live in `ssh_hosts.json`; their id is `h<hex>`.
//!
//! A host's password, or the passphrase of its private key, lives in the OS keyring under
//! `ssh-<host id>` (see `secrets.rs`). `~/.ssh/config` cannot say that a host logs in with a
//! password, so the app keeps that fact for those hosts in `ssh_config_hosts.json`. A private key
//! is never copied: the host keeps the path of the key file and the file is read at each
//! connection.
//!
//! Server keys are trusted on first use: the SHA-256 fingerprint seen at the first connection is
//! kept in `ssh_known_hosts.json`, and a later connection that presents another key is refused.
//!
//! Sessions run on the async runtime of the caller (the app's Tokio runtime). Each one is a task
//! that owns its SSH channel; input, resizes and the request to close reach it over a queue, and
//! output leaves it through the sink given when it was opened.

use crate::error::{AppError, Result};
use crate::net::remote::Remote;
use crate::net::share::SharedHost;
use crate::random_hex;
use crate::secrets::SecretStore;
use crate::storage::{FileStorage, Storage};
use crate::ssh_config::{self, BlockValues, ConfigEditor, SshConfig};
use crate::terminal::{TermEvent, TermSink};
use russh::client;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

/// How long to wait for the server to answer and the login to finish.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// How the app logs in to a host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
pub enum SshAuth {
    /// The password is in the keyring.
    Password,
    /// A private key file (PEM or OpenSSH format). Its passphrase, if any, is in the keyring.
    #[serde(rename_all = "camelCase")]
    Key { key_path: String },
}

/// What a host speaks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Protocol {
    /// Terminals over SSH, files over SFTP.
    #[default]
    Ssh,
    /// Files over plain FTP: the password and the files cross the network unencrypted.
    Ftp,
    /// Files over FTP secured with TLS (explicit, `AUTH TLS`).
    Ftps,
    /// A bucket browsed in the app (`buckets.rs`); never the protocol of a saved host.
    S3,
}

impl Protocol {
    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Ssh => 22,
            Protocol::Ftp | Protocol::Ftps => 21,
            Protocol::S3 => 443,
        }
    }
}

/// Where a host is kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostSource {
    /// `ssh_hosts.json`: only the app knows the host.
    #[default]
    App,
    /// `~/.ssh/config`.
    SshConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHost {
    pub id: String,
    /// The label in the host list and the terminal window's title; for `~/.ssh/config`, the
    /// alias after `Host`.
    pub name: String,
    /// Host name or IP address.
    pub host: String,
    pub port: u16,
    pub username: String,
    /// For `~/.ssh/config` hosts, the key path as written there (`~` and `%` tokens allowed).
    /// FTP and FTPS hosts always log in with a password.
    pub auth: SshAuth,
    /// Hosts saved before FTP existed are SSH hosts; `~/.ssh/config` only holds SSH hosts.
    #[serde(default)]
    pub protocol: Protocol,
    #[serde(default)]
    pub source: HostSource,
    /// A `~/.ssh/config` host the app cannot change: it is in an included file, or its block
    /// names more than one host. Never stored.
    #[serde(default, skip_deserializing)]
    pub read_only: bool,
}

/// What the host dialog sends to create a host or change an existing one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostInput {
    /// `None` creates a new host.
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
    #[serde(default)]
    pub protocol: Protocol,
    /// Where to keep the host. Changing it moves the host.
    #[serde(default)]
    pub source: HostSource,
    /// The password, or the key's passphrase. `None` keeps the saved one; for a key, an empty
    /// string removes the saved passphrase.
    #[serde(default)]
    pub secret: Option<String>,
}

fn bad_text(text: &str, max: usize) -> bool {
    text.is_empty() || text != text.trim() || text.chars().count() > max || text.chars().any(|c| c.is_control())
}

impl SshHost {
    pub fn validate(&self) -> Result<()> {
        if bad_text(&self.name, 40) {
            return Err(AppError::invalid("host name is not valid"));
        }
        if bad_text(&self.host, 253) || self.host.chars().any(char::is_whitespace) {
            return Err(AppError::invalid("host address is not valid"));
        }
        if self.port == 0 {
            return Err(AppError::invalid("port is not valid"));
        }
        if bad_text(&self.username, 64) || self.username.chars().any(char::is_whitespace) {
            return Err(AppError::invalid("username is not valid"));
        }
        if let SshAuth::Key { key_path } = &self.auth {
            let usable = key_path.starts_with('~') || key_path.starts_with(KEPT_KEY) || Path::new(key_path).is_absolute();
            if !usable || key_path.chars().any(|c| c.is_control() || c == '"') {
                return Err(AppError::invalid("key file must be an absolute path"));
            }
        }
        if self.protocol == Protocol::S3 {
            return Err(AppError::invalid("a bucket is not a host"));
        }
        if self.protocol != Protocol::Ssh {
            if self.source != HostSource::App {
                return Err(AppError::new("host_ftp_in_config", "~/.ssh/config only holds SSH hosts"));
            }
            if self.auth != SshAuth::Password {
                return Err(AppError::invalid("FTP hosts log in with a password"));
            }
        }
        // An alias goes after `Host`, where spaces separate names and wildcards make patterns.
        let alias_ok = |c: char| !c.is_whitespace() && !matches!(c, '*' | '?' | '!' | '#' | '"' | '=');
        if self.source == HostSource::SshConfig && !self.name.chars().all(alias_ok) {
            return Err(AppError::new("host_alias_invalid", "an alias cannot have spaces or * ? ! # \" ="));
        }
        Ok(())
    }

    /// The key file to read, with `~` (and for `~/.ssh/config` hosts, `%` tokens) expanded.
    fn key_file(&self) -> Option<String> {
        let SshAuth::Key { key_path } = &self.auth else { return None };
        Some(match self.source {
            HostSource::SshConfig => ssh_config::expand_identity(key_path, &self.host, &self.username, self.port),
            HostSource::App => ssh_config::expand_tilde(key_path),
        })
    }

    /// The key of the server's fingerprint in the known hosts: `host:port` for an SSH server
    /// key, `ftps://host:port` for the certificate of an FTPS server.
    pub(crate) fn address(&self) -> String {
        match self.protocol {
            Protocol::Ftps => format!("ftps://{}:{}", self.host, self.port),
            _ => format!("{}:{}", self.host, self.port),
        }
    }
}

const HOSTS_FILE: &str = "ssh_hosts.json";
const KNOWN_FILE: &str = "ssh_known_hosts.json";
const CONFIG_HOSTS_FILE: &str = "ssh_config_hosts.json";

fn save_json<T: Serialize>(storage: &dyn Storage, name: &str, value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(|err| AppError::new("io", err.to_string()))?;
    storage.write(name, &(text + "\n"))
}

/// `None` when the document does not exist yet.
fn load_json<T: for<'de> Deserialize<'de>>(storage: &dyn Storage, name: &str) -> Result<Option<T>> {
    let Some(text) = storage.read(name)? else { return Ok(None) };
    serde_json::from_str(&text).map(Some).map_err(|err| AppError::new("config_corrupt", format!("{name}: {err}")))
}

#[derive(Serialize, Deserialize)]
struct HostsFile {
    version: u32,
    hosts: Vec<SshHost>,
}

/// What the app knows about `~/.ssh/config` hosts that the file cannot say.
#[derive(Default, Serialize, Deserialize)]
struct ConfigHostsFile {
    version: u32,
    /// Aliases of hosts that log in with a password.
    password: BTreeSet<String>,
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    /// Aliases added to `~/.ssh/config`.
    pub added: Vec<String>,
    /// Aliases left out because a host with that name exists already.
    pub skipped: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct KnownHostsFile {
    version: u32,
    /// `host:port` -> `SHA256:...`
    hosts: BTreeMap<String, String>,
}

enum Command {
    Input(Vec<u8>),
    Resize(u32, u32),
    Close,
}

struct Session {
    /// Who opened it (a terminal window's label), so all its sessions end with it.
    owner: String,
    commands: mpsc::UnboundedSender<Command>,
}

type Sessions = Arc<Mutex<HashMap<String, Session>>>;

/// Checks the server key against the fingerprint known for the host.
pub(crate) struct Client {
    expected: Option<String>,
    trust_new: bool,
    /// The fingerprint the server presented, for the caller to keep or report.
    seen: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, Self::Error> {
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        *self.seen.lock().unwrap() = Some(fingerprint.clone());
        Ok(match &self.expected {
            Some(expected) => *expected == fingerprint,
            None => self.trust_new,
        })
    }
}

/// The saved hosts, the known server keys, and the open sessions.
pub struct SshManager {
    storage: Arc<dyn Storage>,
    /// `~/.ssh/config`, or None when there is no home folder.
    ssh_config: Option<PathBuf>,
    /// Held while a document is read, changed and written back.
    store_lock: Mutex<()>,
    secrets: Box<dyn SecretStore>,
    sessions: Sessions,
    /// The computers paired with this device; their hosts have ids like `r:<computer id>`.
    remote: OnceLock<Arc<Remote>>,
}

/// A private key kept by the app instead of a file, as `app:<id>/<file name>`. Android only gives
/// an app a picked file for the moment, so the key itself goes in with the secrets.
const KEPT_KEY: &str = "app:";

/// Where a kept key is among the secrets.
fn kept_key_id(key_path: &str) -> Option<String> {
    let (id, _) = key_path.strip_prefix(KEPT_KEY)?.split_once('/')?;
    Some(format!("key-{id}"))
}

fn secret_id(host_id: &str) -> String {
    format!("ssh-{host_id}")
}

const CONFIG_PREFIX: &str = "c:";
/// The id of a paired computer as a host; it is not in any list of hosts.
pub const REMOTE_PREFIX: &str = "r:";

/// Private keys `ssh` tries when a host names none, in its order.
const DEFAULT_KEYS: &[&str] = &["~/.ssh/id_ed25519", "~/.ssh/id_ecdsa", "~/.ssh/id_rsa"];

/// Where an existing host is.
enum Place {
    App(usize),
    Config(String),
}

impl SshManager {
    /// `ssh_config` is the user's `~/.ssh/config` (see `ssh_config::default_path`).
    pub fn new(config_dir: &Path, ssh_config: Option<PathBuf>, secrets: Box<dyn SecretStore>) -> Self {
        Self::with_storage(Arc::new(FileStorage::new(config_dir)), ssh_config, secrets)
    }

    pub fn with_storage(storage: Arc<dyn Storage>, ssh_config: Option<PathBuf>, secrets: Box<dyn SecretStore>) -> Self {
        Self {
            storage,
            ssh_config,
            store_lock: Mutex::new(()),
            secrets,
            sessions: Arc::default(),
            remote: OnceLock::new(),
        }
    }

    /// Also open terminals and files on paired computers.
    pub fn use_remote(&self, remote: Arc<Remote>) {
        let _ = self.remote.set(remote);
    }

    fn paired(&self, host_id: &str) -> Option<(&Arc<Remote>, String)> {
        Some((self.remote.get()?, host_id.strip_prefix(REMOTE_PREFIX)?.to_string()))
    }

    fn ssh_config_path(&self) -> Result<&Path> {
        self.ssh_config.as_deref().ok_or_else(|| AppError::new("io", "there is no home folder for ~/.ssh/config"))
    }

    fn app_hosts(&self) -> Result<Vec<SshHost>> {
        Ok(load_json::<HostsFile>(&*self.storage, HOSTS_FILE)?.map(|file| file.hosts).unwrap_or_default())
    }

    fn save_app_hosts(&self, hosts: &[SshHost]) -> Result<()> {
        save_json(&*self.storage, HOSTS_FILE, &HostsFile { version: 1, hosts: hosts.to_vec() })
    }

    fn config_hosts_file(&self) -> Result<ConfigHostsFile> {
        Ok(load_json(&*self.storage, CONFIG_HOSTS_FILE)?.unwrap_or(ConfigHostsFile { version: 1, password: BTreeSet::new() }))
    }

    /// The hosts of `~/.ssh/config`, with the settings `ssh` would use for them.
    fn config_hosts(&self) -> Result<Vec<SshHost>> {
        let Some(path) = &self.ssh_config else { return Ok(Vec::new()) };
        let config = SshConfig::load(path)?;
        let password = self.config_hosts_file()?.password;
        Ok(config
            .hosts()
            .into_iter()
            .map(|site| {
                let resolved = config.resolve(&site.alias);
                let auth = if password.contains(&site.alias) {
                    SshAuth::Password
                } else if let Some(first) = resolved.identity_files.first() {
                    SshAuth::Key { key_path: first.clone() }
                } else {
                    match DEFAULT_KEYS.iter().find(|key| Path::new(&ssh_config::expand_tilde(key)).is_file()) {
                        Some(key) => SshAuth::Key { key_path: key.to_string() },
                        None => SshAuth::Password,
                    }
                };
                SshHost {
                    id: format!("{CONFIG_PREFIX}{}", site.alias),
                    host: resolved.host_name.unwrap_or_else(|| site.alias.clone()),
                    port: resolved.port.unwrap_or(22),
                    username: resolved.user.unwrap_or_else(ssh_config::local_user),
                    name: site.alias,
                    auth,
                    protocol: Protocol::Ssh,
                    source: HostSource::SshConfig,
                    read_only: !site.editable,
                }
            })
            .collect())
    }

    /// Every host: those of `~/.ssh/config` first, in file order, then the app's own.
    pub fn hosts(&self) -> Result<Vec<SshHost>> {
        let mut hosts = self.config_hosts()?;
        hosts.extend(self.app_hosts()?);
        Ok(hosts)
    }

    /// The paired computers, then every host: what a terminal or a file window can be opened to.
    pub fn all_hosts(&self) -> Result<Vec<SshHost>> {
        let mut all = Vec::new();
        if let Some(remote) = self.remote.get() {
            for computer in remote.computers()? {
                all.push(self.host(&format!("{REMOTE_PREFIX}{}", computer.id))?);
            }
        }
        all.extend(self.hosts()?);
        Ok(all)
    }

    pub fn host(&self, id: &str) -> Result<SshHost> {
        if let Some((remote, computer)) = self.paired(id) {
            let name = remote.computer_name(&computer)?;
            return Ok(SshHost {
                id: id.to_string(),
                host: name.clone(),
                name,
                port: crate::net::SSH_PORT,
                username: "awan".into(),
                auth: SshAuth::Password,
                protocol: Protocol::Ssh,
                source: HostSource::App,
                read_only: true,
            });
        }
        self.hosts()?
            .into_iter()
            .find(|host| host.id == id)
            .ok_or_else(|| AppError::new("host_not_found", "the host no longer exists"))
    }

    fn place(&self, id: &str, app_hosts: &[SshHost]) -> Result<Place> {
        if let Some(alias) = id.strip_prefix(CONFIG_PREFIX) {
            let host = self.host(id)?;
            if host.read_only {
                return Err(AppError::new("host_read_only", format!("{alias} cannot be changed from the app")));
            }
            return Ok(Place::Config(alias.to_string()));
        }
        app_hosts
            .iter()
            .position(|host| host.id == id)
            .map(Place::App)
            .ok_or_else(|| AppError::new("host_not_found", "the host no longer exists"))
    }

    /// Create a host, or change one (which may move it between `~/.ssh/config` and the app).
    /// Open sessions keep running with the old settings.
    pub fn save_host(&self, input: SshHostInput) -> Result<SshHost> {
        let _guard = self.store_lock.lock().unwrap();
        let mut app_hosts = self.app_hosts()?;
        let old = match &input.id {
            Some(id) => Some((id.clone(), self.place(id, &app_hosts)?)),
            None => None,
        };
        let old_host = match &old {
            Some((id, _)) => Some(self.host(id)?),
            None => None,
        };
        let id = match (input.source, &old) {
            (HostSource::SshConfig, _) => format!("{CONFIG_PREFIX}{}", input.name),
            (HostSource::App, Some((_, Place::App(index)))) => app_hosts[*index].id.clone(),
            (HostSource::App, _) => format!("h{}", random_hex(6)),
        };
        let host = SshHost {
            id,
            name: input.name,
            host: input.host,
            port: input.port,
            username: input.username,
            auth: input.auth,
            protocol: input.protocol,
            source: input.source,
            read_only: false,
        };
        host.validate()?;
        let old_id = old.as_ref().map(|(id, _)| id.as_str());
        let taken = self
            .hosts()?
            .iter()
            .any(|other| Some(other.id.as_str()) != old_id && other.name.eq_ignore_ascii_case(&host.name));
        if taken {
            return Err(AppError::new("host_name_taken", "another host already has this name"));
        }

        // A saved password is no passphrase and the other way round: changing the login method
        // needs the new secret, or (for a key) drops the old one.
        let method_changed = old_host
            .as_ref()
            .is_some_and(|old| matches!(old.auth, SshAuth::Password) != matches!(host.auth, SshAuth::Password));
        let keep_old = old.is_some() && !method_changed;
        let moved = old_id.is_some_and(|old_id| old_id != host.id);
        let old_secret = || -> Result<Option<String>> { old_id.map(|id| self.saved_secret(id)).transpose().map(Option::flatten) };
        // Some(new value), or None to leave the saved one as it is.
        let secret: Option<Option<String>> = match (&host.auth, input.secret.as_deref()) {
            (SshAuth::Password, Some(password)) if !password.is_empty() => Some(Some(password.to_string())),
            (SshAuth::Password, _) if keep_old && moved => match old_secret()? {
                Some(password) => Some(Some(password)),
                None => return Err(AppError::invalid("password is required")),
            },
            (SshAuth::Password, _) if keep_old => None,
            (SshAuth::Password, _) => return Err(AppError::invalid("password is required")),
            (SshAuth::Key { .. }, Some("")) => Some(None),
            (SshAuth::Key { .. }, Some(passphrase)) => Some(Some(passphrase.to_string())),
            (SshAuth::Key { .. }, None) if keep_old && moved => Some(old_secret()?),
            (SshAuth::Key { .. }, None) if keep_old => None,
            (SshAuth::Key { .. }, None) => Some(None),
        };
        match secret {
            Some(Some(value)) => self.secrets.set(&secret_id(&host.id), &value)?,
            Some(None) => self.secrets.delete(&secret_id(&host.id))?,
            None => {}
        }
        if let Some(old_id) = old_id.filter(|_| moved) {
            self.secrets.delete(&secret_id(old_id))?;
        }

        // `~/.ssh/config` first: it is the file most likely to refuse a change.
        let old_alias = match &old {
            Some((_, Place::Config(alias))) => Some(alias.clone()),
            _ => None,
        };
        if host.source == HostSource::SshConfig || old_alias.is_some() {
            let mut editor = ConfigEditor::open(self.ssh_config_path()?)?;
            match (host.source, &old_alias) {
                (HostSource::SshConfig, Some(alias)) => editor.update(alias, &host.name, &block_values(&host))?,
                (HostSource::SshConfig, None) => editor.add(&host.name, &block_values(&host)),
                (HostSource::App, Some(alias)) => editor.remove(alias)?,
                (HostSource::App, None) => {}
            }
            editor.save()?;
            let mut config_hosts = self.config_hosts_file()?;
            if let Some(alias) = &old_alias {
                config_hosts.password.remove(alias);
            }
            if host.source == HostSource::SshConfig && host.auth == SshAuth::Password {
                config_hosts.password.insert(host.name.clone());
            }
            save_json(&*self.storage, CONFIG_HOSTS_FILE, &config_hosts)?;
        }
        let old_app = match &old {
            Some((_, Place::App(index))) => Some(*index),
            _ => None,
        };
        match (host.source, old_app) {
            (HostSource::App, Some(index)) => app_hosts[index] = host.clone(),
            (HostSource::App, None) => app_hosts.push(host.clone()),
            (HostSource::SshConfig, Some(index)) => {
                app_hosts.remove(index);
            }
            (HostSource::SshConfig, None) => {}
        }
        if host.source == HostSource::App || old_app.is_some() {
            self.save_app_hosts(&app_hosts)?;
        }
        if let Some(old) = &old_host {
            self.drop_kept_key(&old.auth, &app_hosts)?;
        }
        Ok(host)
    }

    /// Keep a private key with the secrets; returns the `key_path` for a host that uses it.
    pub fn keep_key(&self, file_name: &str, text: &str) -> Result<String> {
        match decode_key(text, None) {
            // A key with a passphrase is fine: the host's dialog asks for it.
            Err(err) if err.code != "ssh_key_passphrase" => return Err(err),
            _ => {}
        }
        let name: String = file_name.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '"')).take(80).collect();
        let key_path = format!("{KEPT_KEY}{}/{name}", random_hex(6));
        self.secrets.set(&kept_key_id(&key_path).unwrap_or_default(), text)?;
        Ok(key_path)
    }

    /// A host with its password or key, for another device of the user.
    pub(crate) fn share_host(&self, id: &str) -> Result<SharedHost> {
        if id.starts_with(REMOTE_PREFIX) {
            return Err(AppError::new("share_paired", "a device pairs with a computer itself"));
        }
        let host = self.host(id)?;
        let secret = self.saved_secret(id)?;
        let key = match &host.auth {
            SshAuth::Password if secret.is_none() => return Err(AppError::new("ssh_secret_missing", "no saved password for this host")),
            SshAuth::Password => None,
            SshAuth::Key { key_path } => {
                let text = match kept_key_id(key_path) {
                    Some(id) => self.secrets.get(&id)?,
                    None => {
                        let file = host.key_file().unwrap_or_default();
                        fs::read_to_string(&file).map_err(|err| AppError::new("ssh_key_unreadable", format!("{file}: {err}")))?
                    }
                };
                let name = key_path.rsplit(['/', '\\']).next().unwrap_or("key").to_string();
                Some((name, text))
            }
        };
        let fingerprint = self.known_fingerprint(&host.address())?;
        let SshHost { id, name, host, port, username, protocol, .. } = host;
        Ok(SharedHost { id, name, host, port, username, protocol, key, secret, fingerprint })
    }

    /// Save a host shared by another device: over `known`, which it was saved as before, or over
    /// one for the same account, or as a new one. Returns its id here.
    pub(crate) fn save_shared(&self, shared: &SharedHost, known: Option<&str>, free_name: impl Fn(&str, &[String]) -> String) -> Result<String> {
        let all = self.hosts()?;
        let same = |host: &&SshHost| {
            (&host.host, host.port, &host.username, host.protocol) == (&shared.host, shared.port, &shared.username, shared.protocol)
        };
        let old = all.iter().find(|host| Some(host.id.as_str()) == known).or_else(|| all.iter().find(same));
        // The user's own file already reaches it.
        if let Some(old) = old.filter(|old| old.source == HostSource::SshConfig) {
            return Ok(old.id.clone());
        }
        let taken: Vec<String> = all.iter().filter(|host| Some(&host.id) != old.map(|old| &old.id)).map(|host| host.name.clone()).collect();
        let auth = match &shared.key {
            Some((name, text)) => SshAuth::Key { key_path: self.keep_key(name, text)? },
            None => SshAuth::Password,
        };
        let saved = self.save_host(SshHostInput {
            id: old.map(|old| old.id.clone()),
            name: free_name(&shared.name, &taken),
            host: shared.host.clone(),
            port: shared.port,
            username: shared.username.clone(),
            auth: auth.clone(),
            protocol: shared.protocol,
            source: HostSource::App,
            secret: Some(shared.secret.clone().unwrap_or_default()),
        });
        let host = match saved {
            Ok(host) => host,
            Err(err) => {
                self.drop_kept_key(&auth, &self.app_hosts()?)?;
                return Err(err);
            }
        };
        if let Some(fingerprint) = &shared.fingerprint {
            if self.known_fingerprint(&host.address())?.is_none() {
                self.remember_fingerprint(&host.address(), fingerprint)?;
            }
        }
        Ok(host.id)
    }

    /// Drop kept keys that no host uses any more.
    fn drop_kept_key(&self, old: &SshAuth, hosts: &[SshHost]) -> Result<()> {
        let SshAuth::Key { key_path } = old else { return Ok(()) };
        match kept_key_id(key_path) {
            Some(id) if !hosts.iter().any(|host| host.auth == *old) => self.secrets.delete(&id),
            _ => Ok(()),
        }
    }

    /// Remove a host and its saved secret; for a `~/.ssh/config` host, its block. Its server key
    /// stays known (it belongs to the address, which another host may share). Open sessions keep
    /// running.
    pub fn delete_host(&self, id: &str) -> Result<()> {
        let _guard = self.store_lock.lock().unwrap();
        let mut app_hosts = self.app_hosts()?;
        match self.place(id, &app_hosts)? {
            Place::Config(alias) => {
                let mut editor = ConfigEditor::open(self.ssh_config_path()?)?;
                editor.remove(&alias)?;
                editor.save()?;
                let mut config_hosts = self.config_hosts_file()?;
                if config_hosts.password.remove(&alias) {
                    save_json(&*self.storage, CONFIG_HOSTS_FILE, &config_hosts)?;
                }
            }
            Place::App(index) => {
                let removed = app_hosts.remove(index);
                self.save_app_hosts(&app_hosts)?;
                self.drop_kept_key(&removed.auth, &app_hosts)?;
            }
        }
        self.secrets.delete(&secret_id(id))
    }

    /// Add the hosts of an ssh config file to `~/.ssh/config`, each block as it is written
    /// there. A block is left out when a host it names exists already; blocks of wildcards only
    /// (`Host *`) and `Match` blocks are never copied.
    pub fn import_config(&self, file: &Path) -> Result<ImportSummary> {
        let text = fs::read_to_string(file).map_err(|err| AppError::io("reading the file to import", err))?;
        let blocks = ssh_config::host_blocks(&text);
        if blocks.is_empty() {
            return Err(AppError::new("import_empty", "the file names no hosts"));
        }
        let _guard = self.store_lock.lock().unwrap();
        let mut names: BTreeSet<String> = self.hosts()?.into_iter().map(|host| host.name.to_lowercase()).collect();
        let mut editor = ConfigEditor::open(self.ssh_config_path()?)?;
        let mut summary = ImportSummary::default();
        for (aliases, block) in blocks {
            if aliases.iter().any(|alias| names.contains(&alias.to_lowercase())) {
                summary.skipped.extend(aliases);
                continue;
            }
            editor.add_raw(&block);
            names.extend(aliases.iter().map(|alias| alias.to_lowercase()));
            summary.added.extend(aliases);
        }
        if !summary.added.is_empty() {
            editor.save()?;
        }
        Ok(summary)
    }

    /// Write every SSH host to `file` in ssh config format (FTP hosts have no place there). `~/.ssh/config` hosts are copied as
    /// their blocks are written; the app's own hosts become blocks of their own. Passwords and
    /// passphrases are never written. Returns how many hosts were written.
    pub fn export_config(&self, file: &Path) -> Result<usize> {
        let mut out = String::from("# SSH hosts exported from Awan Drive. Passwords and passphrases are not included.\n");
        let mut count = 0;
        if let Some(path) = &self.ssh_config {
            let config = SshConfig::load(path)?;
            let password = self.config_hosts_file()?.password;
            let mut written = BTreeSet::new();
            for site in config.hosts() {
                count += 1;
                if !written.insert((site.file.clone(), site.line)) {
                    continue;
                }
                if let Some(block) = config.block_text(&site) {
                    out += "\n";
                    out += &block;
                    out += "\n";
                    if password.contains(&site.alias) {
                        out += "    # Logs in with a password (not exported).\n";
                    }
                }
            }
        }
        for host in self.app_hosts()?.into_iter().filter(|host| host.protocol == Protocol::Ssh) {
            count += 1;
            let alias: String = host.name.chars().map(|c| if c.is_whitespace() || "*?!#\"=".contains(c) { '-' } else { c }).collect();
            let mut values = block_values(&host);
            // `ssh` would read a missing HostName as the alias, which is the app's label here.
            values.host_name = Some(host.host.clone());
            out += "\n";
            out += &ssh_config::render_block(&alias, &values).join("\n");
            out += "\n";
            if host.auth == SshAuth::Password {
                out += "    # Logs in with a password (not exported).\n";
            }
        }
        fs::write(file, out).map_err(|err| AppError::io("writing the exported file", err))?;
        Ok(count)
    }

    fn known_hosts(&self) -> Result<KnownHostsFile> {
        Ok(load_json(&*self.storage, KNOWN_FILE)?.unwrap_or(KnownHostsFile { version: 1, hosts: BTreeMap::new() }))
    }

    /// The fingerprint trusted for `host:port`, if any.
    pub(crate) fn known_fingerprint(&self, address: &str) -> Result<Option<String>> {
        Ok(self.known_hosts()?.hosts.get(address).cloned())
    }

    pub(crate) fn remember_fingerprint(&self, address: &str, fingerprint: &str) -> Result<()> {
        let _guard = self.store_lock.lock().unwrap();
        let mut known = self.known_hosts()?;
        known.hosts.insert(address.to_string(), fingerprint.to_string());
        save_json(&*self.storage, KNOWN_FILE, &known)
    }

    /// Stop trusting the server key known for a host's address (after the server was
    /// reinstalled, say), so the next connection asks about the new one.
    pub fn forget_host_key(&self, host_id: &str) -> Result<()> {
        let address = self.host(host_id)?.address();
        let _guard = self.store_lock.lock().unwrap();
        let mut known = self.known_hosts()?;
        if known.hosts.remove(&address).is_some() {
            save_json(&*self.storage, KNOWN_FILE, &known)?;
        }
        Ok(())
    }

    /// The saved password or passphrase, if there is one.
    pub(crate) fn saved_secret(&self, host_id: &str) -> Result<Option<String>> {
        match self.secrets.get(&secret_id(host_id)) {
            Ok(secret) => Ok(Some(secret)),
            Err(err) if err.code == "secret_missing" => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Log in to an SSH host. The connection ends when the returned handle is dropped.
    ///
    /// The server key must match the known one. An unknown key is refused with `hostkey_unknown`
    /// (its fingerprint as detail) unless `trust_new`, which accepts and remembers it.
    pub(crate) async fn connect(&self, host_id: &str, trust_new: bool) -> Result<client::Handle<Client>> {
        if let Some((remote, computer)) = self.paired(host_id) {
            // The tunnel has made sure of both sides: neither a key to check nor a password.
            let stream = remote.dial(&computer, crate::net::SSH_PORT).await?;
            let handler = Client { expected: None, trust_new: true, seen: Arc::default() };
            let start = async {
                let mut handle = client::connect_stream(client_config(), stream, handler).await.map_err(ssh_error)?;
                handle.authenticate_none("awan").await.map_err(ssh_error)?;
                Ok::<_, AppError>(handle)
            };
            return tokio::time::timeout(CONNECT_TIMEOUT, start).await.map_err(|_| AppError::new("ssh_timeout", "the computer did not answer in time"))?;
        }
        let host = self.host(host_id)?;
        if host.protocol != Protocol::Ssh {
            return Err(AppError::new("host_not_ssh", "this host is an FTP server"));
        }
        let secret = self.saved_secret(host_id)?;
        let key = match &host.auth {
            SshAuth::Password => {
                if secret.is_none() {
                    return Err(AppError::new("ssh_secret_missing", "no saved password for this host"));
                }
                None
            }
            SshAuth::Key { key_path } => Some(match kept_key_id(key_path) {
                Some(id) => decode_key(&self.secrets.get(&id)?, secret.as_deref())?,
                None => load_key(&host.key_file().unwrap_or_default(), secret.as_deref())?,
            }),
        };

        let address = host.address();
        let expected = self.known_fingerprint(&address)?;
        let seen = Arc::new(Mutex::new(None));
        let handler = Client { expected: expected.clone(), trust_new, seen: seen.clone() };
        let login = Login { host: &host, key, password: secret };
        let handle = tokio::time::timeout(CONNECT_TIMEOUT, login.run(handler))
            .await
            .map_err(|_| AppError::new("ssh_timeout", format!("{address} did not answer in time")))?
            .map_err(|err| match (err, seen.lock().unwrap().clone()) {
                // The handler turned the server key down: say why, with the key it saw.
                (LoginError::Refused, Some(fingerprint)) if expected.is_some() => AppError::new("hostkey_changed", fingerprint),
                (LoginError::Refused, Some(fingerprint)) => AppError::new("hostkey_unknown", fingerprint),
                (LoginError::Refused, None) => AppError::new("ssh_connect", "the server key was refused"),
                (LoginError::App(err), _) => err,
            })?;
        if expected.is_none() {
            let fingerprint = seen.lock().unwrap().clone();
            if let Some(fingerprint) = fingerprint {
                self.remember_fingerprint(&address, &fingerprint)?;
            }
        }
        Ok(handle)
    }

    /// Log in to a host and start a shell in a terminal of `cols` x `rows`. Returns the session
    /// id; output goes to `sink` until it is sent `TermEvent::Closed`. See `connect` about the
    /// server key.
    pub async fn open(&self, host_id: &str, owner: &str, cols: u32, rows: u32, trust_new: bool, sink: TermSink) -> Result<String> {
        let handle = self.connect(host_id, trust_new).await?;
        let start = async {
            let channel = handle.channel_open_session().await.map_err(ssh_error)?;
            channel.request_pty(false, "xterm-256color", cols, rows, 0, 0, &[]).await.map_err(ssh_error)?;
            channel.request_shell(false).await.map_err(ssh_error)?;
            Ok::<_, AppError>(channel)
        };
        let mut channel = tokio::time::timeout(CONNECT_TIMEOUT, start)
            .await
            .map_err(|_| AppError::new("ssh_timeout", "the server did not start a shell in time"))??;

        let id = format!("s{}", random_hex(6));
        let (commands, mut queue) = mpsc::unbounded_channel();
        self.sessions.lock().unwrap().insert(id.clone(), Session { owner: owner.to_string(), commands });
        let sessions = self.sessions.clone();
        let session_id = id.clone();
        tokio::spawn(async move {
            let mut exit_status = None;
            loop {
                tokio::select! {
                    message = channel.wait() => match message {
                        Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                            sink(TermEvent::Data { data: data.to_vec() });
                        }
                        Some(ChannelMsg::ExitStatus { exit_status: status }) => exit_status = Some(status),
                        Some(ChannelMsg::Close) | None => break,
                        Some(_) => {}
                    },
                    command = queue.recv() => match command {
                        Some(Command::Input(bytes)) => {
                            if channel.data_bytes(bytes).await.is_err() {
                                break;
                            }
                        }
                        Some(Command::Resize(cols, rows)) => {
                            let _ = channel.window_change(cols, rows, 0, 0).await;
                        }
                        Some(Command::Close) | None => break,
                    },
                }
            }
            let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            sessions.lock().unwrap().remove(&session_id);
            sink(TermEvent::Closed { exit_status });
        });
        Ok(id)
    }

    fn send(&self, session_id: &str, command: Command) -> Result<()> {
        let sessions = self.sessions.lock().unwrap();
        let session = sessions.get(session_id).ok_or_else(|| AppError::new("term_closed", "the session has ended"))?;
        session.commands.send(command).map_err(|_| AppError::new("term_closed", "the session has ended"))
    }

    /// Send keystrokes (or pasted text) to the remote shell.
    pub fn write(&self, session_id: &str, data: Vec<u8>) -> Result<()> {
        self.send(session_id, Command::Input(data))
    }

    /// Tell the remote shell the terminal's new size.
    pub fn resize(&self, session_id: &str, cols: u32, rows: u32) -> Result<()> {
        self.send(session_id, Command::Resize(cols, rows))
    }

    /// End a session. Ending one that already ended is not an error.
    pub fn close(&self, session_id: &str) {
        let _ = self.send(session_id, Command::Close);
    }

    /// End every session opened by `owner` (a terminal window that went away).
    pub fn close_owned_by(&self, owner: &str) {
        for session in self.sessions.lock().unwrap().values().filter(|session| session.owner == owner) {
            let _ = session.commands.send(Command::Close);
        }
    }

    /// End every session (the app is quitting). They no longer count as open from here on,
    /// even while they are still saying goodbye to their servers.
    pub fn close_all(&self) {
        for (_, session) in self.sessions.lock().unwrap().drain() {
            let _ = session.commands.send(Command::Close);
        }
    }

    /// Sessions still open.
    pub fn session_count(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }
}

/// Why logging in failed: the server key was turned down (the caller knows which key and why),
/// or anything else.
enum LoginError {
    Refused,
    App(AppError),
}

impl From<AppError> for LoginError {
    fn from(err: AppError) -> Self {
        LoginError::App(err)
    }
}

/// What a host writes in its `~/.ssh/config` block. Values `ssh` would use anyway are left out:
/// the alias as host name, port 22, the local user, and (for a password login) any key.
fn block_values(host: &SshHost) -> BlockValues {
    BlockValues {
        host_name: (host.host != host.name).then(|| host.host.clone()),
        user: (host.username != ssh_config::local_user()).then(|| host.username.clone()),
        port: (host.port != 22).then_some(host.port),
        identity_file: match &host.auth {
            SshAuth::Key { key_path } => Some(ssh_config::contract_tilde(key_path)),
            SshAuth::Password => None,
        },
    }
}

pub(crate) fn ssh_error(err: russh::Error) -> AppError {
    AppError::new("ssh_connect", err.to_string())
}

fn client_config() -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..Default::default()
    })
}

/// One login: connect and authenticate.
struct Login<'a> {
    host: &'a SshHost,
    key: Option<russh::keys::PrivateKey>,
    password: Option<String>,
}

impl Login<'_> {
    async fn run(self, handler: Client) -> std::result::Result<client::Handle<Client>, LoginError> {
        let host = self.host;
        let mut handle = match client::connect(client_config(), (host.host.as_str(), host.port), handler).await {
            Ok(handle) => handle,
            Err(russh::Error::UnknownKey) => return Err(LoginError::Refused),
            Err(err) => return Err(ssh_error(err).into()),
        };
        let result = match self.key {
            Some(key) => {
                let hash = handle.best_supported_rsa_hash().await.map_err(ssh_error)?.flatten();
                handle.authenticate_publickey(&host.username, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await
            }
            None => handle.authenticate_password(&host.username, self.password.unwrap_or_default()).await,
        }
        .map_err(ssh_error)?;
        if !result.success() {
            return Err(AppError::new("ssh_auth", format!("{}@{} refused the login", host.username, host.address())).into());
        }
        Ok(handle)
    }
}

/// Read and decrypt a private key file, with errors the user can act on.
fn load_key(path: &str, passphrase: Option<&str>) -> Result<russh::keys::PrivateKey> {
    use russh::keys::Error;
    match russh::keys::load_secret_key(path, passphrase) {
        Err(Error::IO(err)) => Err(AppError::new("ssh_key_file", format!("{path}: {err}"))),
        other => key_result(other, passphrase),
    }
}

/// The same for the text of a key.
fn decode_key(text: &str, passphrase: Option<&str>) -> Result<russh::keys::PrivateKey> {
    key_result(russh::keys::decode_secret_key(text, passphrase), passphrase)
}

fn key_result(key: std::result::Result<russh::keys::PrivateKey, russh::keys::Error>, passphrase: Option<&str>) -> Result<russh::keys::PrivateKey> {
    use russh::keys::Error;
    match key {
        Ok(key) => Ok(key),
        Err(Error::KeyIsEncrypted) => Err(AppError::new("ssh_key_passphrase", "the key needs a passphrase")),
        Err(err) if passphrase.is_some() => Err(AppError::new("ssh_key_passphrase", err.to_string())),
        Err(err) => Err(AppError::new("ssh_key_invalid", err.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    fn manager() -> (SshManager, PathBuf) {
        let dir = std::env::temp_dir().join(format!("awan-ssh-{}", random_hex(6)));
        (SshManager::new(&dir, Some(dir.join("dot-ssh").join("config")), Box::new(MemoryStore::default())), dir)
    }

    /// A phone keeps keys itself: in the secret store, for as long as a host uses them.
    #[test]
    fn kept_keys_live_as_long_as_their_host() {
        let (manager, _dir) = manager();
        let key = russh::keys::PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7; 32]));
        let text = key.to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap().to_string();
        assert_eq!(manager.keep_key("id", "not a key").unwrap_err().code, "ssh_key_invalid");

        let key_path = manager.keep_key("id_ed25519", &text).unwrap();
        assert!(key_path.starts_with("app:") && key_path.ends_with("/id_ed25519"), "{key_path}");
        let secret = kept_key_id(&key_path).unwrap();
        assert_eq!(*manager.secrets.get(&secret).unwrap(), *text);

        let host = manager.save_host(SshHostInput { source: HostSource::App, ..input(SshAuth::Key { key_path }, None) }).unwrap();
        manager.delete_host(&host.id).unwrap();
        assert!(manager.secrets.get(&secret).is_err());
    }

    fn input(auth: SshAuth, secret: Option<&str>) -> SshHostInput {
        SshHostInput {
            id: None,
            name: "Server Kantor".into(),
            host: "10.0.0.5".into(),
            port: 22,
            username: "deploy".into(),
            auth,
            protocol: Protocol::Ssh,
            source: HostSource::App,
            secret: secret.map(Into::into),
        }
    }

    fn in_config(auth: SshAuth, secret: Option<&str>) -> SshHostInput {
        SshHostInput { name: "kantor".into(), source: HostSource::SshConfig, ..input(auth, secret) }
    }

    fn config_text(dir: &Path) -> String {
        fs::read_to_string(dir.join("dot-ssh").join("config")).unwrap_or_default()
    }

    fn key() -> SshAuth {
        SshAuth::Key { key_path: if cfg!(windows) { r"C:\keys\id.pem".into() } else { "/home/u/.ssh/id.pem".into() } }
    }

    #[test]
    fn host_rules() {
        let host = SshHost {
            id: "h1".into(),
            name: "Web".into(),
            host: "example.com".into(),
            port: 2222,
            username: "root".into(),
            auth: SshAuth::Password,
            protocol: Protocol::Ssh,
            source: HostSource::App,
            read_only: false,
        };
        assert!(host.validate().is_ok());
        // FTP hosts live in the app and log in with a password.
        let ftp = SshHost { protocol: Protocol::Ftp, port: 21, ..host.clone() };
        assert!(ftp.validate().is_ok());
        assert_eq!(SshHost { source: HostSource::SshConfig, ..ftp.clone() }.validate().unwrap_err().code, "host_ftp_in_config");
        assert!(SshHost { auth: key(), ..ftp.clone() }.validate().is_err());
        assert_eq!(SshHost { protocol: Protocol::Ftps, ..ftp }.address(), "ftps://example.com:21");
        assert!(SshHost { name: "".into(), ..host.clone() }.validate().is_err());
        assert!(SshHost { host: "a b".into(), ..host.clone() }.validate().is_err());
        assert!(SshHost { port: 0, ..host.clone() }.validate().is_err());
        assert!(SshHost { username: " root".into(), ..host.clone() }.validate().is_err());
        assert!(SshHost { auth: SshAuth::Key { key_path: "id.pem".into() }, ..host.clone() }.validate().is_err());
        assert!(SshHost { auth: SshAuth::Key { key_path: "~/.ssh/id".into() }, ..host.clone() }.validate().is_ok());
        assert!(SshHost { auth: key(), ..host.clone() }.validate().is_ok());
        // Aliases in ~/.ssh/config cannot have spaces or wildcards.
        assert!(SshHost { source: HostSource::SshConfig, ..host.clone() }.validate().is_ok());
        let spaced = SshHost { name: "Web Server".into(), source: HostSource::SshConfig, ..host.clone() };
        assert_eq!(spaced.validate().unwrap_err().code, "host_alias_invalid");
        assert!(SshHost { name: "web*".into(), source: HostSource::SshConfig, ..host }.validate().is_err());
    }

    #[test]
    fn json_keeps_no_secret_and_tags_the_method() {
        let (ssh, dir) = manager();
        ssh.save_host(input(key(), Some("rahasia"))).unwrap();
        let text = fs::read_to_string(dir.join("ssh_hosts.json")).unwrap();
        assert!(text.contains("\"method\": \"key\""));
        assert!(text.contains("\"keyPath\""));
        assert!(!text.contains("rahasia"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn secrets_follow_the_login_method() {
        let (ssh, dir) = manager();
        assert_eq!(ssh.save_host(input(SshAuth::Password, None)).unwrap_err().code, "invalid_input");

        let host = ssh.save_host(input(SshAuth::Password, Some("pw"))).unwrap();
        assert_eq!(ssh.saved_secret(&host.id).unwrap().as_deref(), Some("pw"));
        let change = |auth, secret: Option<&str>| SshHostInput { id: Some(host.id.clone()), ..input(auth, secret) };

        // Kept when left out, replaced when typed.
        ssh.save_host(change(SshAuth::Password, None)).unwrap();
        assert_eq!(ssh.saved_secret(&host.id).unwrap().as_deref(), Some("pw"));
        ssh.save_host(change(SshAuth::Password, Some("pw2"))).unwrap();
        assert_eq!(ssh.saved_secret(&host.id).unwrap().as_deref(), Some("pw2"));

        // A password is not a passphrase.
        ssh.save_host(change(key(), None)).unwrap();
        assert_eq!(ssh.saved_secret(&host.id).unwrap(), None);
        ssh.save_host(change(key(), Some("phrase"))).unwrap();
        assert_eq!(ssh.saved_secret(&host.id).unwrap().as_deref(), Some("phrase"));
        ssh.save_host(change(key(), Some(""))).unwrap();
        assert_eq!(ssh.saved_secret(&host.id).unwrap(), None);
        // And back to a password, which must then be typed.
        assert!(ssh.save_host(change(SshAuth::Password, None)).is_err());

        ssh.delete_host(&host.id).unwrap();
        assert!(ssh.hosts().unwrap().is_empty());
        assert_eq!(ssh.delete_host(&host.id).unwrap_err().code, "host_not_found");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_are_unique() {
        let (ssh, dir) = manager();
        ssh.save_host(input(SshAuth::Password, Some("pw"))).unwrap();
        let again = SshHostInput { name: "server kantor".into(), ..input(SshAuth::Password, Some("pw")) };
        assert_eq!(ssh.save_host(again).unwrap_err().code, "host_name_taken");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn known_hosts_are_remembered_and_forgotten() {
        let (ssh, dir) = manager();
        let host = ssh.save_host(input(SshAuth::Password, Some("pw"))).unwrap();
        assert_eq!(ssh.known_fingerprint("10.0.0.5:22").unwrap(), None);
        ssh.remember_fingerprint("10.0.0.5:22", "SHA256:abc").unwrap();
        assert_eq!(ssh.known_fingerprint("10.0.0.5:22").unwrap().as_deref(), Some("SHA256:abc"));
        ssh.forget_host_key(&host.id).unwrap();
        assert_eq!(ssh.known_fingerprint("10.0.0.5:22").unwrap(), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unreadable_key_files_are_reported() {
        let missing = std::env::temp_dir().join(format!("awan-nokey-{}", random_hex(4)));
        assert_eq!(load_key(missing.to_str().unwrap(), None).unwrap_err().code, "ssh_key_file");
        let garbage = std::env::temp_dir().join(format!("awan-badkey-{}", random_hex(4)));
        fs::write(&garbage, "not a key").unwrap();
        assert_eq!(load_key(garbage.to_str().unwrap(), None).unwrap_err().code, "ssh_key_invalid");
        fs::remove_file(garbage).unwrap();
    }

    #[test]
    fn writing_to_an_ended_session_fails() {
        let (ssh, _dir) = manager();
        assert_eq!(ssh.write("s0", b"ls\n".to_vec()).unwrap_err().code, "term_closed");
        ssh.close("s0");
    }

    #[test]
    fn hosts_live_in_ssh_config() {
        let (ssh, dir) = manager();
        fs::create_dir_all(dir.join("dot-ssh")).unwrap();
        fs::write(
            dir.join("dot-ssh").join("config"),
            "# mine\nHost git\n    HostName git.example.com\n    User git\n\nHost *\n    ServerAliveInterval 30\n",
        )
        .unwrap();
        let hosts = ssh.hosts().unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].id, "c:git");
        assert_eq!(hosts[0].host, "git.example.com");
        assert_eq!(hosts[0].source, HostSource::SshConfig);

        // Added before `Host *`, with only what ssh would not assume.
        let host = ssh.save_host(in_config(key(), Some("frasa"))).unwrap();
        assert_eq!(host.id, "c:kantor");
        let text = config_text(&dir);
        let block = "Host kantor\n    HostName 10.0.0.5\n    User deploy\n    IdentityFile ";
        assert!(text.find(block).unwrap() < text.find("Host *").unwrap(), "{text}");
        assert_eq!(ssh.saved_secret("c:kantor").unwrap().as_deref(), Some("frasa"));
        assert!(dir.join("dot-ssh").join("config.awan-drive.bak").exists());

        // Renamed, switched to a password: the block follows, the key line goes, the secret moves.
        let change = SshHostInput { id: Some("c:kantor".into()), name: "kantor-baru".into(), ..in_config(SshAuth::Password, Some("pw")) };
        ssh.save_host(change).unwrap();
        let text = config_text(&dir);
        assert!(text.contains("Host kantor-baru\n    HostName 10.0.0.5\n    User deploy\n\n"), "{text}");
        assert!(!text.contains("IdentityFile"));
        assert_eq!(ssh.saved_secret("c:kantor").unwrap(), None);
        assert_eq!(ssh.saved_secret("c:kantor-baru").unwrap().as_deref(), Some("pw"));
        let host = ssh.host("c:kantor-baru").unwrap();
        assert_eq!(host.auth, SshAuth::Password, "the app remembers what the file cannot say");

        // Moved to the app and back, keeping its password.
        let to_app = SshHostInput { id: Some("c:kantor-baru".into()), source: HostSource::App, ..in_config(SshAuth::Password, None) };
        let app_host = ssh.save_host(to_app).unwrap();
        assert!(!config_text(&dir).contains("kantor"));
        assert_eq!(ssh.saved_secret(&app_host.id).unwrap().as_deref(), Some("pw"));
        let back = SshHostInput { id: Some(app_host.id.clone()), ..in_config(SshAuth::Password, None) };
        ssh.save_host(back).unwrap();
        assert!(ssh.app_hosts().unwrap().is_empty());
        assert_eq!(ssh.saved_secret("c:kantor").unwrap().as_deref(), Some("pw"));

        // Names are unique across both places; deleting removes the block and nothing else.
        assert_eq!(ssh.save_host(SshHostInput { name: "GIT".into(), ..input(SshAuth::Password, Some("x")) }).unwrap_err().code, "host_name_taken");
        ssh.delete_host("c:kantor").unwrap();
        assert_eq!(config_text(&dir), "# mine\nHost git\n    HostName git.example.com\n    User git\n\nHost *\n    ServerAliveInterval 30\n");
        assert_eq!(ssh.saved_secret("c:kantor").unwrap(), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shared_blocks_are_read_only() {
        let (ssh, dir) = manager();
        fs::create_dir_all(dir.join("dot-ssh")).unwrap();
        fs::write(dir.join("dot-ssh").join("config"), "Host a b\n    User x\n").unwrap();
        let hosts = ssh.hosts().unwrap();
        assert!(hosts.iter().all(|host| host.read_only));
        assert_eq!(ssh.delete_host("c:a").unwrap_err().code, "host_read_only");
        let change = SshHostInput { id: Some("c:a".into()), name: "a".into(), ..in_config(SshAuth::Password, Some("p")) };
        assert_eq!(ssh.save_host(change).unwrap_err().code, "host_read_only");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn import_and_export() {
        let (ssh, dir) = manager();
        ssh.save_host(in_config(SshAuth::Password, Some("pw"))).unwrap();
        ssh.save_host(SshHostInput { name: "Lama Sekali".into(), ..input(key(), None) }).unwrap();
        let ftp = SshHostInput { name: "Arsip FTP".into(), protocol: Protocol::Ftp, port: 21, ..input(SshAuth::Password, Some("pw")) };
        ssh.save_host(ftp).unwrap();

        let incoming = dir.join("incoming");
        fs::write(&incoming, "Host *\n  User all\n\nHost kantor\n  HostName other\n\nHost baru\n  HostName 192.0.2.1\n  ProxyJump bastion\n").unwrap();
        let summary = ssh.import_config(&incoming).unwrap();
        assert_eq!(summary.added, ["baru"]);
        assert_eq!(summary.skipped, ["kantor"]);
        let text = config_text(&dir);
        assert!(text.contains("Host baru\n  HostName 192.0.2.1\n  ProxyJump bastion\n"), "{text}");
        assert!(!text.contains("User all"));
        fs::write(&incoming, "# nothing\n").unwrap();
        assert_eq!(ssh.import_config(&incoming).unwrap_err().code, "import_empty");

        let out = dir.join("exported");
        assert_eq!(ssh.export_config(&out).unwrap(), 3);
        let exported = fs::read_to_string(&out).unwrap();
        assert!(exported.contains("Host kantor\n    HostName 10.0.0.5\n    User deploy\n    # Logs in with a password"), "{exported}");
        assert!(exported.contains("Host baru\n  HostName 192.0.2.1\n  ProxyJump bastion\n"));
        assert!(exported.contains("Host Lama-Sekali\n    HostName 10.0.0.5\n"));
        assert!(!exported.contains("pw"));
        assert!(!exported.contains("Arsip"), "FTP hosts are not ssh hosts");
        // What was exported imports cleanly elsewhere.
        assert_eq!(ssh_config::host_blocks(&exported).len(), 3);
        fs::remove_dir_all(dir).unwrap();
    }
}
