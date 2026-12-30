//! Handing saved connections, with their passwords and keys, from a host to one paired device.
//!
//! The owner picks them on the host. They wait there in memory, for that device only and for ten
//! minutes, until it takes them through the tunnel. The device then has copies of its own: revoking
//! its access does not take them back.

use crate::buckets::{BucketInput, Buckets};
use crate::config::Connection;
use crate::db::{DbConnection, DbConnectionInput, DbConnections, Engine, Tls};
use crate::error::{AppError, Result};
use crate::ssh::{Protocol, SshManager, REMOTE_PREFIX};
use crate::storage::Storage;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;
use std::sync::Mutex;
use std::time::Instant;

/// Which connection here came from which one there, so that sharing again changes it.
const FILE: &str = "shared.json";
/// Stands for the host itself in `SharedDb::through`.
const THE_HOST: &str = "";
/// More than any number of connections with their keys.
pub(super) const MAX_SIZE: u64 = 4 * 1024 * 1024;

pub(super) const PEEK: u8 = 0;
pub(super) const TAKE: u8 = 1;
pub(super) const DONE: u8 = 2;
/// What a device asks: one of the above, and which offer (only for `DONE`).
pub(super) const QUESTION: usize = 17;

/// The ids of what the owner picked.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Selection {
    pub hosts: Vec<String>,
    pub databases: Vec<String>,
    /// Drives, which the device gets as buckets.
    pub buckets: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedHost {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub protocol: Protocol,
    /// The private key: its file's name and its text. Without one, `secret` is the password.
    pub key: Option<(String, String)>,
    /// The password, or the passphrase of the key.
    pub secret: Option<String>,
    /// The server's key as the owner has trusted it.
    pub fingerprint: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedDb {
    pub id: String,
    pub name: String,
    pub engine: Engine,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub database: String,
    pub tls: Tls,
    /// The id of the `SharedHost` it is reached through.
    pub through: Option<String>,
    pub secret: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedBucket {
    pub id: String,
    pub name: String,
    pub connection: Connection,
    pub bucket: String,
    pub prefix: String,
    pub secret: String,
}

/// Full of secrets, so it cannot be printed.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Parcel {
    /// The offer it came with, in hex.
    pub offer: String,
    pub hosts: Vec<SharedHost>,
    pub databases: Vec<SharedDb>,
    pub buckets: Vec<SharedBucket>,
}

impl Parcel {
    fn names(&self) -> Vec<String> {
        let hosts = self.hosts.iter().map(|host| &host.name);
        hosts.chain(self.databases.iter().map(|db| &db.name)).chain(self.buckets.iter().map(|bucket| &bucket.name)).cloned().collect()
    }
}

/// What waits for a device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Waiting {
    pub names: Vec<String>,
}

/// A connection that was left out, and why.
#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    pub name: String,
    pub error: AppError,
}

/// What was handed over, or saved.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Shared {
    pub count: usize,
    pub skipped: Vec<Skipped>,
}

/// Collect what was picked, with its secrets. `bucket` reads a drive.
pub fn pack(selection: &Selection, ssh: &SshManager, db: &DbConnections, bucket: impl Fn(&str) -> Result<SharedBucket>) -> (Parcel, Vec<Skipped>) {
    let (mut parcel, mut skipped) = (Parcel::default(), Vec::new());
    for id in &selection.hosts {
        match ssh.share_host(id) {
            Ok(host) => parcel.hosts.push(host),
            Err(error) => skipped.push(Skipped { name: ssh.host(id).map_or_else(|_| id.clone(), |host| host.name), error }),
        }
    }
    for id in &selection.databases {
        match share_db(id, ssh, db, &mut parcel.hosts) {
            Ok(shared) => parcel.databases.push(shared),
            Err(error) => skipped.push(Skipped { name: db.get(id).map_or_else(|_| id.clone(), |db| db.name), error }),
        }
    }
    for id in &selection.buckets {
        match bucket(id) {
            Ok(shared) => parcel.buckets.push(shared),
            Err(error) => skipped.push(Skipped { name: id.clone(), error }),
        }
    }
    (parcel, skipped)
}

fn share_db(id: &str, ssh: &SshManager, db: &DbConnections, hosts: &mut Vec<SharedHost>) -> Result<SharedDb> {
    let DbConnection { id, name, engine, host, port, username, database, ssh_host_id, tls, .. } = db.get(id)?;
    if engine == Engine::Sqlite {
        return Err(AppError::new("share_sqlite", "the file is on this computer"));
    }
    let secret = db.password(&id)?;
    let through = match ssh_host_id {
        // It needs that host too.
        Some(through) => {
            if !hosts.iter().any(|host| host.id == through) {
                hosts.push(ssh.share_host(&through)?);
            }
            Some(through)
        }
        // On this computer: the device can only get there through it.
        None if matches!(host.to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "::1") => Some(THE_HOST.into()),
        None => None,
    };
    Ok(SharedDb { id, name, engine, host, port, username, database, tls, through, secret })
}

