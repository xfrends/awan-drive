//! Database connections (MariaDB/MySQL, PostgreSQL, SQLite) and the sessions of database
//! windows: browsing databases and tables, a table's structure and rows, changing rows, and
//! running SQL.
//!
//! Connections live in `db_connections.json`; their passwords in the OS keyring under
//! `db-<id>`. A MariaDB or PostgreSQL connection may go through a saved SSH host: the app logs
//! in like a terminal (same server key checks) and forwards a loopback port to the database
//! through the SSH connection.
//!
//! Safe mode: every change runs inside a transaction the app opens with `BEGIN` and leaves open
//! until the user commits or rolls back. Each change runs inside a savepoint of its own, so a
//! failed change is undone alone and the transaction stays usable (PostgreSQL would otherwise
//! refuse everything until a rollback). Without safe mode, each change commits by itself.
//!
//! Values reach the window as text: reads run as plain SQL (text protocol on MySQL and
//! PostgreSQL), so any column type shows as the server spells it. Changes bind every value as a
//! parameter; PostgreSQL casts it to the column's type. Identifiers are always quoted.

use crate::error::{AppError, Result};
use crate::random_hex;
use crate::secrets::SecretStore;
use crate::ssh::{Client, Protocol, SshManager};
use russh::client;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlRow, MySqlSslMode};
use sqlx::postgres::{PgConnectOptions, PgConnection, PgRow, PgSslMode};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteRow};
use sqlx::{AssertSqlSafe, Column, ConnectOptions, Connection, Either, Row, TypeInfo, ValueRef};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::Mutex as AsyncMutex;

/// How long connecting (and the SSH login before it) may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Rows a query result keeps; the rest are left out (and the result says so).
pub const QUERY_ROW_LIMIT: usize = 1000;
/// Bytes of a binary value shown (as hex).
const BINARY_PREVIEW: usize = 32;

// ---------- Saved connections ----------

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

// ---------- What the window sees ----------

/// A table or view.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRef {
    /// MariaDB: the database; PostgreSQL: the schema; SQLite: the attached database (`main`).
    pub schema: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    #[serde(flatten)]
    pub table: TableRef,
    pub is_view: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    /// The type as the server spells it (`varchar(64)`, `integer`, ...).
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub primary_key: bool,
    /// Anything else worth knowing (`auto_increment`, ...).
    pub extra: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub definition: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Structure {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
}

/// Rows of a result. Each value is `null`, a string, or `{"binary": <bytes>, "hex": <start>}`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Json>>,
    /// More rows exist than were kept.
    pub truncated: bool,
    /// For a statement that changes rows: how many.
    pub rows_affected: Option<u64>,
}

/// The transaction state of a session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TxState {
    pub safe_mode: bool,
    /// A transaction is open (in safe mode, opened by the app).
    pub open: bool,
    /// Changes made in it, not yet committed.
    pub pending: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryOutcome {
    pub results: Vec<ResultSet>,
    pub elapsed_ms: u64,
    /// MariaDB committed the open transaction by itself (DDL statements do).
    pub implicit_commit: bool,
    pub tx: TxState,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbOpened {
    pub session_id: String,
    pub engine: Engine,
    pub server_version: String,
    pub databases: Vec<String>,
    /// The database in use, when there is one.
    pub current: Option<String>,
    pub tx: TxState,
}

/// One cell of a row change: the column, and its value (`None` is NULL).
#[derive(Debug, Clone, Deserialize)]
pub struct CellValue {
    pub column: String,
    pub value: Option<String>,
}

// ---------- Connections to servers ----------

enum Conn {
    My(MySqlConnection),
    Pg(PgConnection),
    Lite(SqliteConnection),
}

/// Run `$body` with `$c` bound to the driver's connection, whichever it is.
macro_rules! each {
    ($conn:expr, $c:ident => $body:expr) => {
        match $conn {
            Conn::My($c) => $body,
            Conn::Pg($c) => $body,
            Conn::Lite($c) => $body,
        }
    };
}

fn db_error(err: sqlx::Error) -> AppError {
    match &err {
        sqlx::Error::Database(db) => {
            let code = db.code().map(|code| code.into_owned()).unwrap_or_default();
            let auth = matches!(code.as_str(), "28P01" | "28000" | "1045" | "1044" | "1698");
            let text = if code.is_empty() { db.message().to_string() } else { format!("{} [{code}]", db.message()) };
            AppError::new(if auth { "db_auth" } else { "db_error" }, text)
        }
        sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut => AppError::new("db_connect", err.to_string()),
        sqlx::Error::Tls(_) => AppError::new("db_tls", err.to_string()),
        _ => AppError::new("db_error", err.to_string()),
    }
}

fn hex_preview(bytes: &[u8]) -> Json {
    let hex: String = bytes.iter().take(BINARY_PREVIEW).map(|byte| format!("{byte:02x}")).collect();
    serde_json::json!({ "binary": bytes.len(), "hex": hex })
}

/// Values of a row as the window shows them.
trait Cells {
    fn cell(&self, index: usize) -> Json;

    fn text(&self, index: usize) -> Option<String> {
        match self.cell(index) {
            Json::String(text) => Some(text),
            _ => None,
        }
    }
}

impl Cells for MySqlRow {
    fn cell(&self, index: usize) -> Json {
        match self.try_get_raw(index) {
            Ok(value) if value.is_null() => Json::Null,
            Ok(_) => match self.try_get_unchecked::<String, _>(index) {
                Ok(text) => Json::String(text),
                Err(_) => self.try_get_unchecked::<Vec<u8>, _>(index).map(|bytes| hex_preview(&bytes)).unwrap_or(Json::Null),
            },
            Err(_) => Json::Null,
        }
    }
}

impl Cells for PgRow {
    fn cell(&self, index: usize) -> Json {
        match self.try_get_raw(index) {
            Ok(value) if value.is_null() => Json::Null,
            // Plain SQL comes back as text, whatever the type (bytea as `\x...`).
            Ok(_) => self.try_get_unchecked::<String, _>(index).map(Json::String).unwrap_or(Json::Null),
            Err(_) => Json::Null,
        }
    }
}

impl Cells for SqliteRow {
    fn cell(&self, index: usize) -> Json {
        let Ok(value) = self.try_get_raw(index) else { return Json::Null };
        if value.is_null() {
            return Json::Null;
        }
        // SQLite values carry their own type, whatever the column says.
        let kind = value.type_info().name().to_ascii_uppercase();
        match kind.as_str() {
            "INTEGER" => self.try_get_unchecked::<i64, _>(index).map(|n| Json::String(n.to_string())).unwrap_or(Json::Null),
            "REAL" => self.try_get_unchecked::<f64, _>(index).map(|n| Json::String(n.to_string())).unwrap_or(Json::Null),
            "BLOB" => self.try_get_unchecked::<Vec<u8>, _>(index).map(|bytes| hex_preview(&bytes)).unwrap_or(Json::Null),
            _ => match self.try_get_unchecked::<String, _>(index) {
                Ok(text) => Json::String(text),
                Err(_) => self.try_get_unchecked::<Vec<u8>, _>(index).map(|bytes| hex_preview(&bytes)).unwrap_or(Json::Null),
            },
        }
    }
}

fn column_names<R: Row>(row: &R) -> Vec<String> {
    row.columns().iter().map(|column| column.name().to_string()).collect()
}

/// An SSH connection carrying a loopback port to the database server.
struct Tunnel {
    port: u16,
    ssh: Arc<client::Handle<Client>>,
    forward: tokio::task::JoinHandle<()>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.forward.abort();
        let ssh = self.ssh.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = ssh.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            });
        }
    }
}

