//! Connections to the servers: the three drivers behind one enum, values as text, and the SSH
//! tunnel.

use super::saved::{DbConnection, Engine, Tls};
use crate::error::{AppError, Result};
use crate::ssh::{Client, SshManager};
use russh::client;
use serde_json::Value as Json;
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlRow, MySqlSslMode};
use sqlx::postgres::{PgConnectOptions, PgConnection, PgRow, PgSslMode};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteRow};
use sqlx::{Column, ConnectOptions, Row, TypeInfo, ValueRef};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

/// How long connecting (and the SSH login before it) may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Bytes of a binary value shown (as hex).
const BINARY_PREVIEW: usize = 32;

pub(super) enum Conn {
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
pub(super) use each;

pub(super) fn db_error(err: sqlx::Error) -> AppError {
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
pub(super) trait Cells {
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

pub(super) fn column_names<R: Row>(row: &R) -> Vec<String> {
    row.columns().iter().map(|column| column.name().to_string()).collect()
}

/// An SSH connection carrying a loopback port to the database server.
pub(super) struct Tunnel {
    pub(super) port: u16,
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

pub(super) async fn open_tunnel(ssh: &SshManager, host_id: &str, trust_new: bool, target_host: &str, target_port: u16) -> Result<Tunnel> {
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
pub(super) async fn connect(connection: &DbConnection, password: Option<&str>, tunnel_port: Option<u16>, database: Option<&str>) -> Result<Conn> {
    let (host, port) = match tunnel_port {
        Some(port) => ("127.0.0.1".to_string(), port),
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
