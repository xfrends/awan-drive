//! Sessions of database windows: browsing, changing rows, running SQL, and safe mode.

use super::job::JobSlot;
use super::conn::{column_names, connect, db_error, each, open_tunnel, Cells, Conn, Tunnel};
use super::schema::{at, yes};
use super::saved::{DbConnection, DbConnections, Engine};
use super::split::split_statements;
use super::sql::{param, qualified, quote, statement_kind, StatementKind};
use super::stop::{stop, watch, SharedRunning};
use super::types::*;
use crate::error::{AppError, Result};
use crate::random_hex;
use crate::ssh::SshManager;
use sqlx::{AssertSqlSafe, Connection, Either, Row};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::Mutex as AsyncMutex;

/// Rows a query result keeps; the rest are left out (and the result says so).
pub const QUERY_ROW_LIMIT: usize = 1000;

pub(super) struct DbSession {
    pub(super) connection: DbConnection,
    pub(super) password: Option<String>,
    pub(super) tunnel: Option<Tunnel>,
    /// The tunnel of the window's session, for a connection beside it.
    pub(super) borrowed_port: Option<u16>,
    pub(super) conn: Conn,
    pub(super) tx: TxState,
    /// PostgreSQL: the database this connection is to (switching means reconnecting).
    pub(super) database: Option<String>,
    /// What the server calls this connection, once asked.
    pub(super) backend: Option<String>,
    pub(super) running: SharedRunning,
}

/// A value sent with a change.
#[derive(Debug, Clone)]
pub(super) enum Bind {
    Text(Option<String>),
    Bytes(Vec<u8>),
}

pub(super) type Shared = Arc<AsyncMutex<DbSession>>;

struct Entry {
    owner: String,
    session: Shared,
    running: SharedRunning,
    job: JobSlot,
    /// Which saved connection it is of.
    connection_id: String,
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

/// Read from a session without risking its open transaction (see `begin_read`).
macro_rules! read {
    ($sessions:expr, $id:expr, $session:ident => $work:expr) => {{
        let shared = $sessions.session($id)?;
        let mut $session = shared.lock().await;
        let guarded = $session.begin_read().await?;
        let outcome = $work.await;
        $session.end_read(guarded, outcome.is_ok()).await;
        outcome
    }};
}
pub(super) use read;

impl DbSession {
    pub(super) fn tunnel_port(&self) -> Option<u16> {
        self.tunnel.as_ref().map(|tunnel| tunnel.port).or(self.borrowed_port)
    }

    /// A read that fails would leave PostgreSQL's open transaction unusable: set a point to go
    /// back to. Give the answer to `end_read`.
    pub(super) async fn begin_read(&mut self) -> Result<bool> {
        let guarded = self.engine() == Engine::Postgres && self.tx.open;
        if guarded {
            self.exec("SAVEPOINT awan_read").await?;
        }
        Ok(guarded)
    }

    pub(super) async fn end_read(&mut self, guarded: bool, ok: bool) {
        if guarded {
            if !ok {
                let _ = self.exec("ROLLBACK TO SAVEPOINT awan_read").await;
            }
            let _ = self.exec("RELEASE SAVEPOINT awan_read").await;
        }
    }

    pub(super) fn engine(&self) -> Engine {
        self.connection.engine
    }

    pub(super) async fn raw(&mut self, sql: &str, limit: usize) -> Result<Vec<ResultSet>> {
        each!(&mut self.conn, c => raw_results!(c, sql, limit))
    }

    pub(super) async fn exec(&mut self, sql: &str) -> Result<()> {
        self.raw(sql, 0).await.map(|_| ())
    }

    pub(super) async fn text(&mut self, sql: &str, binds: &[&str]) -> Result<Vec<Vec<Option<String>>>> {
        Ok(each!(&mut self.conn, c => text_rows!(c, sql, binds)))
    }