async fn open_tunnel(ssh: &SshManager, host_id: &str, trust_new: bool, target_host: &str, target_port: u16) -> Result<Tunnel> {
    let handle = Arc::new(ssh.connect(host_id, trust_new).await?);
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|err| AppError::io("opening the tunnel", err))?;
    let port = listener.local_addr().map_err(|err| AppError::io("opening the tunnel", err))?.port();
    let (forward_ssh, host) = (handle.clone(), target_host.to_string());
    let forward = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (ssh, host) = (forward_ssh.clone(), host.clone());
            tokio::spawn(async move {
                let Ok(channel) = ssh.channel_open_direct_tcpip(host, u32::from(target_port), "127.0.0.1", u32::from(port)).await else {
                    return;
                };
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
            });
        }
    });
    Ok(Tunnel { port, ssh: handle, forward })
}

/// Connect to `database` (or the connection's default), through the tunnel when there is one.
async fn connect(connection: &DbConnection, password: Option<&str>, tunnel: Option<&Tunnel>, database: Option<&str>) -> Result<Conn> {
    let (host, port) = match tunnel {
        Some(tunnel) => ("127.0.0.1".to_string(), tunnel.port),
        None => (connection.host.clone(), connection.port),
    };
    let database = database.map(str::to_string).unwrap_or_else(|| connection.database.clone());
    let connecting = async {
        Ok::<_, AppError>(match connection.engine {
            Engine::Mysql => {
                let mut options = MySqlConnectOptions::new()
                    .host(&host)
                    .port(port)
                    .username(&connection.username)
                    .ssl_mode(match connection.tls {
                        Tls::Off => MySqlSslMode::Disabled,
                        Tls::Prefer => MySqlSslMode::Preferred,
                        Tls::Require => MySqlSslMode::Required,
                    })
                    .disable_statement_logging();
                if let Some(password) = password {
                    options = options.password(password);
                }
                if !database.is_empty() {
                    options = options.database(&database);
                }
                Conn::My(options.connect().await.map_err(db_error)?)
            }
            Engine::Postgres => {
                let mut options = PgConnectOptions::new_without_pgpass()
                    .host(&host)
                    .port(port)
                    .username(&connection.username)
                    .ssl_mode(match connection.tls {
                        Tls::Off => PgSslMode::Disable,
                        Tls::Prefer => PgSslMode::Prefer,
                        Tls::Require => PgSslMode::Require,
                    })
                    .application_name("Awan Drive")
                    .disable_statement_logging();
                if let Some(password) = password {
                    options = options.password(password);
                }
                if !database.is_empty() {
                    options = options.database(&database);
                }
                Conn::Pg(options.connect().await.map_err(db_error)?)
            }
            Engine::Sqlite => {
                if !Path::new(&connection.path).is_file() {
                    return Err(AppError::new("db_file_missing", connection.path.clone()));
                }
                let options = SqliteConnectOptions::new()
                    .filename(&connection.path)
                    .create_if_missing(false)
                    .foreign_keys(true)
                    .disable_statement_logging();
                Conn::Lite(options.connect().await.map_err(db_error)?)
            }
        })
    };
    tokio::time::timeout(CONNECT_TIMEOUT, connecting)
        .await
        .map_err(|_| AppError::new("db_timeout", format!("{host}:{port} did not answer in time")))?
}

// ---------- SQL text ----------

fn quote(engine: Engine, identifier: &str) -> String {
    match engine {
        Engine::Mysql => format!("`{}`", identifier.replace('`', "``")),
        Engine::Postgres | Engine::Sqlite => format!("\"{}\"", identifier.replace('"', "\"\"")),
    }
}

fn qualified(engine: Engine, table: &TableRef) -> String {
    if table.schema.is_empty() {
        quote(engine, &table.name)
    } else {
        format!("{}.{}", quote(engine, &table.schema), quote(engine, &table.name))
    }
}

/// The `n`th parameter (from 1); PostgreSQL casts it to `cast` (a column type).
fn param(engine: Engine, n: usize, cast: Option<&str>) -> String {
    match (engine, cast) {
        (Engine::Postgres, Some(cast)) => format!("CAST(${n} AS {cast})"),
        (Engine::Postgres, None) => format!("${n}"),
        _ => "?".to_string(),
    }
}

/// What one statement of a batch does, for safe mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    Read,
    Write,
    /// Changes the schema; MariaDB commits the open transaction first.
    Ddl,
    Begin,
    /// COMMIT, ROLLBACK, END.
    Finish,
}

/// Split SQL into statements on `;`, outside quotes, comments and PostgreSQL `$tag$` strings.
pub fn split_statements(sql: &str) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\'' | '"' | '`' => {
                current.push(c);
                i += 1;
                while i < chars.len() {
                    current.push(chars[i]);
                    if chars[i] == '\\' && c == '\'' && i + 1 < chars.len() {
                        current.push(chars[i + 1]);
                        i += 2;
                        continue;
                    }
                    if chars[i] == c {
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            '-' if next == Some('-') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
                current.push(' ');
            }
            '$' => {
                // A dollar-quoted string: `$$...$$` or `$tag$...$tag$`.
                let tag_end = chars[i + 1..].iter().position(|&ch| !(ch.is_alphanumeric() || ch == '_')).map(|p| i + 1 + p);
                match tag_end {
                    Some(end) if chars[end] == '$' => {
                        let tag: String = chars[i..=end].iter().collect();
                        current.push_str(&tag);
                        i = end + 1;
                        let rest: String = chars[i..].iter().collect();
                        match rest.find(&tag) {
                            Some(found) => {
                                let body: String = rest.chars().take(rest[..found].chars().count()).collect();
                                current.push_str(&body);
                                current.push_str(&tag);
                                i += body.chars().count() + tag.chars().count();
                            }
                            None => {
                                current.push_str(&rest);
                                i = chars.len();
                            }
                        }
                    }
                    _ => {
                        current.push(c);
                        i += 1;
                    }
                }
            }
            ';' => {
                if !current.trim().is_empty() {
                    statements.push(current.trim().to_string());
                }
                current.clear();
                i += 1;
            }
            _ => {
                current.push(c);
                i += 1;
            }
        }
    }
    if !current.trim().is_empty() {
        statements.push(current.trim().to_string());
    }
    statements
}

