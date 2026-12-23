//! Queries kept per connection: the ones the user saved, and what was run (the history). One file
//! per connection, in the config folder and readable by the user only: queries hold data.

use crate::error::{AppError, Result};
use crate::random_hex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const HISTORY_LIMIT: usize = 500;
/// Longer SQL (a pasted dump) is not kept in the history.
const HISTORY_SQL_LIMIT: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedQuery {
    pub id: String,
    pub name: String,
    pub sql: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    /// When it was run, in milliseconds since 1970.
    pub at: u64,
    pub sql: String,
    pub ok: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Queries {
    pub saved: Vec<SavedQuery>,
    /// Newest first.
    pub history: Vec<HistoryEntry>,
    pub history_off: bool,
}

pub struct DbQueries {
    dir: PathBuf,
    lock: Mutex<()>,
}

/// SQL that sets a password stays out of the history.
fn sets_password(sql: &str) -> bool {
    let upper = sql.to_ascii_uppercase();
    upper.contains("PASSWORD") || upper.contains("IDENTIFIED")
}

impl DbQueries {
    pub fn new(config_dir: &Path) -> Self {
        Self { dir: config_dir.join("db_queries"), lock: Mutex::new(()) }
    }

    fn path(&self, connection_id: &str) -> Result<PathBuf> {
        if connection_id.is_empty() || !connection_id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(AppError::invalid("the connection is not valid"));
        }
        Ok(self.dir.join(format!("{connection_id}.json")))
    }

    pub fn get(&self, connection_id: &str) -> Result<Queries> {
        match fs::read_to_string(self.path(connection_id)?) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| AppError::new("config_corrupt", format!("db_queries/{connection_id}.json: {err}"))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Queries::default()),
            Err(err) => Err(AppError::io("reading the saved queries", err)),
        }
    }

    fn change<T>(&self, connection_id: &str, change: impl FnOnce(&mut Queries) -> Result<T>) -> Result<T> {
        let _guard = self.lock.lock().unwrap();
        let mut queries = self.get(connection_id)?;
        let done = change(&mut queries)?;
        let path = self.path(connection_id)?;
        let text = serde_json::to_string(&queries).map_err(|err| AppError::new("io", err.to_string()))?;
        let save = || {
            fs::create_dir_all(&self.dir)?;
            let tmp = path.with_extension("json.tmp");
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&tmp)?.write_all(text.as_bytes())?;
            fs::rename(&tmp, &path)
        };
        save().map_err(|err| AppError::io("saving the queries", err))?;
        Ok(done)
    }

    /// Save a query under a name; `id` replaces the one saved before.
    pub fn save(&self, connection_id: &str, id: Option<&str>, name: &str, sql: &str) -> Result<SavedQuery> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(AppError::invalid("the name is not valid"));
        }
        self.change(connection_id, |queries| {
            if queries.saved.iter().any(|other| Some(other.id.as_str()) != id && other.name.to_lowercase() == name.to_lowercase()) {
                return Err(AppError::new("db_query_name_taken", name));
            }
            let query = SavedQuery { id: id.map(str::to_string).unwrap_or_else(|| random_hex(6)), name: name.into(), sql: sql.into() };
            match queries.saved.iter_mut().find(|other| other.id == query.id) {
                Some(old) => *old = query.clone(),
                None => queries.saved.push(query.clone()),
            }
            queries.saved.sort_by_key(|each| each.name.to_lowercase());
            Ok(query)
        })
    }

    pub fn delete(&self, connection_id: &str, id: &str) -> Result<()> {
        self.change(connection_id, |queries| {
            queries.saved.retain(|query| query.id != id);
            Ok(())
        })
    }

    pub fn record(&self, connection_id: &str, sql: &str, ok: bool, elapsed_ms: u64) -> Result<()> {
        let sql = sql.trim();
        if sql.len() > HISTORY_SQL_LIMIT || sets_password(sql) || self.get(connection_id)?.history_off {
            return Ok(());
        }
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_millis() as u64).unwrap_or(0);
        self.change(connection_id, |queries| {
            // Running the same thing again moves it up.
            queries.history.retain(|entry| entry.sql != sql);
            queries.history.insert(0, HistoryEntry { at, sql: sql.into(), ok, elapsed_ms });
            queries.history.truncate(HISTORY_LIMIT);
            Ok(())
        })
    }

    pub fn clear_history(&self, connection_id: &str) -> Result<()> {
        self.change(connection_id, |queries| {
            queries.history.clear();
            Ok(())
        })
    }

    pub fn set_history(&self, connection_id: &str, on: bool) -> Result<()> {
        self.change(connection_id, |queries| {
            queries.history_off = !on;
            Ok(())
        })
    }

    /// Forget everything about a connection that was deleted.
    pub fn forget(&self, connection_id: &str) -> Result<()> {
        let _guard = self.lock.lock().unwrap();
        match fs::remove_file(self.path(connection_id)?) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(AppError::io("removing the saved queries", err)),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_are_kept_per_connection() {
        let dir = std::env::temp_dir().join(format!("awan-queries-{}", random_hex(6)));
        let store = DbQueries::new(&dir);
        assert_eq!(store.get("d1").unwrap(), Queries::default());
        let saved = store.save("d1", None, " Stok ", "SELECT 1").unwrap();
        assert_eq!(saved.name, "Stok");
        assert_eq!(store.save("d1", None, "stok", "SELECT 2").unwrap_err().code, "db_query_name_taken");
        store.save("d1", Some(&saved.id), "Stok", "SELECT 3").unwrap();
        store.record("d1", "SELECT 1", true, 5).unwrap();
        store.record("d1", "SELECT 2", false, 5).unwrap();
        store.record("d1", " SELECT 1 ", true, 7).unwrap();
        store.record("d1", "ALTER USER x IDENTIFIED BY 'secret'", true, 1).unwrap();
        store.record("d1", "alter role x password 'secret'", true, 1).unwrap();
        let now = store.get("d1").unwrap();
        assert_eq!(now.saved.iter().map(|query| query.sql.as_str()).collect::<Vec<_>>(), ["SELECT 3"]);
        assert_eq!(now.history.iter().map(|entry| (entry.sql.as_str(), entry.elapsed_ms)).collect::<Vec<_>>(), [("SELECT 1", 7), ("SELECT 2", 5)]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join("db_queries/d1.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        store.set_history("d1", false).unwrap();
        store.record("d1", "SELECT 9", true, 1).unwrap();
        assert_eq!(store.get("d1").unwrap().history.len(), 2);
        store.clear_history("d1").unwrap();
        store.delete("d1", &saved.id).unwrap();
        assert_eq!(store.get("d1").unwrap(), Queries { history_off: true, ..Queries::default() });
        assert_eq!(store.get("d2").unwrap(), Queries::default());
        assert!(store.get("../x").is_err());
        store.forget("d1").unwrap();
        store.forget("d1").unwrap();
        assert_eq!(store.get("d1").unwrap(), Queries::default());
        fs::remove_dir_all(dir).unwrap();
    }
}