struct Offer {
    id: [u8; QUESTION - 1],
    until: Instant,
    waiting: Vec<u8>,
    parcel: Vec<u8>,
}

/// What waits on this computer, by the address of the device it is for.
#[derive(Default)]
pub struct Offers(Mutex<HashMap<Ipv4Addr, Offer>>);

#[cfg(not(target_os = "android"))]
impl Offers {
    /// Replaces what waited for the device before.
    pub fn put(&self, device: Ipv4Addr, mut parcel: Parcel) {
        let id = super::tunnel::random();
        parcel.offer = super::pairing::hex(&id);
        let waiting = serde_json::to_vec(&Some(Waiting { names: parcel.names() })).expect("plain data");
        let offer = Offer { id, until: Instant::now() + super::link::INVITE_FOR, waiting, parcel: serde_json::to_vec(&parcel).expect("plain data") };
        self.0.lock().unwrap().insert(device, offer);
    }

    pub fn drop_for(&self, device: Ipv4Addr) {
        self.0.lock().unwrap().remove(&device);
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    pub fn waits_for(&self, device: Ipv4Addr) -> bool {
        self.0.lock().unwrap().get(&device).is_some_and(|offer| Instant::now() < offer.until)
    }

    /// The answer to a device: JSON, `null` when nothing waits for it.
    pub(super) fn answer(&self, device: Ipv4Addr, question: &[u8; QUESTION]) -> Vec<u8> {
        let mut offers = self.0.lock().unwrap();
        offers.retain(|_, offer| Instant::now() < offer.until);
        match (question[0], offers.get(&device)) {
            (PEEK, Some(offer)) => offer.waiting.clone(),
            (TAKE, Some(offer)) => offer.parcel.clone(),
            (DONE, Some(offer)) if offer.id == question[1..] => {
                offers.remove(&device);
                b"null".to_vec()
            }
            _ => b"null".to_vec(),
        }
    }
}

/// `name`, or `name (2)` and so on when that is taken; at most 40 characters.
fn free_name(name: &str, taken: &[String]) -> String {
    (1..)
        .map(|n| {
            let end = if n == 1 { String::new() } else { format!(" ({n})") };
            name.chars().take(40 - end.len()).collect::<String>().trim_end().to_string() + &end
        })
        .find(|name| !taken.iter().any(|other| other.to_lowercase() == name.to_lowercase()))
        .expect("some number is free")
}

/// Save a parcel here. `from` is the key of the computer it came from, and `computer` its id here.
pub(super) fn unpack(
    parcel: &Parcel,
    from: &str,
    computer: &str,
    storage: &dyn Storage,
    ssh: &SshManager,
    db: &DbConnections,
    buckets: Option<&Buckets>,
) -> Result<Shared> {
    let mut known: BTreeMap<String, String> = match storage.read(FILE)? {
        Some(text) => serde_json::from_str(&text).map_err(|err| AppError::new("config_corrupt", format!("{FILE}: {err}")))?,
        None => BTreeMap::new(),
    };
    let mut done = Shared::default();
    let mut note = |known: &mut BTreeMap<String, String>, key: String, name: &str, result: Result<String>| match result {
        Ok(id) => {
            known.insert(key, id);
            done.count += 1;
        }
        Err(error) => done.skipped.push(Skipped { name: name.into(), error }),
    };
    for host in &parcel.hosts {
        let key = format!("{from}/ssh/{}", host.id);
        let saved = ssh.save_shared(host, known.get(&key).map(String::as_str), |name, taken| free_name(name, taken));
        note(&mut known, key, &host.name, saved);
    }
    for shared in &parcel.databases {
        let key = format!("{from}/db/{}", shared.id);
        let through = match shared.through.as_deref() {
            Some(THE_HOST) => Ok(Some(format!("{REMOTE_PREFIX}{computer}"))),
            Some(id) => known.get(&format!("{from}/ssh/{id}")).cloned().map(Some).ok_or_else(|| AppError::new("host_not_found", "its SSH host was not saved")),
            None => Ok(None),
        };
        let saved = through.and_then(|through| save_db(shared, through, known.get(&key), db, ssh));
        note(&mut known, key, &shared.name, saved);
    }
    for shared in &parcel.buckets {
        let key = format!("{from}/s3/{}", shared.id);
        let saved = match buckets {
            Some(buckets) => save_bucket(shared, known.get(&key), buckets),
            None => Err(AppError::new("share_bucket_desktop", "a computer needs to know where to put the drive")),
        };
        note(&mut known, key, &shared.name, saved);
    }
    let text = serde_json::to_string_pretty(&known).map_err(|err| AppError::new("io", err.to_string()))?;
    storage.write(FILE, &(text + "\n"))?;
    Ok(done)
}

fn save_db(shared: &SharedDb, through: Option<String>, known: Option<&String>, db: &DbConnections, ssh: &SshManager) -> Result<String> {
    let all = db.list()?;
    let same = |other: &&DbConnection| {
        (other.engine, &other.host, other.port, &other.username, &other.database, &other.ssh_host_id)
            == (shared.engine, &shared.host, shared.port, &shared.username, &shared.database, &through)
    };
    let id = all.iter().find(|other| Some(&other.id) == known).or_else(|| all.iter().find(same)).map(|other| other.id.clone());
    let taken: Vec<String> = all.iter().filter(|other| Some(&other.id) != id.as_ref()).map(|other| other.name.clone()).collect();
    let input = DbConnectionInput {
        id,
        name: free_name(&shared.name, &taken),
        engine: shared.engine,
        host: shared.host.clone(),
        port: shared.port,
        username: shared.username.clone(),
        database: shared.database.clone(),
        path: String::new(),
        ssh_host_id: through,
        tls: shared.tls,
        secret: Some(shared.secret.clone().unwrap_or_default()),
    };
    Ok(db.save(input, ssh)?.id)
}

fn save_bucket(shared: &SharedBucket, known: Option<&String>, buckets: &Buckets) -> Result<String> {
    let all = buckets.list()?;
    let found = all.iter().find(|other| Some(&other.id) == known);
    let same = || all.iter().find(|other| (&other.connection, &other.bucket, &other.prefix) == (&shared.connection, &shared.bucket, &shared.prefix));
    let id = found.or_else(same).map(|other| other.id.clone());
    let taken: Vec<String> = all.iter().filter(|other| Some(&other.id) != id.as_ref()).map(|other| other.name.clone()).collect();
    let input = BucketInput {
        id,
        name: free_name(&shared.name, &taken),
        connection: shared.connection.clone(),
        secret_access_key: Some(shared.secret.clone()),
        bucket: shared.bucket.clone(),
        prefix: shared.prefix.clone(),
    };
    Ok(buckets.save(input)?.id)
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;
    use crate::ssh::{SshAuth, SshHostInput};
    use crate::storage::FileStorage;
    use std::sync::Arc;

    struct Place {
        dir: std::path::PathBuf,
        storage: Arc<FileStorage>,
        ssh: SshManager,
        db: DbConnections,
        buckets: Buckets,
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn place() -> Place {
        let dir = std::env::temp_dir().join(format!("awan-share-{}", crate::random_hex(6)));
        let storage = Arc::new(FileStorage::new(&dir));
        let secrets = || Box::new(MemoryStore::default());
        Place {
            ssh: SshManager::with_storage(storage.clone(), None, secrets()),
            db: DbConnections::with_storage(storage.clone(), secrets()),
            buckets: Buckets::new(storage.clone(), secrets()),
            storage,
            dir,
        }
    }

    fn host(name: &str, auth: SshAuth, secret: &str) -> SshHostInput {
        let input = serde_json::json!({ "name": name, "host": "192.0.2.1", "port": 22, "username": "root", "auth": auth, "secret": secret });
        serde_json::from_value(input).unwrap()
    }

    fn db(name: &str, host: &str, through: Option<&str>) -> DbConnectionInput {
        let input = serde_json::json!({ "name": name, "engine": "mysql", "host": host, "port": 3306, "username": "app", "sshHostId": through, "secret": "db-pass" });
        serde_json::from_value(input).unwrap()
    }

    fn bucket(_: &str) -> Result<SharedBucket> {
        let connection = Connection { provider: "Cloudflare".into(), endpoint: "https://x.example.com".into(), access_key_id: "AK".into(), ..Connection::default() };
        Ok(SharedBucket { id: "d1".into(), name: "Foto".into(), connection, bucket: "foto".into(), prefix: String::new(), secret: "s3-pass".into() })
    }

    #[test]
    fn copies_arrive_whole_and_are_changed_when_shared_again() {
        let (laptop, phone) = (place(), place());
        let key = russh::keys::PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7; 32]));
        let text = key.to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap().to_string();
        let file = laptop.dir.join("id_test");
        std::fs::create_dir_all(&laptop.dir).unwrap();
        std::fs::write(&file, &text).unwrap();
        let by_password = laptop.ssh.save_host(host("Server", SshAuth::Password, "old")).unwrap().id;
        let mut other = host("Kunci", SshAuth::Key { key_path: file.display().to_string() }, "");
        other.host = "192.0.2.2".into();
        let by_key = laptop.ssh.save_host(other).unwrap().id;
        laptop.ssh.remember_fingerprint("192.0.2.2:22", "SHA256:x").unwrap();
        let tunnelled = laptop.db.save(db("Lewat", "10.0.0.5", Some(&by_key)), &laptop.ssh).unwrap().id;
        let direct = laptop.db.save(db("Langsung", "db.example.com", None), &laptop.ssh).unwrap().id;

