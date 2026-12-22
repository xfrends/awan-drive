//! The saved connections: `db_connections.json`, and their passwords in the keyring.

use crate::error::{AppError, Result};
use crate::random_hex;
use crate::secrets::SecretStore;
use crate::ssh::{Protocol, SshManager};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Engine {
    /// MariaDB or MySQL.
    Mysql,
    Postgres,
    Sqlite,
}

impl Engine {
    pub fn default_port(self) -> u16 {
        match self {
            Engine::Mysql => 3306,
            Engine::Postgres => 5432,
            Engine::Sqlite => 0,
        }
    }
}

/// Encryption between the app and a MariaDB or PostgreSQL server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tls {
    Off,
    /// TLS when the server offers it.
    #[default]
    Prefer,
    /// TLS or no connection (the certificate is not checked: servers mostly have their own).
    Require,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbConnection {
    pub id: String,
    pub name: String,
    pub engine: Engine,
    /// MariaDB / PostgreSQL: the server, as seen from the SSH host when going through one.
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    /// The database to start in; empty means the server's default.
    #[serde(default)]
    pub database: String,
    /// SQLite: the database file.
    #[serde(default)]
    pub path: String,
    /// A saved SSH host to go through.
    #[serde(default)]
    pub ssh_host_id: Option<String>,
    #[serde(default)]
    pub tls: Tls,
}

/// What the connection dialog sends.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbConnectionInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub engine: Engine,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub ssh_host_id: Option<String>,
    #[serde(default)]
    pub tls: Tls,
    /// The password. `None` keeps the saved one; an empty string removes it.
    #[serde(default)]
    pub secret: Option<String>,
}

fn bad_text(text: &str, max: usize) -> bool {
    text.is_empty() || text != text.trim() || text.chars().count() > max || text.chars().any(|c| c.is_control())
}

