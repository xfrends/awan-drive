//! Where the app keeps its settings: named JSON documents (`ssh_hosts.json`, `db_queries/<id>.json`
//! and so on). On the desktop each one is a file in the config folder; on Android they are rows of
//! one SQLite database in the app's private storage, next to the encrypted secrets.

use crate::error::{AppError, Result};
use crate::secrets::SecretStore;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqliteSynchronous};
use sqlx::{ConnectOptions, Row};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use tokio::runtime::Runtime;

pub trait Storage: Send + Sync {
    /// `None` when the document does not exist yet.
    fn read(&self, name: &str) -> Result<Option<String>>;
    /// Replaces the whole document; a crash never leaves half of one.
    fn write(&self, name: &str, text: &str) -> Result<()>;
    /// Removing a document that does not exist is not an error.
    fn remove(&self, name: &str) -> Result<()>;
}

/// Documents as files in a folder.
pub struct FileStorage {
    dir: PathBuf,
}

impl FileStorage {
    pub fn new(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf() }
    }
}

impl Storage for FileStorage {
    fn read(&self, name: &str) -> Result<Option<String>> {
        match fs::read_to_string(self.dir.join(name)) {
            Ok(text) => Ok(Some(text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(AppError::io(&format!("reading {name}"), err)),
        }
    }

    fn write(&self, name: &str, text: &str) -> Result<()> {
        let path = self.dir.join(name);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|err| AppError::io("creating the config folder", err))?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        // Queries hold data: only the user may read them.
        #[cfg(unix)]
        if name.starts_with("db_queries/") {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        options
            .open(&tmp)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|err| AppError::io(&format!("writing {name}"), err))?;
        fs::rename(&tmp, &path).map_err(|err| AppError::io(&format!("saving {name}"), err))
    }

    fn remove(&self, name: &str) -> Result<()> {
        match fs::remove_file(self.dir.join(name)) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(AppError::io(&format!("removing {name}"), err)),
            _ => Ok(()),
        }
    }
}

fn sqlite_error(err: sqlx::Error) -> AppError {
    AppError::new("storage", err.to_string())
}

type Job = Box<dyn FnOnce(&Runtime, &mut SqliteConnection) + Send>;

/// The app's own SQLite database. It lives on a thread of its own, so it can be used from
/// blocking code and from async code alike.
pub struct AppDatabase {
    jobs: Mutex<mpsc::Sender<Job>>,
}

impl AppDatabase {
    pub fn open(path: &Path) -> Result<Arc<Self>> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|err| AppError::io("creating the data folder", err))?;
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            // A saved host or password must survive the phone switching off right after.
            .synchronous(SqliteSynchronous::Full)
            .disable_statement_logging();
        let (jobs, queue) = mpsc::channel::<Job>();
        let (ready, opened) = mpsc::channel();
        std::thread::spawn(move || {
            let start = || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|err| AppError::io("starting the database", err))?;
                let connection = runtime.block_on(async {
                    let mut connection = options.connect().await?;
                    for sql in [
                        "CREATE TABLE IF NOT EXISTS documents (name TEXT PRIMARY KEY, body TEXT NOT NULL) WITHOUT ROWID",
                        "CREATE TABLE IF NOT EXISTS secrets (id TEXT PRIMARY KEY, sealed BLOB NOT NULL) WITHOUT ROWID",
                    ] {
                        sqlx::query(sql).execute(&mut connection).await?;
                    }
                    Ok::<_, sqlx::Error>(connection)
                });
                Ok::<_, AppError>((runtime, connection.map_err(sqlite_error)?))
            };
            match start() {
                Ok((runtime, mut connection)) => {
                    let _ = ready.send(Ok(()));
                    for job in queue {
                        job(&runtime, &mut connection);
                    }
                }
                Err(err) => {
                    let _ = ready.send(Err(err));
                }
            }
        });
        opened.recv().map_err(|err| AppError::new("storage", err.to_string()))??;
        Ok(Arc::new(Self { jobs: Mutex::new(jobs) }))
    }

    fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Runtime, &mut SqliteConnection) -> std::result::Result<T, sqlx::Error> + Send + 'static,
    ) -> Result<T> {
        let (answer, done) = mpsc::channel();
        let job: Job = Box::new(move |runtime, connection| {
            let _ = answer.send(work(runtime, connection));
        });
        let stopped = |detail: String| AppError::new("storage", detail);
        self.jobs.lock().unwrap().send(job).map_err(|err| stopped(err.to_string()))?;
        done.recv().map_err(|err| stopped(err.to_string()))?.map_err(sqlite_error)
    }
}

impl Storage for AppDatabase {
    fn read(&self, name: &str) -> Result<Option<String>> {
        let name = name.to_string();
        self.run(move |runtime, db| {
            runtime.block_on(sqlx::query_scalar("SELECT body FROM documents WHERE name = ?").bind(name).fetch_optional(db))
        })
    }

    fn write(&self, name: &str, text: &str) -> Result<()> {
        let (name, text) = (name.to_string(), text.to_string());
        self.run(move |runtime, db| {
            let sql = "INSERT INTO documents (name, body) VALUES (?, ?) ON CONFLICT (name) DO UPDATE SET body = excluded.body";
            runtime.block_on(sqlx::query(sql).bind(name).bind(text).execute(db)).map(|_| ())
        })
    }

    fn remove(&self, name: &str) -> Result<()> {
        let name = name.to_string();
        self.run(move |runtime, db| {
            runtime.block_on(sqlx::query("DELETE FROM documents WHERE name = ?").bind(name).execute(db)).map(|_| ())
        })
    }
}