    /// Rows of a `SHOW` statement. As plain SQL: MariaDB may answer a prepared one, kept from
    /// before, with what it said then.
    pub(super) async fn show(&mut self, sql: &str) -> Result<Vec<Vec<Option<String>>>> {
        let results = self.raw(sql, QUERY_ROW_LIMIT).await?;
        let text = |cell: serde_json::Value| cell.as_str().map(str::to_string);
        Ok(results.into_iter().flat_map(|result| result.rows).map(|row| row.into_iter().map(text).collect()).collect())
    }

    pub(super) async fn server_version(&mut self) -> Result<String> {
        let sql = match self.engine() {
            Engine::Mysql | Engine::Postgres => "SELECT version()",
            Engine::Sqlite => "SELECT 'SQLite ' || sqlite_version()",
        };
        Ok(self.text(sql, &[]).await?.into_iter().next().and_then(|row| row.into_iter().next().flatten()).unwrap_or_default())
    }

    pub(super) async fn databases(&mut self) -> Result<Vec<String>> {
        let rows = match self.engine() {
            Engine::Mysql => self.text("SHOW DATABASES", &[]).await?,
            Engine::Postgres => {
                self.text("SELECT datname::text FROM pg_database WHERE NOT datistemplate AND datallowconn ORDER BY 1", &[]).await?
            }
            Engine::Sqlite => self.text("SELECT name FROM pragma_database_list ORDER BY seq", &[]).await?,
        };
        Ok(rows.into_iter().filter_map(|row| row.into_iter().next().flatten()).collect())
    }

    pub(super) async fn current_database(&mut self) -> Result<Option<String>> {
        let sql = match self.engine() {
            // As plain SQL: a prepared one keeps answering with the database it was prepared in.
            Engine::Mysql => {
                return Ok(self.show("SELECT DATABASE()").await?.into_iter().next().and_then(|row| row.into_iter().next().flatten()));
            }
            Engine::Postgres => "SELECT current_database()::text",
            Engine::Sqlite => return Ok(Some("main".into())),
        };
        Ok(self.text(sql, &[]).await?.into_iter().next().and_then(|row| row.into_iter().next().flatten()))
    }

    pub(super) fn tx_open_error() -> AppError {
        AppError::new("db_tx_open", "commit or roll back the pending changes first")
    }