pub fn statement_kind(statement: &str) -> StatementKind {
    let words: Vec<String> = statement
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|word| !word.is_empty())
        .take(2)
        .map(str::to_ascii_uppercase)
        .collect();
    let first = words.first().map(String::as_str).unwrap_or("");
    let second = words.get(1).map(String::as_str).unwrap_or("");
    match first {
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "VALUES" | "TABLE" | "PRAGMA" | "USE" | "SET" => StatementKind::Read,
        "WITH" => {
            let upper = statement.to_ascii_uppercase();
            let writes = ["INSERT ", "UPDATE ", "DELETE ", "MERGE "].iter().any(|word| upper.contains(word));
            if writes { StatementKind::Write } else { StatementKind::Read }
        }
        "BEGIN" if !second.is_empty() && !matches!(second, "TRANSACTION" | "WORK" | "DEFERRED" | "IMMEDIATE" | "EXCLUSIVE") => StatementKind::Write,
        "BEGIN" | "START" => StatementKind::Begin,
        "COMMIT" | "ROLLBACK" | "END" | "ABORT" if second != "TO" => StatementKind::Finish,
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "GRANT" | "REVOKE" => StatementKind::Ddl,
        _ => StatementKind::Write,
    }
}

// ---------- Sessions ----------

struct DbSession {
    connection: DbConnection,
    password: Option<String>,
    tunnel: Option<Tunnel>,
    conn: Conn,
    tx: TxState,
    /// PostgreSQL: the database this connection is to (switching means reconnecting).
    database: Option<String>,
}

type Shared = Arc<AsyncMutex<DbSession>>;

struct Entry {
    owner: String,
    session: Shared,
    runtime: tokio::runtime::Handle,
}

/// Open database windows' sessions.
#[derive(Default)]
pub struct DbSessions {
    sessions: Mutex<HashMap<String, Entry>>,
}

/// Rows of a prepared query with string parameters, as text (metadata queries).
macro_rules! text_rows {
    ($c:expr, $sql:expr, $binds:expr) => {{
        let mut query = sqlx::query(AssertSqlSafe($sql.to_string()));
        for bind in $binds {
            query = query.bind(bind.to_string());
        }
        let rows = query.fetch_all(&mut *$c).await.map_err(db_error)?;
        rows.iter().map(|row| (0..row.len()).map(|i| row.text(i)).collect::<Vec<_>>()).collect::<Vec<_>>()
    }};
}

/// Every result of plain SQL (any number of statements), keeping up to `limit` rows each.
macro_rules! raw_results {
    ($c:expr, $sql:expr, $limit:expr) => {{
        use futures_util::StreamExt;
        let mut results: Vec<ResultSet> = Vec::new();
        let mut current = ResultSet::default();
        let mut stream = sqlx::raw_sql(AssertSqlSafe($sql.to_string())).fetch_many(&mut *$c);
        let mut failure = None;
        while let Some(item) = stream.next().await {
            match item {
                Ok(Either::Left(done)) => {
                    if current.columns.is_empty() && current.rows.is_empty() {
                        current.rows_affected = Some(done.rows_affected());
                    }
                    results.push(std::mem::take(&mut current));
                }
                Ok(Either::Right(row)) => {
                    if current.columns.is_empty() {
                        current.columns = column_names(&row);
                    }
                    if current.rows.len() < $limit {
                        current.rows.push((0..row.len()).map(|i| row.cell(i)).collect());
                    } else {
                        current.truncated = true;
                    }
                }
                Err(err) => {
                    failure = Some(db_error(err));
                    break;
                }
            }
        }
        drop(stream);
        if !current.columns.is_empty() || !current.rows.is_empty() {
            results.push(current);
        }
        match failure {
            Some(err) => Err(err),
            None => Ok::<_, AppError>(results),
        }
    }};
}

impl DbSession {
    fn engine(&self) -> Engine {
        self.connection.engine
    }

    async fn raw(&mut self, sql: &str, limit: usize) -> Result<Vec<ResultSet>> {
        each!(&mut self.conn, c => raw_results!(c, sql, limit))
    }

    async fn exec(&mut self, sql: &str) -> Result<()> {
        self.raw(sql, 0).await.map(|_| ())
    }

    async fn text(&mut self, sql: &str, binds: &[&str]) -> Result<Vec<Vec<Option<String>>>> {
        Ok(each!(&mut self.conn, c => text_rows!(c, sql, binds)))
    }

    async fn server_version(&mut self) -> Result<String> {
        let sql = match self.engine() {
            Engine::Mysql | Engine::Postgres => "SELECT version()",
            Engine::Sqlite => "SELECT 'SQLite ' || sqlite_version()",
        };
        Ok(self.text(sql, &[]).await?.into_iter().next().and_then(|row| row.into_iter().next().flatten()).unwrap_or_default())
    }

    async fn databases(&mut self) -> Result<Vec<String>> {
        let rows = match self.engine() {
            Engine::Mysql => self.text("SHOW DATABASES", &[]).await?,
            Engine::Postgres => {
                self.text("SELECT datname::text FROM pg_database WHERE NOT datistemplate AND datallowconn ORDER BY 1", &[]).await?
            }
            Engine::Sqlite => self.text("SELECT name FROM pragma_database_list ORDER BY seq", &[]).await?,
        };
        Ok(rows.into_iter().filter_map(|row| row.into_iter().next().flatten()).collect())
    }

    async fn current_database(&mut self) -> Result<Option<String>> {
        let sql = match self.engine() {
            Engine::Mysql => "SELECT DATABASE()",
            Engine::Postgres => "SELECT current_database()::text",
            Engine::Sqlite => return Ok(Some("main".into())),
        };
        Ok(self.text(sql, &[]).await?.into_iter().next().and_then(|row| row.into_iter().next().flatten()))
    }