impl DbConnection {
    pub fn validate(&self) -> Result<()> {
        if bad_text(&self.name, 40) {
            return Err(AppError::invalid("connection name is not valid"));
        }
        match self.engine {
            Engine::Sqlite => {
                if self.path.is_empty() || !Path::new(&self.path).is_absolute() || self.path.chars().any(|c| c.is_control()) {
                    return Err(AppError::invalid("the database file must be an absolute path"));
                }
                if self.ssh_host_id.is_some() {
                    return Err(AppError::invalid("SQLite files are opened on this computer only"));
                }
            }
            Engine::Mysql | Engine::Postgres => {
                if bad_text(&self.host, 253) || self.host.chars().any(char::is_whitespace) {
                    return Err(AppError::invalid("host address is not valid"));
                }
                if self.port == 0 {
                    return Err(AppError::invalid("port is not valid"));
                }
                if bad_text(&self.username, 128) {
                    return Err(AppError::invalid("username is not valid"));
                }
                if self.database.chars().any(|c| c.is_control()) || self.database.len() > 128 {
                    return Err(AppError::invalid("database name is not valid"));
                }
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct ConnectionsFile {
    version: u32,
    connections: Vec<DbConnection>,
}

/// The saved connections and their passwords.
pub struct DbConnections {
    path: PathBuf,
    lock: Mutex<()>,
    secrets: Box<dyn SecretStore>,
}

fn secret_id(id: &str) -> String {
    format!("db-{id}")
}

impl DbConnections {
    pub fn new(config_dir: &Path, secrets: Box<dyn SecretStore>) -> Self {
        Self { path: config_dir.join("db_connections.json"), lock: Mutex::new(()), secrets }
    }

    pub fn list(&self) -> Result<Vec<DbConnection>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(AppError::io("reading db_connections.json", err)),
        };
        let file: ConnectionsFile =
            serde_json::from_str(&text).map_err(|err| AppError::new("config_corrupt", format!("db_connections.json: {err}")))?;
        Ok(file.connections)
    }

    fn save_all(&self, connections: &[DbConnection]) -> Result<()> {
        let file = ConnectionsFile { version: 1, connections: connections.to_vec() };
        let text = serde_json::to_string_pretty(&file).map_err(|err| AppError::new("io", err.to_string()))?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(|err| AppError::io("creating the config folder", err))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, text + "\n").map_err(|err| AppError::io("writing db_connections.json", err))?;
        fs::rename(&tmp, &self.path).map_err(|err| AppError::io("saving db_connections.json", err))
    }

    pub fn get(&self, id: &str) -> Result<DbConnection> {
        self.list()?
            .into_iter()
            .find(|connection| connection.id == id)
            .ok_or_else(|| AppError::new("db_not_found", "the connection no longer exists"))
    }

    /// The saved password, or none.
    pub fn password(&self, id: &str) -> Result<Option<String>> {
        match self.secrets.get(&secret_id(id)) {
            Ok(secret) => Ok(Some(secret)),
            Err(err) if err.code == "secret_missing" => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// The connection an input describes, with the password to use (the typed one, or the saved
    /// one when it was left out).
    pub fn resolve(&self, input: &DbConnectionInput) -> Result<(DbConnection, Option<String>)> {
        let connection = DbConnection {
            id: input.id.clone().unwrap_or_default(),
            name: input.name.clone(),
            engine: input.engine,
            host: input.host.clone(),
            port: input.port,
            username: input.username.clone(),
            database: input.database.clone(),
            path: input.path.clone(),
            ssh_host_id: input.ssh_host_id.clone().filter(|id| !id.is_empty()),
            tls: input.tls,
        };
        let password = match (&input.secret, &input.id) {
            (Some(secret), _) => Some(secret.clone()).filter(|secret| !secret.is_empty()),
            (None, Some(id)) => self.password(id)?,
            (None, None) => None,
        };
        Ok((connection, password))
    }

    pub fn save(&self, input: DbConnectionInput, ssh: &SshManager) -> Result<DbConnection> {
        let _guard = self.lock.lock().unwrap();
        let mut all = self.list()?;
        let (mut connection, _) = self.resolve(&input)?;
        if connection.engine == Engine::Sqlite {
            connection.host.clear();
            connection.port = 0;
            connection.username.clear();
            connection.database.clear();
            connection.ssh_host_id = None;
        } else {
            connection.path.clear();
        }
        connection.validate()?;
        if let Some(host_id) = &connection.ssh_host_id {
            if ssh.host(host_id)?.protocol != Protocol::Ssh {
                return Err(AppError::new("host_not_ssh", "an FTP host cannot carry a tunnel"));
            }
        }
        let index = match &input.id {
            Some(id) => Some(
                all.iter()
                    .position(|existing| existing.id == *id)
                    .ok_or_else(|| AppError::new("db_not_found", "the connection no longer exists"))?,
            ),
            None => None,
        };
        if index.is_none() {
            connection.id = format!("d{}", random_hex(6));
        }
        let taken = all
            .iter()
            .any(|other| other.id != connection.id && other.name.eq_ignore_ascii_case(&connection.name));
        if taken {
            return Err(AppError::new("db_name_taken", "another connection already has this name"));
        }
        match input.secret.as_deref() {
            Some("") => self.secrets.delete(&secret_id(&connection.id))?,
            Some(secret) => self.secrets.set(&secret_id(&connection.id), secret)?,
            None => {}
        }
        match index {
            Some(index) => all[index] = connection.clone(),
            None => all.push(connection.clone()),
        }
        self.save_all(&all)?;
        Ok(connection)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let _guard = self.lock.lock().unwrap();
        let mut all = self.list()?;
        let before = all.len();
        all.retain(|connection| connection.id != id);
        if all.len() == before {
            return Err(AppError::new("db_not_found", "the connection no longer exists"));
        }
        self.save_all(&all)?;
        self.secrets.delete(&secret_id(id))
    }
}