/// Secrets in the app's database, each sealed with AES-256-GCM. The key is not in the database:
/// on Android it is wrapped by a key that never leaves the system's Keystore.
pub struct SqliteSecrets {
    db: Arc<AppDatabase>,
    key: LessSafeKey,
}

impl SqliteSecrets {
    pub fn new(db: Arc<AppDatabase>, key: &[u8; 32]) -> Self {
        let key = UnboundKey::new(&AES_256_GCM, key).expect("the key has the length AES-256 needs");
        Self { db, key: LessSafeKey::new(key) }
    }
}

impl SecretStore for SqliteSecrets {
    fn get(&self, id: &str) -> Result<String> {
        let row_id = id.to_string();
        let sealed: Option<Vec<u8>> = self.db.run(move |runtime, db| {
            let row = runtime.block_on(sqlx::query("SELECT sealed FROM secrets WHERE id = ?").bind(row_id).fetch_optional(db))?;
            row.map(|row| row.try_get(0)).transpose()
        })?;
        let mut sealed = sealed.ok_or_else(|| AppError::new("secret_missing", "no saved secret"))?;
        let unreadable = || AppError::new("keyring", "the saved secret cannot be read; enter it again");
        if sealed.len() < NONCE_LEN {
            return Err(unreadable());
        }
        let mut body = sealed.split_off(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(&sealed).map_err(|_| unreadable())?;
        // The id is authenticated too, so one entry's secret cannot stand in for another's.
        let plain = self.key.open_in_place(nonce, Aad::from(id.as_bytes()), &mut body).map_err(|_| unreadable())?;
        String::from_utf8(plain.to_vec()).map_err(|_| unreadable())
    }

    fn set(&self, id: &str, secret: &str) -> Result<()> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::getrandom(&mut nonce).map_err(|err| AppError::new("keyring", err.to_string()))?;
        let mut body = secret.as_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(id.as_bytes()), &mut body)
            .map_err(|_| AppError::new("keyring", "the secret could not be encrypted"))?;
        let sealed = [nonce.as_slice(), &body].concat();
        let id = id.to_string();
        self.db.run(move |runtime, db| {
            let sql = "INSERT INTO secrets (id, sealed) VALUES (?, ?) ON CONFLICT (id) DO UPDATE SET sealed = excluded.sealed";
            runtime.block_on(sqlx::query(sql).bind(id).bind(sealed).execute(db)).map(|_| ())
        })
    }

    fn delete(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.db.run(move |runtime, db| {
            runtime.block_on(sqlx::query("DELETE FROM secrets WHERE id = ?").bind(id).execute(db)).map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("awan-storage-{}", crate::random_hex(6)))
    }

    fn round_trip(storage: &dyn Storage) {
        assert_eq!(storage.read("a.json").unwrap(), None);
        storage.remove("a.json").unwrap();
        storage.write("a.json", "satu").unwrap();
        storage.write("a.json", "dua").unwrap();
        storage.write("db_queries/x.json", "tiga").unwrap();
        assert_eq!(storage.read("a.json").unwrap().as_deref(), Some("dua"));
        storage.remove("a.json").unwrap();
        assert_eq!(storage.read("a.json").unwrap(), None);
        assert_eq!(storage.read("db_queries/x.json").unwrap().as_deref(), Some("tiga"));
    }

    #[test]
    fn files_and_sqlite_behave_alike() {
        let dir = temp_dir();
        round_trip(&FileStorage::new(&dir));
        round_trip(&*AppDatabase::open(&dir.join("awan.db")).unwrap());
        // Windows keeps a folder whose database is only just being closed.
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sqlite_keeps_everything_after_a_restart() {
        let dir = temp_dir();
        let path = dir.join("awan.db");
        let key = [7u8; 32];
        {
            let db = AppDatabase::open(&path).unwrap();
            db.write("ssh_hosts.json", "{}").unwrap();
            let secrets = SqliteSecrets::new(db, &key);
            secrets.set("ssh-h1", "rahasia-sekali").unwrap();
            secrets.set("ssh-h2", "").unwrap();
        }
        let db = AppDatabase::open(&path).unwrap();
        assert_eq!(db.read("ssh_hosts.json").unwrap().as_deref(), Some("{}"));
        let secrets = SqliteSecrets::new(db.clone(), &key);
        assert_eq!(secrets.get("ssh-h1").unwrap(), "rahasia-sekali");
        assert_eq!(secrets.get("ssh-h2").unwrap(), "");
        assert_eq!(SqliteSecrets::new(db, &[8u8; 32]).get("ssh-h1").unwrap_err().code, "keyring");
        secrets.delete("ssh-h1").unwrap();
        assert_eq!(secrets.get("ssh-h1").unwrap_err().code, "secret_missing");
        // The plain text is in none of the database's files.
        secrets.set("ssh-h3", "rahasia-sekali").unwrap();
        for entry in fs::read_dir(&dir).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(14).any(|window| window == b"rahasia-sekali"));
        }
        // Windows keeps a folder whose database is only just being closed.
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn usable_from_async_code() {
        let dir = temp_dir();
        let db = AppDatabase::open(&dir.join("awan.db")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(async { db.write("a.json", "x").unwrap() });
        assert_eq!(db.read("a.json").unwrap().as_deref(), Some("x"));
        // Windows keeps a folder whose database is only just being closed.
        let _ = fs::remove_dir_all(dir);
    }
}
