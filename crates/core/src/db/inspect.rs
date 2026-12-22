//! How tables refer to each other, and what the server is doing.

use super::saved::Engine;
use super::schema::at;
use super::session::{DbSession, DbSessions};
use super::sql::quote;
use super::types::*;
use crate::error::{AppError, Result};
use serde::Serialize;

/// A foreign key: `columns` of `table` hold the `ref_columns` of `ref_table`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    pub table: TableRef,
    pub columns: Vec<String>,
    pub ref_table: TableRef,
    pub ref_columns: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Process {
    pub id: String,
    pub user: String,
    pub from: String,
    pub database: String,
    pub state: String,
    /// Seconds in that state.
    pub seconds: String,
    pub sql: String,
    /// The window's own connection.
    pub own: bool,
}

impl DbSession {
    pub(super) async fn relations(&mut self, database: &str) -> Result<Vec<Relation>> {
        // key, table schema, table, column, other schema, other table, other column; in order.
        let rows = match self.engine() {
            Engine::Mysql => {
                let sql = "SELECT constraint_name, table_schema, table_name, column_name, referenced_table_schema, referenced_table_name, referenced_column_name \
                           FROM information_schema.key_column_usage WHERE table_schema = ? AND referenced_table_name IS NOT NULL \
                           ORDER BY table_name, constraint_name, ordinal_position";
                self.text(sql, &[database]).await?
            }
            Engine::Postgres => {
                let sql = "SELECT k.oid::text, n.nspname::text, c.relname::text, a.attname::text, rn.nspname::text, r.relname::text, ra.attname::text \
                           FROM pg_constraint k JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                           JOIN pg_class r ON r.oid = k.confrelid JOIN pg_namespace rn ON rn.oid = r.relnamespace \
                           CROSS JOIN LATERAL unnest(k.conkey, k.confkey) WITH ORDINALITY AS u(own, other, place) \
                           JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = u.own JOIN pg_attribute ra ON ra.attrelid = r.oid AND ra.attnum = u.other \
                           WHERE k.contype = 'f' AND k.conparentid = 0 ORDER BY 2, 3, k.oid, u.place";
                self.text(sql, &[]).await?
            }
            Engine::Sqlite => {
                let sql = format!(
                    "SELECT m.name || '/' || f.id, ?1, m.name, f.\"from\", ?1, f.\"table\", \
                            COALESCE(f.\"to\", (SELECT name FROM pragma_table_info(f.\"table\", ?1) WHERE pk = f.seq + 1)) \
                     FROM {}.sqlite_master m JOIN pragma_foreign_key_list(m.name, ?1) f WHERE m.type = 'table' ORDER BY m.name, f.id, f.seq",
                    quote(Engine::Sqlite, database)
                );
                self.text(&sql, &[database]).await?
            }
        };
        let mut out: Vec<Relation> = Vec::new();
        let mut last = (String::new(), String::new());
        for row in rows {
            let key = (at(&row, 0), at(&row, 2));
            if out.is_empty() || key != last {
                last = key;
                out.push(Relation {
                    table: TableRef { schema: at(&row, 1), name: at(&row, 2) },
                    columns: Vec::new(),
                    ref_table: TableRef { schema: at(&row, 4), name: at(&row, 5) },
                    ref_columns: Vec::new(),
                });
            }
            let relation = out.last_mut().expect("just added");
            relation.columns.push(at(&row, 3));
            relation.ref_columns.push(at(&row, 6));
        }
        Ok(out)
    }

    async fn processes(&mut self) -> Result<Vec<Process>> {
        let rows = match self.engine() {
            Engine::Mysql => {
                self.text(
                    "SELECT CAST(id AS CHAR), user, host, db, CONCAT_WS(' · ', command, NULLIF(state, '')), CAST(time AS CHAR), info, IF(id = CONNECTION_ID(), '1', '') \
                     FROM information_schema.processlist ORDER BY command = 'Sleep', time DESC",
                    &[],
                )
                .await?
            }
            Engine::Postgres => {
                self.text(
                    "SELECT pid::text, usename::text, COALESCE(host(client_addr), 'local')::text, datname::text, \
                            concat_ws(' · ', state, wait_event_type)::text, floor(extract(epoch FROM now() - COALESCE(state_change, backend_start)))::bigint::text, \
                            query::text, CASE WHEN pid = pg_backend_pid() THEN '1' ELSE '' END \
                     FROM pg_stat_activity WHERE backend_type = 'client backend' ORDER BY state = 'idle', state_change",
                    &[],
                )
                .await?
            }
            Engine::Sqlite => return Err(AppError::new("db_not_supported", "SQLite has no server")),
        };
        Ok(rows
            .iter()
            .map(|row| Process {
                id: at(row, 0),
                user: at(row, 1),
                from: at(row, 2),
                database: at(row, 3),
                state: at(row, 4),
                seconds: at(row, 5),
                sql: at(row, 6),
                own: at(row, 7) == "1",
            })
            .collect())
    }

    async fn end_process(&mut self, id: &str, connection: bool) -> Result<()> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::invalid("the process is not valid"));
        }
        match self.engine() {
            Engine::Mysql => self.exec(&format!("KILL {} {id}", if connection { "CONNECTION" } else { "QUERY" })).await,
            Engine::Postgres => {
                let function = if connection { "pg_terminate_backend" } else { "pg_cancel_backend" };
                let rows = self.show(&format!("SELECT {function}({id})::text")).await?;
                if rows.first().is_some_and(|row| at(row, 0) == "true") {
                    return Ok(());
                }
                Err(AppError::new("db_process_gone", id))
            }
            Engine::Sqlite => Err(AppError::new("db_not_supported", "SQLite has no server")),
        }
    }
}

impl DbSessions {
    pub async fn relations(&self, session_id: &str, database: &str) -> Result<Vec<Relation>> {
        self.session(session_id)?.lock().await.relations(database).await
    }

    pub async fn processes(&self, session_id: &str) -> Result<Vec<Process>> {
        self.session(session_id)?.lock().await.processes().await
    }

    /// Stop what a connection is running, or end the connection.
    pub async fn end_process(&self, session_id: &str, id: &str, connection: bool) -> Result<()> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        let guarded = session.begin_read().await?;
        let outcome = session.end_process(id, connection).await;
        session.end_read(guarded, outcome.is_ok()).await;
        outcome
    }
}