    fn tx_open_error() -> AppError {
        AppError::new("db_tx_open", "commit or roll back the pending changes first")
    }

    async fn use_database(&mut self, name: &str) -> Result<()> {
        match self.engine() {
            Engine::Mysql => self.exec(&format!("USE {}", quote(Engine::Mysql, name))).await,
            Engine::Postgres => {
                if self.tx.open {
                    return Err(Self::tx_open_error());
                }
                let conn = connect(&self.connection, self.password.as_deref(), self.tunnel.as_ref(), Some(name)).await?;
                let old = std::mem::replace(&mut self.conn, conn);
                if let Conn::Pg(old) = old {
                    let _ = old.close().await;
                }
                self.database = Some(name.to_string());
                Ok(())
            }
            Engine::Sqlite => Ok(()),
        }
    }

    async fn tables(&mut self, database: &str) -> Result<Vec<TableInfo>> {
        let engine = self.engine();
        let rows = match engine {
            Engine::Mysql => {
                let sql = "SELECT table_schema, table_name, table_type FROM information_schema.tables \
                           WHERE table_schema = ? ORDER BY table_name";
                self.text(sql, &[database]).await?
            }
            Engine::Postgres => {
                let sql = "SELECT table_schema::text, table_name::text, table_type::text FROM information_schema.tables \
                           WHERE table_schema NOT IN ('pg_catalog', 'information_schema') AND table_schema NOT LIKE 'pg\\_toast%' \
                           ORDER BY table_schema = 'public' DESC, 1, 2";
                self.text(sql, &[]).await?
            }
            Engine::Sqlite => {
                let sql = format!(
                    "SELECT ?1, name, type FROM {}.sqlite_master WHERE type IN ('table', 'view') \
                     AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
                    quote(engine, database)
                );
                self.text(&sql, &[database]).await?
            }
        };
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let mut row = row.into_iter();
                let schema = row.next().flatten()?;
                let name = row.next().flatten()?;
                let kind = row.next().flatten().unwrap_or_default().to_ascii_uppercase();
                Some(TableInfo { table: TableRef { schema, name }, is_view: kind.contains("VIEW") })
            })
            .collect())
    }

    async fn structure(&mut self, table: &TableRef) -> Result<Structure> {
        let engine = self.engine();
        let (schema, name) = (table.schema.as_str(), table.name.as_str());
        let yes = |value: &Option<String>| matches!(value.as_deref(), Some("YES" | "true" | "1" | "t"));
        let columns: Vec<ColumnInfo> = match engine {
            Engine::Mysql => {
                let sql = "SELECT column_name, column_type, is_nullable, column_default, column_key, extra \
                           FROM information_schema.columns WHERE table_schema = ? AND table_name = ? ORDER BY ordinal_position";
                self.text(sql, &[schema, name])
                    .await?
                    .into_iter()
                    .map(|row| ColumnInfo {
                        name: row[0].clone().unwrap_or_default(),
                        data_type: row[1].clone().unwrap_or_default(),
                        nullable: yes(&row[2]),
                        default: row[3].clone(),
                        primary_key: row[4].as_deref() == Some("PRI"),
                        extra: row[5].clone().unwrap_or_default(),
                    })
                    .collect()
            }
            Engine::Postgres => {
                let sql = "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod)::text, (NOT a.attnotnull)::text, \
                           pg_get_expr(d.adbin, d.adrelid)::text, \
                           (EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid AND i.indisprimary \
                                    AND a.attnum = ANY(i.indkey)))::text, \
                           CASE WHEN a.attidentity <> '' THEN 'identity' WHEN a.attgenerated <> '' THEN 'generated' ELSE '' END \
                           FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                           WHERE a.attrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass \
                           AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum";
                self.text(sql, &[schema, name])
                    .await?
                    .into_iter()
                    .map(|row| ColumnInfo {
                        name: row[0].clone().unwrap_or_default(),
                        data_type: row[1].clone().unwrap_or_default(),
                        nullable: yes(&row[2]),
                        default: row[3].clone(),
                        primary_key: yes(&row[4]),
                        extra: row[5].clone().unwrap_or_default(),
                    })
                    .collect()
            }
            Engine::Sqlite => {
                let sql = "SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info(?1, ?2) ORDER BY cid";
                self.text(sql, &[name, schema])
                    .await?
                    .into_iter()
                    .map(|row| ColumnInfo {
                        name: row[0].clone().unwrap_or_default(),
                        data_type: row[1].clone().unwrap_or_default(),
                        nullable: row[2].as_deref() == Some("0"),
                        default: row[3].clone(),
                        primary_key: row[4].as_deref().is_some_and(|pk| pk != "0"),
                        extra: String::new(),
                    })
                    .collect()
            }
        };
        if columns.is_empty() {
            return Err(AppError::new("db_table_missing", format!("{schema}.{name}")));
        }
        let indexes = match engine {
            Engine::Mysql => {
                let sql = "SELECT index_name, CAST(MIN(non_unique) AS CHAR), \
                           GROUP_CONCAT(column_name ORDER BY seq_in_index SEPARATOR ', ') \
                           FROM information_schema.statistics WHERE table_schema = ? AND table_name = ? \
                           GROUP BY index_name ORDER BY index_name = 'PRIMARY' DESC, index_name";
                self.text(sql, &[schema, name])
                    .await?
                    .into_iter()
                    .map(|row| {
                        let name = row[0].clone().unwrap_or_default();
                        let columns = row[2].clone().unwrap_or_default();
                        let kind = if name == "PRIMARY" {
                            "PRIMARY KEY"
                        } else if row[1].as_deref() == Some("0") {
                            "UNIQUE"
                        } else {
                            "INDEX"
                        };
                        IndexInfo { name, definition: format!("{kind} ({columns})") }
                    })
                    .collect()
            }
            Engine::Postgres => {
                let sql = "SELECT indexname::text, indexdef::text FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 ORDER BY 1";
                self.text(sql, &[schema, name])
                    .await?
                    .into_iter()
                    .map(|row| IndexInfo { name: row[0].clone().unwrap_or_default(), definition: row[1].clone().unwrap_or_default() })
                    .collect()
            }
            Engine::Sqlite => {
                let sql = format!(
                    "SELECT name, sql FROM {}.sqlite_master WHERE type = 'index' AND tbl_name = ?1 ORDER BY name",
                    quote(engine, schema)
                );
                self.text(&sql, &[name])
                    .await?
                    .into_iter()
                    .map(|row| IndexInfo {
                        name: row[0].clone().unwrap_or_default(),
                        definition: row[1].clone().unwrap_or_else(|| "(automatic)".into()),
                    })
                    .collect()
            }
        };
        Ok(Structure { columns, indexes })
    }

    /// One page of a table's rows; `filter` is a WHERE condition written by the user.
    async fn rows(&mut self, table: &TableRef, offset: u64, limit: u32, order: Option<(&str, bool)>, filter: Option<&str>) -> Result<ResultSet> {
        let engine = self.engine();
        let mut sql = format!("SELECT * FROM {}", qualified(engine, table));
        if let Some(filter) = filter.map(str::trim).filter(|filter| !filter.is_empty()) {
            if split_statements(filter).len() > 1 {
                return Err(AppError::invalid("the filter must be one condition"));
            }
            sql += &format!(" WHERE ({filter})");
        }
        if let Some((column, descending)) = order {
            sql += &format!(" ORDER BY {} {}", quote(engine, column), if descending { "DESC" } else { "ASC" });
        }
        let limit = limit.clamp(1, 10_000);
        sql += &format!(" LIMIT {} OFFSET {offset}", u64::from(limit) + 1);
        let mut result = self.raw(&sql, limit as usize).await?.into_iter().next().unwrap_or_default();
        result.rows_affected = None;
        Ok(result)
    }

    /// The type to cast each parameter to (PostgreSQL), by column name.
    async fn casts(&mut self, table: &TableRef) -> Result<HashMap<String, String>> {
        if self.engine() != Engine::Postgres {
            return Ok(HashMap::new());
        }
        Ok(self.structure(table).await?.columns.into_iter().map(|column| (column.name, column.data_type)).collect())
    }

    /// Run prepared statements as one change: in safe mode inside the open transaction (opened
    /// first if needed), otherwise committed at once. Each statement must change exactly one row
    /// when `one_row`.
    async fn change(&mut self, statements: Vec<(String, Vec<Option<String>>)>, one_row: bool) -> Result<u64> {
        let autocommit = !self.tx.open;
        if autocommit {
            self.exec("BEGIN").await?;
            self.tx.open = true;
        } else {
            self.exec("SAVEPOINT awan_change").await?;
        }
        let mut total = 0;
        let mut outcome: Result<()> = Ok(());
        for (sql, binds) in &statements {
            let affected = each!(&mut self.conn, c => {
                let mut query = sqlx::query(AssertSqlSafe(sql.clone()));
                for bind in binds {
                    query = query.bind(bind.clone());
                }
                query.execute(&mut *c).await.map(|done| done.rows_affected())
            });
            match affected {
                Ok(1) => total += 1,
                Ok(n) if !one_row => total += n,
                Ok(0) => {
                    outcome = Err(AppError::new("db_row_gone", "the row is no longer there (changed or deleted meanwhile)"));
                    break;
                }
                Ok(n) => {
                    outcome = Err(AppError::new("db_rows_ambiguous", n.to_string()));
                    break;
                }
                Err(err) => {
                    outcome = Err(db_error(err));
                    break;
                }
            }
        }
        match (outcome, autocommit) {
            (Ok(()), true) if self.tx.safe_mode => {
                self.tx.pending += 1;
                Ok(total)
            }
            (Ok(()), true) => {
                self.exec("COMMIT").await?;
                self.tx = TxState { safe_mode: false, ..TxState::default() };
                Ok(total)
            }
            (Ok(()), false) => {
                self.exec("RELEASE SAVEPOINT awan_change").await?;
                self.tx.pending += 1;
                Ok(total)
            }
            (Err(err), true) => {
                let _ = self.exec("ROLLBACK").await;
                self.tx.open = false;
                Err(err)
            }
            (Err(err), false) => {
                let _ = self.exec("ROLLBACK TO SAVEPOINT awan_change").await;
                let _ = self.exec("RELEASE SAVEPOINT awan_change").await;
                Err(err)
            }
        }
    }

    fn where_key(&self, key: &[CellValue], casts: &HashMap<String, String>, first: usize) -> Result<(String, Vec<Option<String>>)> {
        if key.is_empty() {
            return Err(AppError::new("db_no_key", "the table has no primary key"));
        }
        let engine = self.engine();
        let mut parts = Vec::new();
        let mut binds = Vec::new();
        for cell in key {
            match &cell.value {
                Some(value) => {
                    parts.push(format!("{} = {}", quote(engine, &cell.column), param(engine, first + binds.len(), casts.get(&cell.column).map(String::as_str))));
                    binds.push(Some(value.clone()));
                }
                None => parts.push(format!("{} IS NULL", quote(engine, &cell.column))),
            }
        }
        Ok((parts.join(" AND "), binds))
    }

    async fn insert(&mut self, table: &TableRef, values: &[CellValue]) -> Result<u64> {
        let engine = self.engine();
        let casts = self.casts(table).await?;
        let target = qualified(engine, table);
        let sql = if values.is_empty() {
            match engine {
                Engine::Mysql => format!("INSERT INTO {target} () VALUES ()"),
                _ => format!("INSERT INTO {target} DEFAULT VALUES"),
            }
        } else {
            let columns: Vec<String> = values.iter().map(|cell| quote(engine, &cell.column)).collect();
            let params: Vec<String> = values
                .iter()
                .enumerate()
                .map(|(i, cell)| param(engine, i + 1, casts.get(&cell.column).map(String::as_str)))
                .collect();
            format!("INSERT INTO {target} ({}) VALUES ({})", columns.join(", "), params.join(", "))
        };
        let binds = values.iter().map(|cell| cell.value.clone()).collect();
        self.change(vec![(sql, binds)], true).await
    }

    async fn update(&mut self, table: &TableRef, key: &[CellValue], values: &[CellValue]) -> Result<u64> {
        if values.is_empty() {
            return Ok(0);
        }
        let engine = self.engine();
        let casts = self.casts(table).await?;
        let sets: Vec<String> = values
            .iter()
            .enumerate()
            .map(|(i, cell)| format!("{} = {}", quote(engine, &cell.column), param(engine, i + 1, casts.get(&cell.column).map(String::as_str))))
            .collect();
        let mut binds: Vec<Option<String>> = values.iter().map(|cell| cell.value.clone()).collect();
        let (condition, key_binds) = self.where_key(key, &casts, binds.len() + 1)?;
        binds.extend(key_binds);
        let sql = format!("UPDATE {} SET {} WHERE {condition}", qualified(engine, table), sets.join(", "));
        self.change(vec![(sql, binds)], true).await
    }

    async fn delete(&mut self, table: &TableRef, keys: &[Vec<CellValue>]) -> Result<u64> {
        let engine = self.engine();
        let casts = self.casts(table).await?;
        let mut statements = Vec::new();
        for key in keys {
            let (condition, binds) = self.where_key(key, &casts, 1)?;
            statements.push((format!("DELETE FROM {} WHERE {condition}", qualified(engine, table)), binds));
        }
        self.change(statements, true).await
    }

    /// Run SQL typed by the user. In safe mode, a batch that changes anything runs inside the
    /// app's transaction (opened first if needed); statements that commit or roll back are the
    /// user's own and update the state.
    async fn query(&mut self, sql: &str) -> Result<QueryOutcome> {
        let kinds: Vec<StatementKind> = split_statements(sql).iter().map(|statement| statement_kind(statement)).collect();
        if kinds.is_empty() {
            return Err(AppError::invalid("there is nothing to run"));
        }
        let controls = kinds.iter().any(|kind| matches!(kind, StatementKind::Begin | StatementKind::Finish));
        let writes = kinds.iter().filter(|kind| matches!(kind, StatementKind::Write | StatementKind::Ddl)).count() as u32;
        let ddl = kinds.contains(&StatementKind::Ddl);
        let had_pending = self.tx.pending > 0;
        let started = Instant::now();

        // The app's own transaction wraps the batch unless the user manages one.
        let mut opened_here = false;
        if self.tx.safe_mode && writes > 0 && !self.tx.open && !controls {
            self.exec("BEGIN").await?;
            self.tx.open = true;
            opened_here = true;
        }
        let guarded = self.tx.open && !controls;
        if guarded && !opened_here {
            self.exec("SAVEPOINT awan_query").await?;
        }
        let ran = self.raw(sql, QUERY_ROW_LIMIT).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let mut implicit_commit = false;
        match &ran {
            Ok(_) => {
                if guarded && !opened_here {
                    // MariaDB ended the transaction at a DDL statement: the savepoint is gone.
                    if !(ddl && self.engine() == Engine::Mysql) {
                        self.exec("RELEASE SAVEPOINT awan_query").await?;
                    }
                }
                if ddl && self.engine() == Engine::Mysql && self.tx.open {
                    implicit_commit = had_pending;
                    self.tx.open = false;
                    self.tx.pending = 0;
                } else if guarded {
                    self.tx.pending += writes;
                }
            }
            Err(_) => {
                if opened_here {
                    let _ = self.exec("ROLLBACK").await;
                    self.tx.open = false;
                } else if guarded {
                    let _ = self.exec("ROLLBACK TO SAVEPOINT awan_query").await;
                    let _ = self.exec("RELEASE SAVEPOINT awan_query").await;
                }
            }
        }
        if controls {
            // Follow what the user's own statements did: the last one wins.
            for kind in &kinds {
                match kind {
                    StatementKind::Begin => {
                        self.tx.open = true;
                        self.tx.pending = 0;
                    }
                    StatementKind::Finish => {
                        self.tx.open = false;
                        self.tx.pending = 0;
                    }
                    StatementKind::Write | StatementKind::Ddl if self.tx.open => self.tx.pending += 1,
                    _ => {}
                }
            }
        }
        let results = ran?;
        Ok(QueryOutcome { results, elapsed_ms, implicit_commit, tx: self.tx })
    }

    async fn finish(&mut self, commit: bool) -> Result<TxState> {
        if self.tx.open {
            self.exec(if commit { "COMMIT" } else { "ROLLBACK" }).await?;
        }
        self.tx.open = false;
        self.tx.pending = 0;
        Ok(self.tx)
    }

    async fn close(self) {
        let _ = match self.conn {
            Conn::My(conn) => conn.close().await,
            Conn::Pg(conn) => conn.close().await,
            Conn::Lite(conn) => conn.close().await,
        };
        drop(self.tunnel);
    }
}