    pub(super) async fn use_database(&mut self, name: &str) -> Result<()> {
        match self.engine() {
            Engine::Mysql => self.exec(&format!("USE {}", quote(Engine::Mysql, name))).await,
            Engine::Postgres => {
                if self.tx.open {
                    return Err(Self::tx_open_error());
                }
                let conn = connect(&self.connection, self.password.as_deref(), self.tunnel_port(), Some(name)).await?;
                self.backend = None;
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

    pub(super) async fn tables(&mut self, database: &str) -> Result<Vec<TableInfo>> {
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

    /// The columns of every table and view, for completing names while typing.
    pub(super) async fn columns(&mut self, database: &str) -> Result<Vec<TableColumns>> {
        let rows = match self.engine() {
            Engine::Mysql => {
                let sql = "SELECT table_schema, table_name, column_name, IF(column_key = 'PRI', '1', '') FROM information_schema.columns \
                           WHERE table_schema = ? ORDER BY table_name, ordinal_position LIMIT 50000";
                self.text(sql, &[database]).await?
            }
            Engine::Postgres => {
                let sql = "SELECT n.nspname::text, c.relname::text, a.attname::text, \
                                  (EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY (i.indkey::int2[])))::text FROM pg_attribute a \
                           JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                           WHERE c.relkind IN ('r', 'v', 'm', 'p', 'f') AND a.attnum > 0 AND NOT a.attisdropped \
                           AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' ORDER BY 1, 2, a.attnum LIMIT 50000";
                self.text(sql, &[]).await?
            }
            Engine::Sqlite => {
                let sql = format!(
                    "SELECT ?1, m.name, p.name, p.pk > 0 FROM {}.sqlite_master m JOIN pragma_table_info(m.name, ?1) p \
                     WHERE m.type IN ('table', 'view') ORDER BY m.name, p.cid LIMIT 50000",
                    quote(Engine::Sqlite, database)
                );
                self.text(&sql, &[database]).await?
            }
        };
        let mut out: Vec<TableColumns> = Vec::new();
        for row in rows {
            let table = TableRef { schema: at(&row, 0), name: at(&row, 1) };
            if out.last().is_none_or(|last| last.table.schema != table.schema || last.table.name != table.name) {
                out.push(TableColumns { table, columns: Vec::new(), keys: Vec::new() });
            }
            let last = out.last_mut().expect("just added");
            if yes(&row, 3) {
                last.keys.push(at(&row, 2));
            }
            last.columns.push(at(&row, 2));
        }
        Ok(out)
    }

    pub(super) async fn structure(&mut self, table: &TableRef) -> Result<Structure> {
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
    pub(super) fn select(&self, columns: &str, table: &TableRef, order: Option<(&str, bool)>, filter: Option<&str>) -> Result<String> {
        let engine = self.engine();
        let mut sql = format!("SELECT {columns} FROM {}", qualified(engine, table));
        if let Some(filter) = filter.map(str::trim).filter(|filter| !filter.is_empty()) {
            if split_statements(engine, filter).len() > 1 {
                return Err(AppError::invalid("the filter must be one condition"));
            }
            sql += &format!(" WHERE ({filter}\n)");
        }
        if let Some((column, descending)) = order {
            sql += &format!(" ORDER BY {} {}", quote(engine, column), if descending { "DESC" } else { "ASC" });
        }
        Ok(sql)
    }

    pub(super) async fn rows(&mut self, table: &TableRef, offset: u64, limit: u32, order: Option<(&str, bool)>, filter: Option<&str>) -> Result<ResultSet> {
        let limit = limit.clamp(1, 10_000);
        let sql = self.select("*", table, order, filter)? + &format!(" LIMIT {} OFFSET {offset}", u64::from(limit) + 1);
        let guarded = self.begin_read().await?;
        let results = self.raw(&sql, limit as usize).await;
        self.end_read(guarded, results.is_ok()).await;
        let mut result = results?.into_iter().next().unwrap_or_default();
        result.rows_affected = None;
        Ok(result)
    }

    /// The type to cast each parameter to (PostgreSQL), by column name. Without its length, and
    /// for a domain with a length the type below it: a cast to `varchar(5)` cuts longer text off, while storing
    /// it in such a column is refused.
    pub(super) async fn casts(&mut self, table: &TableRef) -> Result<HashMap<String, String>> {
        if self.engine() != Engine::Postgres {
            return Ok(HashMap::new());
        }
        let sql = "SELECT a.attname::text, format_type((WITH RECURSIVE base AS ( \
                              SELECT t.oid, t.typtype, t.typbasetype, t.typtypmod FROM pg_type t WHERE t.oid = a.atttypid \
                              UNION ALL SELECT t.oid, t.typtype, t.typbasetype, t.typtypmod FROM base JOIN pg_type t ON base.typtype = 'd' AND t.oid = base.typbasetype) \
                            SELECT CASE WHEN bool_or(typtypmod <> -1) THEN max(oid::text) FILTER (WHERE typtype <> 'd') ELSE a.atttypid::text END::oid FROM base), -1)::text \
                   FROM pg_attribute a WHERE a.attrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass AND a.attnum > 0 AND NOT a.attisdropped";
        let guarded = self.begin_read().await?;
        let rows = self.text(sql, &[&table.schema, &table.name]).await;
        self.end_read(guarded, rows.is_ok()).await;
        Ok(rows?.iter().map(|row| (at(row, 0), at(row, 1))).collect())
    }

    /// Start a change: in safe mode inside the open transaction (opened first if needed),
    /// otherwise in one of its own. Give the answer to `close_change`.
    pub(super) async fn open_change(&mut self) -> Result<bool> {
        let opened = !self.tx.open;
        if opened {
            self.exec("BEGIN").await?;
            self.tx.open = true;
        } else {
            self.exec("SAVEPOINT awan_change").await?;
        }
        Ok(opened)
    }

    /// Keep the change, or undo all of it when it failed.
    pub(super) async fn close_change<T>(&mut self, outcome: Result<T>, opened: bool) -> Result<T> {
        match (&outcome, opened) {
            (Ok(_), true) if self.tx.safe_mode => self.tx.pending += 1,
            (Ok(_), true) => {
                self.exec("COMMIT").await?;
                self.tx = TxState { safe_mode: false, ..TxState::default() };
            }
            (Ok(_), false) => match self.exec("RELEASE SAVEPOINT awan_change").await {
                Ok(()) => self.tx.pending += 1,
                // A trigger or the like committed: nothing waits any more.
                Err(_) if self.engine() == Engine::Mysql => self.tx_ended(),
                Err(err) => return Err(err),
            },
            (Err(_), true) => {
                let _ = self.exec("ROLLBACK").await;
                self.tx.open = false;
            }
            (Err(_), false) => {
                let waiting = self.tx.pending > 0;
                if !self.back_to("awan_change").await && waiting {
                    return outcome.map_err(|err| AppError::new("db_tx_ended", err.detail));
                }
            }
        }
        outcome
    }

    /// Undo what came after a savepoint. False when the server had ended the whole transaction:
    /// SQLite does so when a change in it is interrupted, MariaDB at a deadlock (it is rolled
    /// back) or a statement like CREATE (it is committed). The savepoint went with it.
    pub(super) async fn back_to(&mut self, savepoint: &str) -> bool {
        let kept = self.exec(&format!("ROLLBACK TO SAVEPOINT {savepoint}")).await.is_ok();
        let _ = self.exec(&format!("RELEASE SAVEPOINT {savepoint}")).await;
        if !kept && self.engine() != Engine::Postgres {
            self.tx_ended();
            return false;
        }
        true
    }

    fn tx_ended(&mut self) {
        self.tx.open = false;
        self.tx.pending = 0;
    }

    pub(super) async fn run_bound(&mut self, sql: &str, binds: &[Bind]) -> Result<u64> {
        each!(&mut self.conn, c => {
            let mut query = sqlx::query(AssertSqlSafe(sql.to_string()));
            for bind in binds {
                query = match bind {
                    Bind::Text(text) => query.bind(text.clone()),
                    Bind::Bytes(bytes) => query.bind(bytes.clone()),
                };
            }
            query.execute(&mut *c).await.map(|done| done.rows_affected()).map_err(db_error)
        })
    }

    /// Run prepared statements as one change. Each must change exactly one row when `one_row`.
    pub(super) async fn change(&mut self, statements: Vec<(String, Vec<Bind>)>, one_row: bool) -> Result<u64> {
        let opened = self.open_change().await?;
        let mut outcome = Ok(0);
        for (sql, binds) in &statements {
            outcome = match self.run_bound(sql, binds).await {
                Ok(0) if one_row => Err(AppError::new("db_row_gone", "the row is no longer there (changed or deleted meanwhile)")),
                Ok(n) if one_row && n > 1 => Err(AppError::new("db_rows_ambiguous", n.to_string())),
                Ok(n) => outcome.map(|total| total + n),
                Err(err) => Err(err),
            };
            if outcome.is_err() {
                break;
            }
        }
        self.close_change(outcome, opened).await
    }

    pub(super) fn where_key(&self, key: &[CellValue], casts: &HashMap<String, String>, first: usize) -> Result<(String, Vec<Bind>)> {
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
                    binds.push(Bind::Text(Some(value.clone())));
                }
                None => parts.push(format!("{} IS NULL", quote(engine, &cell.column))),
            }
        }
        Ok((parts.join(" AND "), binds))
    }

    pub(super) async fn insert(&mut self, table: &TableRef, values: &[CellValue]) -> Result<u64> {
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
        let binds = values.iter().map(|cell| Bind::Text(cell.value.clone())).collect();
        self.change(vec![(sql, binds)], true).await
    }

    pub(super) async fn update(&mut self, table: &TableRef, key: &[CellValue], values: &[CellValue]) -> Result<u64> {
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
        let mut binds: Vec<Bind> = values.iter().map(|cell| Bind::Text(cell.value.clone())).collect();
        let (condition, key_binds) = self.where_key(key, &casts, binds.len() + 1)?;
        binds.extend(key_binds);
        let sql = format!("UPDATE {} SET {} WHERE {condition}", qualified(engine, table), sets.join(", "));
        self.change(vec![(sql, binds)], true).await
    }

    pub(super) async fn delete(&mut self, table: &TableRef, keys: &[Vec<CellValue>]) -> Result<u64> {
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
    pub(super) async fn query(&mut self, sql: &str) -> Result<QueryOutcome> {
        let kinds: Vec<StatementKind> = split_statements(self.engine(), sql).iter().map(|statement| statement_kind(statement)).collect();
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
        if guarded {
            self.exec("SAVEPOINT awan_query").await?;
        }
        self.begin_running().await?;
        let ran = self.raw(sql, QUERY_ROW_LIMIT).await;
        let stopped = self.end_running().await;
        let ran = ran.map_err(|err| if stopped { AppError::new("db_stopped", err.detail) } else { err });
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let mut implicit_commit = false;
        match &ran {
            Ok(_) => {
                // MariaDB ends the transaction at a DDL statement, or in a procedure that commits:
                // the savepoint is gone.
                let mut ended = ddl && self.engine() == Engine::Mysql && self.tx.open;
                if guarded && !ended {
                    match self.exec("RELEASE SAVEPOINT awan_query").await {
                        Err(_) if self.engine() == Engine::Mysql => ended = true,
                        released => released?,
                    }
                }
                if ended {
                    implicit_commit = had_pending;
                    self.tx_ended();
                } else if guarded {
                    self.tx.pending += writes;
                }
            }
            Err(_) => {
                if opened_here {
                    let _ = self.exec("ROLLBACK").await;
                    self.tx.open = false;
                } else if guarded {
                    self.back_to("awan_query").await;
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

    pub(super) async fn finish(&mut self, commit: bool) -> Result<TxState> {
        if self.tx.open {
            if commit && self.engine() == Engine::Postgres {
                // After an error PostgreSQL answers COMMIT by rolling back, without saying so.
                self.exec("SELECT 1").await?;
            }
            self.exec(if commit { "COMMIT" } else { "ROLLBACK" }).await?;
        }
        self.tx.open = false;
        self.tx.pending = 0;
        Ok(self.tx)
    }

    pub(super) async fn close(self) {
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
    let conn = connect(connection, password, tunnel.as_ref().map(|tunnel| tunnel.port), None).await?;
    let mut session = DbSession {
        connection: connection.clone(),
        password: password.map(str::to_string),
        tunnel,
        borrowed_port: None,
        conn,
        tx: TxState::default(),
        database: None,
        backend: None,
        running: Default::default(),
    };
    let version = session.server_version().await;
    session.close().await;
    version
}

/// Database windows with something to lose.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Unfinished {
    /// Changes not yet committed.
    pub changes: usize,
    /// A query, import, export, dump or SQL file still running (changes may wait behind it).
    pub busy: usize,
}

impl DbSessions {
    pub(super) fn session(&self, session_id: &str) -> Result<Shared> {
        self.sessions
            .lock()
            .unwrap()
            .get(session_id)
            .map(|entry| entry.session.clone())
            .ok_or_else(|| AppError::new("db_closed", "the connection has been closed"))
    }

    pub(super) fn running(&self, session_id: &str) -> Result<SharedRunning> {
        let sessions = self.sessions.lock().unwrap();
        sessions.get(session_id).map(|entry| entry.running.clone()).ok_or_else(|| AppError::new("db_closed", "the connection has been closed"))
    }

    pub(super) fn job_slot(&self, session_id: &str) -> Result<JobSlot> {
        let sessions = self.sessions.lock().unwrap();
        sessions.get(session_id).map(|entry| entry.job.clone()).ok_or_else(|| AppError::new("db_closed", "the connection has been closed"))
    }

    /// The saved connection a session is of.
    pub fn connection_id(&self, session_id: &str) -> Option<String> {
        self.sessions.lock().unwrap().get(session_id).map(|entry| entry.connection_id.clone())
    }

    /// The transaction's state (a query that failed or was stopped may have changed it).
    pub async fn tx(&self, session_id: &str) -> Result<TxState> {
        Ok(self.session(session_id)?.lock().await.tx)
    }

    pub async fn columns(&self, session_id: &str, database: &str) -> Result<Vec<TableColumns>> {
        read!(self, session_id, session => session.columns(database))
    }

    /// Connect a database window. See `SshManager::open` about `trust_new` (for the SSH host).
    pub async fn open(&self, connections: &DbConnections, ssh: &SshManager, id: &str, owner: &str, trust_new: bool) -> Result<DbOpened> {
        let connection = connections.get(id)?;
        let password = connections.password(id)?;
        let tunnel = match &connection.ssh_host_id {
            Some(host_id) => Some(open_tunnel(ssh, host_id, trust_new, &connection.host, connection.port).await?),
            None => None,
        };
        let mut conn = connect(&connection, password.as_deref(), tunnel.as_ref().map(|tunnel| tunnel.port), None).await?;
        let running = SharedRunning::default();
        watch(&mut conn, &running).await?;
        let mut session = DbSession {
            connection,
            password,
            tunnel,
            borrowed_port: None,
            conn,
            tx: TxState { safe_mode: true, ..TxState::default() },
            database: None,
            backend: None,
            running: running.clone(),
        };
        let server_version = session.server_version().await?;
        let databases = session.databases().await?;
        let current = session.current_database().await?;
        session.database = current.clone();
        let opened = DbOpened { session_id: format!("q{}", random_hex(6)), engine: session.engine(), server_version, databases, current, tx: session.tx };
        let entry = Entry { owner: owner.to_string(), running, job: JobSlot::default(), connection_id: id.to_string(), session: Arc::new(AsyncMutex::new(session)), runtime: tokio::runtime::Handle::current() };
        self.sessions.lock().unwrap().insert(opened.session_id.clone(), entry);
        Ok(opened)
    }

    pub async fn databases(&self, session_id: &str) -> Result<Vec<String>> {
        read!(self, session_id, session => session.databases())
    }

    /// Switch to another database (PostgreSQL reconnects, so no transaction may be open).
    pub async fn use_database(&self, session_id: &str, name: &str) -> Result<()> {
        self.session(session_id)?.lock().await.use_database(name).await
    }

    pub async fn tables(&self, session_id: &str, database: &str) -> Result<Vec<TableInfo>> {
        read!(self, session_id, session => session.tables(database))
    }

    pub async fn structure(&self, session_id: &str, table: &TableRef) -> Result<Structure> {
        read!(self, session_id, session => session.structure(table))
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

    /// What ending every session now would cut short.
    pub fn unfinished(&self) -> Unfinished {
        let mut out = Unfinished::default();
        for entry in self.sessions.lock().unwrap().values() {
            // Exports, dumps and SQL files work beside the session, which stays free.
            let working = entry.job.lock().unwrap().is_some();
            match entry.session.try_lock() {
                Ok(session) => {
                    out.changes += usize::from(session.tx.pending > 0);
                    out.busy += usize::from(working);
                }
                Err(_) => out.busy += 1,
            }
        }
        out
    }
}

fn end(entry: Entry) {
    entry.runtime.spawn(async move {
        // Nobody waits for a query still running.
        let job = entry.job.lock().unwrap().clone();
        if let Some(job) = job {
            let _ = job.stop().await;
        }
        let _ = stop(&entry.running).await;
        // Let a call in progress finish, then close cleanly once nothing else holds the session
        // (otherwise the last holder drops it, which closes the connection without a goodbye).
        drop(entry.session.lock().await);
        if let Ok(mutex) = Arc::try_unwrap(entry.session) {
            mutex.into_inner().close().await;
        }
    });
}