        // The phone has another host of that name already.
        let mut own = host("Server", SshAuth::Password, "mine");
        own.host = "192.0.2.9".into();
        phone.ssh.save_host(own).unwrap();

        // The host a database goes through comes along without being picked.
        let selection = Selection { hosts: vec![by_password.clone(), "h-gone".into()], databases: vec![tunnelled, direct], buckets: vec!["d1".into()] };
        let send = || {
            let (parcel, skipped) = pack(&selection, &laptop.ssh, &laptop.db, bucket);
            assert_eq!(skipped.iter().map(|skipped| skipped.error.code.as_str()).collect::<Vec<_>>(), ["host_not_found"]);
            let parcel: Parcel = serde_json::from_slice(&serde_json::to_vec(&parcel).unwrap()).unwrap();
            let done = unpack(&parcel, "key", "c1", &*phone.storage, &phone.ssh, &phone.db, Some(&phone.buckets)).unwrap();
            assert_eq!((done.count, done.skipped.len()), (5, 0));
        };
        send();
        let names = |place: &Place| place.ssh.hosts().unwrap().into_iter().map(|host| host.name).collect::<Vec<_>>();
        assert_eq!(names(&phone), ["Server", "Server (2)", "Kunci"]);
        let find = |name: &str| phone.ssh.hosts().unwrap().into_iter().find(|host| host.name == name).unwrap();
        let copy = phone.ssh.share_host(&find("Kunci").id).unwrap();
        assert!(copy.key.unwrap() == ("id_test".into(), text) && copy.fingerprint.as_deref() == Some("SHA256:x"));
        assert_eq!(phone.ssh.saved_secret(&find("Server (2)").id).unwrap().as_deref(), Some("old"));
        let dbs = phone.db.list().unwrap();
        assert_eq!(dbs[0].ssh_host_id, Some(find("Kunci").id));
        assert_eq!((dbs[1].ssh_host_id.clone(), phone.db.password(&dbs[1].id).unwrap().as_deref()), (None, Some("db-pass")));
        assert_eq!(phone.buckets.list().unwrap()[0].bucket, "foto");