/// Connect for a moment to check the settings; returns the server's version.
pub async fn test_connection(ssh: &SshManager, connection: &DbConnection, password: Option<&str>, trust_new: bool) -> Result<String> {
    connection.validate()?;
    let tunnel = match &connection.ssh_host_id {
        Some(host_id) => Some(open_tunnel(ssh, host_id, trust_new, &connection.host, connection.port).await?),
        None => None,
    };
    let conn = connect(connection, password, tunnel.as_ref(), None).await?;
    let mut session = DbSession {
        connection: connection.clone(),
        password: password.map(str::to_string),
        tunnel,
        conn,
        tx: TxState::default(),
        database: None,
    };
    let version = session.server_version().await;
    session.close().await;
    version
}

impl DbSessions {
    fn session(&self, session_id: &str) -> Result<Shared> {
        self.sessions
            .lock()
            .unwrap()
            .get(session_id)
            .map(|entry| entry.session.clone())
            .ok_or_else(|| AppError::new("db_closed", "the connection has been closed"))
    }

    /// Connect a database window. See `SshManager::open` about `trust_new` (for the SSH host).
    pub async fn open(&self, connections: &DbConnections, ssh: &SshManager, id: &str, owner: &str, trust_new: bool) -> Result<DbOpened> {
        let connection = connections.get(id)?;
        let password = connections.password(id)?;
        let tunnel = match &connection.ssh_host_id {
            Some(host_id) => Some(open_tunnel(ssh, host_id, trust_new, &connection.host, connection.port).await?),
            None => None,
        };
        let conn = connect(&connection, password.as_deref(), tunnel.as_ref(), None).await?;
        let mut session = DbSession {
            connection,
            password,
            tunnel,
            conn,
            tx: TxState { safe_mode: true, ..TxState::default() },
            database: None,
        };
        let server_version = session.server_version().await?;
        let databases = session.databases().await?;
        let current = session.current_database().await?;
        session.database = current.clone();
        let opened = DbOpened { session_id: format!("q{}", random_hex(6)), engine: session.engine(), server_version, databases, current, tx: session.tx };
        let entry = Entry { owner: owner.to_string(), session: Arc::new(AsyncMutex::new(session)), runtime: tokio::runtime::Handle::current() };
        self.sessions.lock().unwrap().insert(opened.session_id.clone(), entry);
        Ok(opened)
    }

