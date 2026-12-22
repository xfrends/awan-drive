//! Stopping a query that takes too long. The session's own connection is busy with it, so the
//! servers are told over a second one; SQLite asks a flag now and then while it works.

use super::conn::{connect, each, db_error, Conn};
use super::saved::{DbConnection, Engine};
use super::session::{DbSession, DbSessions};
use crate::error::Result;
use sqlx::{AssertSqlSafe, Connection, Executor};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;

/// SQLite looks at the flag after this many of its steps.
const SQLITE_STEPS: i32 = 10_000;

enum Target {
    Server { connection: Box<DbConnection>, password: Option<String>, port: Option<u16>, database: Option<String>, backend: String },
    File,
}

/// What a session is running, for whoever wants it stopped. The lock is held while a stop is on
/// its way, and taken again when the query ends: a late stop never hits the statement after it.
#[derive(Default)]
pub(super) struct Running {
    target: Option<Target>,
    asked: bool,
    interrupt: Arc<AtomicBool>,
}

pub(super) type SharedRunning = Arc<AsyncMutex<Running>>;

/// Let an SQLite connection be interrupted.
pub(super) async fn watch(conn: &mut Conn, running: &SharedRunning) -> Result<()> {
    if let Conn::Lite(conn) = conn {
        let interrupt = running.lock().await.interrupt.clone();
        conn.lock_handle().await.map_err(db_error)?.set_progress_handler(SQLITE_STEPS, move || !interrupt.load(Ordering::Relaxed));
    }
    Ok(())
}

/// Stop what is running; false when nothing is.
pub(super) async fn stop(running: &SharedRunning) -> Result<bool> {
    let mut running = running.lock().await;
    let Some(target) = &running.target else { return Ok(false) };
    match target {
        Target::File => running.interrupt.store(true, Ordering::Relaxed),
        Target::Server { connection, password, port, database, backend } => {
            let mut conn = connect(connection, password.as_deref(), *port, database.as_deref()).await?;
            let sql = match connection.engine {
                Engine::Postgres => format!("SELECT pg_cancel_backend({backend})"),
                _ => format!("KILL QUERY {backend}"),
            };
            each!(&mut conn, c => c.execute(sqlx::raw_sql(AssertSqlSafe(sql))).await.map_err(db_error).map(|_| ()))?;
            let _ = match conn {
                Conn::My(conn) => conn.close().await,
                Conn::Pg(conn) => conn.close().await,
                Conn::Lite(conn) => conn.close().await,
            };
        }
    }
    running.asked = true;
    Ok(true)
}

impl DbSession {
    /// Say what is about to run.
    pub(super) async fn begin_running(&mut self) -> Result<()> {
        let target = if self.engine() == Engine::Sqlite {
            Target::File
        } else {
            if self.backend.is_none() {
                let sql = if self.engine() == Engine::Postgres { "SELECT pg_backend_pid()::text" } else { "SELECT CONNECTION_ID()" };
                self.backend = self.show(sql).await?.into_iter().next().and_then(|row| row.into_iter().next().flatten());
            }
            // It goes into SQL as it is: digits only.
            let backend = self.backend.clone().filter(|id| id.bytes().all(|b| b.is_ascii_digit())).unwrap_or_else(|| "0".into());
            Target::Server {
                connection: Box::new(self.connection.clone()),
                password: self.password.clone(),
                port: self.tunnel_port(),
                database: self.database.clone().filter(|_| self.engine() == Engine::Postgres),
                backend,
            }
        };
        let mut running = self.running.lock().await;
        running.target = Some(target);
        running.asked = false;
        Ok(())
    }

    /// The query ended; true when it was asked to stop.
    pub(super) async fn end_running(&mut self) -> bool {
        let mut running = self.running.lock().await;
        running.target = None;
        running.interrupt.store(false, Ordering::Relaxed);
        std::mem::take(&mut running.asked)
    }
}

impl DbSessions {
    /// Stop the query a session is running; false when there is none.
    pub async fn stop(&self, session_id: &str) -> Result<bool> {
        stop(&self.running(session_id)?).await
    }
}