        // Changed and shared again: the same entries, with the new password.
        let mut changed = host("Server", SshAuth::Password, "new");
        changed.id = Some(by_password.clone());
        changed.port = 2222;
        laptop.ssh.save_host(changed).unwrap();
        send();
        assert_eq!(names(&phone), ["Server", "Server (2)", "Kunci"]);
        assert_eq!((find("Server (2)").port, phone.ssh.saved_secret(&find("Server (2)").id).unwrap().as_deref()), (2222, Some("new")));
        assert_eq!(phone.ssh.saved_secret(&find("Server").id).unwrap().as_deref(), Some("mine"));
        assert_eq!((phone.db.list().unwrap().len(), phone.buckets.list().unwrap().len()), (2, 1));
        // The files that are not encrypted hold no secret.
        for file in std::fs::read_dir(&phone.dir).unwrap() {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            assert!(!["db-pass", "s3-pass", "\"new\"", "PRIVATE KEY"].iter().any(|secret| text.contains(secret)), "{text}");
        }
    }

    #[test]
    fn an_offer_is_for_one_device_and_taken_once() {
        let offers = Offers::default();
        let (phone, other) = (Ipv4Addr::new(10, 77, 1, 1), Ipv4Addr::new(10, 77, 1, 2));
        let (parcel, _) = pack(&Selection { buckets: vec!["d1".into()], ..Selection::default() }, &place().ssh, &place().db, bucket);
        offers.put(phone, parcel);
        let ask = |device, op: u8, id: &str| {
            let mut question = [op; QUESTION];
            question[1..].copy_from_slice(&super::super::pairing::unhex::<16>(id).unwrap_or_default());
            String::from_utf8(offers.answer(device, &question)).unwrap()
        };
        assert_eq!([ask(other, PEEK, ""), ask(other, TAKE, "")], ["null", "null"]);
        assert_eq!(ask(phone, PEEK, ""), r#"{"names":["Foto"]}"#);
        let parcel: Parcel = serde_json::from_str(&ask(phone, TAKE, "")).unwrap();
        // Not saved yet, or another offer: it stays.
        ask(phone, DONE, "");
        assert!(offers.waits_for(phone) && !offers.waits_for(other));
        ask(phone, DONE, &parcel.offer);
        assert_eq!(ask(phone, TAKE, ""), "null");
        assert!(!offers.waits_for(phone));
    }
}