    pub async fn databases(&self, session_id: &str) -> Result<Vec<String>> {
        self.session(session_id)?.lock().await.databases().await
    }

    /// Switch to another database (PostgreSQL reconnects, so no transaction may be open).
    pub async fn use_database(&self, session_id: &str, name: &str) -> Result<()> {
        self.session(session_id)?.lock().await.use_database(name).await
    }

    pub async fn tables(&self, session_id: &str, database: &str) -> Result<Vec<TableInfo>> {
        self.session(session_id)?.lock().await.tables(database).await
    }

    pub async fn structure(&self, session_id: &str, table: &TableRef) -> Result<Structure> {
        self.session(session_id)?.lock().await.structure(table).await
    }

    pub async fn rows(&self, session_id: &str, table: &TableRef, offset: u64, limit: u32, order: Option<(String, bool)>, filter: Option<String>) -> Result<ResultSet> {
        let order = order.as_ref().map(|(column, descending)| (column.as_str(), *descending));
        self.session(session_id)?.lock().await.rows(table, offset, limit, order, filter.as_deref()).await
    }

    pub async fn insert(&self, session_id: &str, table: &TableRef, values: &[CellValue]) -> Result<TxState> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        session.insert(table, values).await?;
        Ok(session.tx)
    }

    pub async fn update(&self, session_id: &str, table: &TableRef, key: &[CellValue], values: &[CellValue]) -> Result<TxState> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        session.update(table, key, values).await?;
        Ok(session.tx)
    }

    pub async fn delete(&self, session_id: &str, table: &TableRef, keys: &[Vec<CellValue>]) -> Result<TxState> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        session.delete(table, keys).await?;
        Ok(session.tx)
    }

    pub async fn query(&self, session_id: &str, sql: &str) -> Result<QueryOutcome> {
        self.session(session_id)?.lock().await.query(sql).await
    }

    pub async fn commit(&self, session_id: &str) -> Result<TxState> {
        self.session(session_id)?.lock().await.finish(true).await
    }

    pub async fn rollback(&self, session_id: &str) -> Result<TxState> {
        self.session(session_id)?.lock().await.finish(false).await
    }

    /// Turn safe mode on or off; turning it off needs the pending changes ended first.
    pub async fn set_safe_mode(&self, session_id: &str, on: bool) -> Result<TxState> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        if !on && session.tx.open {
            return Err(DbSession::tx_open_error());
        }
        session.tx.safe_mode = on;
        Ok(session.tx)
    }

    /// End a session; an open transaction is rolled back by the server when it goes.
    pub fn close(&self, session_id: &str) {
        let entry = self.sessions.lock().unwrap().remove(session_id);
        if let Some(entry) = entry {
            end(entry);
        }
    }

    pub fn close_owned_by(&self, owner: &str) {
        let ended: Vec<Entry> = {
            let mut sessions = self.sessions.lock().unwrap();
            let ids: Vec<String> = sessions.iter().filter(|(_, entry)| entry.owner == owner).map(|(id, _)| id.clone()).collect();
            ids.iter().filter_map(|id| sessions.remove(id)).collect()
        };
        ended.into_iter().for_each(end);
    }

    pub fn close_all(&self) {
        let ended: Vec<Entry> = self.sessions.lock().unwrap().drain().map(|(_, entry)| entry).collect();
        ended.into_iter().for_each(end);
    }

    /// Sessions with changes not yet committed.
    pub fn pending_count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .filter(|entry| entry.session.try_lock().map(|session| session.tx.pending > 0).unwrap_or(false))
            .count()
    }
}

fn end(entry: Entry) {
    entry.runtime.spawn(async move {
        // Let a call in progress finish, then close cleanly once nothing else holds the session
        // (otherwise the last holder drops it, which closes the connection without a goodbye).
        drop(entry.session.lock().await);
        if let Ok(mutex) = Arc::try_unwrap(entry.session) {
            mutex.into_inner().close().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_are_split_and_classified() {
        let sql = "SELECT ';' AS a; -- note; here\nUPDATE t SET x = 'it''s;' WHERE id = 1;\n/* c; */ DELETE FROM t;\n\
                   CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $body$ LANGUAGE sql; COMMIT";
        let statements = split_statements(sql);
        assert_eq!(statements.len(), 5, "{statements:?}");
        let kinds: Vec<_> = statements.iter().map(|s| statement_kind(s)).collect();
        assert_eq!(kinds, [StatementKind::Read, StatementKind::Write, StatementKind::Write, StatementKind::Ddl, StatementKind::Finish]);
        assert_eq!(statement_kind("with x as (select 1) select * from x"), StatementKind::Read);
        assert_eq!(statement_kind("WITH d AS (DELETE FROM t RETURNING *) SELECT 1"), StatementKind::Write);
        assert_eq!(statement_kind("begin"), StatementKind::Begin);
        assert_eq!(statement_kind("START TRANSACTION"), StatementKind::Begin);
        assert_eq!(statement_kind("rollback to savepoint a"), StatementKind::Write);
        assert_eq!(split_statements("  ;; "), Vec::<String>::new());
    }

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(quote(Engine::Mysql, "we`ird"), "`we``ird`");
        assert_eq!(quote(Engine::Postgres, "we\"ird"), "\"we\"\"ird\"");
        let table = TableRef { schema: "public".into(), name: "orders".into() };
        assert_eq!(qualified(Engine::Postgres, &table), "\"public\".\"orders\"");
        assert_eq!(param(Engine::Postgres, 2, Some("integer")), "CAST($2 AS integer)");
        assert_eq!(param(Engine::Mysql, 2, Some("int")), "?");
    }

    fn cell(column: &str, value: Option<&str>) -> CellValue {
        CellValue { column: column.into(), value: value.map(str::to_string) }
    }

    #[tokio::test]
    async fn sqlite_browsing_editing_and_safe_mode() {
        let dir = std::env::temp_dir().join(format!("awan-db-{}", random_hex(6)));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("shop.db");
        {
            let mut conn = SqliteConnectOptions::new().filename(&file).create_if_missing(true).connect().await.unwrap();
            sqlx::raw_sql(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL DEFAULT 0, photo BLOB);
                 CREATE INDEX items_name ON items(name);
                 CREATE TABLE log (line TEXT);
                 CREATE VIEW cheap AS SELECT * FROM items WHERE price < 10;
                 INSERT INTO items (name, price, photo) VALUES ('apple', 2.5, x'cafe'), ('pear', 12, NULL), ('fig', 7, NULL);",
            )
            .execute(&mut conn)
            .await
            .unwrap();
            conn.close().await.unwrap();
        }

        let ssh = SshManager::new(&dir, None, Box::new(crate::secrets::MemoryStore::default()));
        let connections = DbConnections::new(&dir, Box::new(crate::secrets::MemoryStore::default()));
        let input = |path: &str| DbConnectionInput {
            id: None,
            name: "Shop".into(),
            engine: Engine::Sqlite,
            host: "ignored".into(),
            port: 1,
            username: String::new(),
            database: String::new(),
            path: path.into(),
            ssh_host_id: None,
            tls: Tls::Off,
            secret: None,
        };
        assert!(connections.save(input("relative.db"), &ssh).is_err());
        let saved = connections.save(input(file.to_str().unwrap()), &ssh).unwrap();
        assert_eq!((saved.host.as_str(), saved.port), ("", 0));
        assert_eq!(connections.save(input(file.to_str().unwrap()), &ssh).unwrap_err().code, "db_name_taken");
        let version = test_connection(&ssh, &saved, None, false).await.unwrap();
        assert!(version.starts_with("SQLite "), "{version}");

        let sessions = DbSessions::default();
        let opened = sessions.open(&connections, &ssh, &saved.id, "win", false).await.unwrap();
        let id = opened.session_id.as_str();
        assert_eq!(opened.databases, ["main"]);
        assert!(opened.tx.safe_mode && !opened.tx.open);

        let tables = sessions.tables(id, "main").await.unwrap();
        let names: Vec<_> = tables.iter().map(|t| (t.table.name.as_str(), t.is_view)).collect();
        assert_eq!(names, [("cheap", true), ("items", false), ("log", false)]);
        let items = TableRef { schema: "main".into(), name: "items".into() };

        let structure = sessions.structure(id, &items).await.unwrap();
        let columns: Vec<_> = structure.columns.iter().map(|c| (c.name.as_str(), c.primary_key, c.nullable)).collect();
        assert_eq!(columns, [("id", true, true), ("name", false, false), ("price", false, true), ("photo", false, true)]);
        assert_eq!(structure.columns[2].default.as_deref(), Some("0"));
        assert_eq!(structure.indexes[0].name, "items_name");

        // Paging, order, filter, and how values come out.
        let page = sessions.rows(id, &items, 0, 2, Some(("price".into(), true)), None).await.unwrap();
        assert_eq!(page.columns, ["id", "name", "price", "photo"]);
        assert_eq!(page.rows.len(), 2);
        assert!(page.truncated);
        assert_eq!(page.rows[0][1], Json::String("pear".into()));
        let apple = sessions.rows(id, &items, 0, 50, None, Some("name = 'apple'".into())).await.unwrap();
        assert!(!apple.truncated);
        assert_eq!(apple.rows[0][2], Json::String("2.5".into()));
        assert_eq!(apple.rows[0][3], serde_json::json!({ "binary": 2, "hex": "cafe" }));
        assert_eq!(sessions.rows(id, &items, 0, 50, None, Some("1); DROP TABLE items; --".into())).await.unwrap_err().code, "invalid_input");

        // Safe mode: changes wait in a transaction until committed.
        let tx = sessions.insert(id, &items, &[cell("name", Some("kiwi")), cell("price", None)]).await.unwrap();
        assert_eq!((tx.open, tx.pending), (true, 1));
        let tx = sessions.update(id, &items, &[cell("id", Some("1"))], &[cell("price", Some("3"))]).await.unwrap();
        assert_eq!(tx.pending, 2);
        let gone = sessions.update(id, &items, &[cell("id", Some("99"))], &[cell("price", Some("3"))]).await.unwrap_err();
        assert_eq!(gone.code, "db_row_gone");
        let tx = sessions.delete(id, &items, &[vec![cell("id", Some("2"))], vec![cell("id", Some("3"))]]).await.unwrap();
        assert_eq!(tx.pending, 3);
        // A failing change is undone alone; the transaction goes on.
        let failed = sessions.insert(id, &items, &[cell("name", None)]).await.unwrap_err();
        assert_eq!(failed.code, "db_error");
        let count = |result: &QueryOutcome| result.results[0].rows[0][0].clone();
        let seen = sessions.query(id, "SELECT count(*) FROM items").await.unwrap();
        assert_eq!(count(&seen), Json::String("2".into()));
        assert_eq!(seen.tx.pending, 3);

        // Another connection does not see the pending changes.
        let other = || async {
            let mut conn = SqliteConnectOptions::new().filename(&file).read_only(true).connect().await.unwrap();
            let rows: Vec<(i64,)> = sqlx::query_as("SELECT count(*) FROM items").fetch_all(&mut conn).await.unwrap();
            rows[0].0
        };
        assert_eq!(other().await, 3);
        let tx = sessions.rollback(id).await.unwrap();
        assert_eq!((tx.open, tx.pending), (false, 0));
        assert_eq!(count(&sessions.query(id, "SELECT count(*) FROM items").await.unwrap()), Json::String("3".into()));

        // Written SQL in safe mode, then committed.
        let ran = sessions.query(id, "UPDATE items SET price = price + 1; INSERT INTO log VALUES ('x'); SELECT * FROM log").await.unwrap();
        assert_eq!(ran.results.len(), 3);
        assert_eq!(ran.results[0].rows_affected, Some(3));
        assert_eq!(ran.results[2].rows, [[Json::String("x".into())]]);
        assert_eq!((ran.tx.open, ran.tx.pending), (true, 2));
        let broken = sessions.query(id, "INSERT INTO log VALUES ('y'); SELECT nope FROM log").await.unwrap_err();
        assert_eq!(broken.code, "db_error");
        assert_eq!(sessions.set_safe_mode(id, false).await.unwrap_err().code, "db_tx_open");
        sessions.commit(id).await.unwrap();
        assert_eq!(other().await, 3);
        let logged = sessions.query(id, "SELECT count(*) FROM log").await.unwrap();
        assert_eq!(count(&logged), Json::String("1".into()), "the failed batch left nothing behind");

        // Without safe mode, each change commits at once.
        let tx = sessions.set_safe_mode(id, false).await.unwrap();
        assert!(!tx.safe_mode);
        let tx = sessions.delete(id, &items, &[vec![cell("id", Some("1"))]]).await.unwrap();
        assert_eq!((tx.open, tx.pending), (false, 0));
        assert_eq!(other().await, 2);
        let tx = sessions.query(id, "DELETE FROM log").await.unwrap().tx;
        assert!(!tx.open);

        // The user's own BEGIN/COMMIT is followed.
        let tx = sessions.query(id, "BEGIN; INSERT INTO log VALUES ('z')").await.unwrap().tx;
        assert_eq!((tx.open, tx.pending), (true, 1));
        let tx = sessions.query(id, "COMMIT").await.unwrap().tx;
        assert!(!tx.open);

        assert!(sessions.rows(id, &TableRef { schema: "main".into(), name: "nope".into() }, 0, 10, None, None).await.is_err());
        sessions.close_owned_by("win");
        assert_eq!(sessions.databases(id).await.unwrap_err().code, "db_closed");
        connections.delete(&saved.id).unwrap();
        assert!(connections.list().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
