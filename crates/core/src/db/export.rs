//! Rows into files: CSV, JSON and SQL, however many there are.

use super::conn::{column_names, db_error, each, Conn};
use super::ddl::literal;
use super::job::{Job, NewFile};
use super::saved::Engine;
use super::session::{DbSession, DbSessions};
use super::split::split_statements;
use super::sql::{quote, statement_kind, StatementKind};
use super::stop::stop;
use super::types::*;
use crate::error::{AppError, Result};
use serde::Deserialize;
use sqlx::mysql::MySqlRow;
use sqlx::postgres::PgRow;
use sqlx::sqlite::SqliteRow;
use sqlx::{AssertSqlSafe, Column, Either, Executor, Row, Statement, TypeInfo, ValueRef};
use std::path::Path;
use std::sync::atomic::Ordering;

/// What to export.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ExportSource {
    Table {
        table: TableRef,
        #[serde(default)]
        filter: Option<String>,
        #[serde(default)]
        order_by: Option<String>,
        #[serde(default)]
        descending: bool,
    },
    /// One statement that reads.
    Query { sql: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExportFormat {
    Csv { delimiter: char, header: bool },
    Json,
    /// INSERT statements into a table of this name.
    Sql { table: String },
}

/// A value with as much of its type as the formats need.
pub(super) enum Value {
    Null,
    Number(String),
    Bool(bool),
    Text(String),
    Json(String),
    Bytes(Vec<u8>),
    /// SQLite: text that is not UTF-8.
    BrokenText(Vec<u8>),
}

pub(super) trait Values {
    fn value(&self, index: usize) -> Value;
}

fn bytes_or_text(text: std::result::Result<String, sqlx::Error>, bytes: impl FnOnce() -> Option<Vec<u8>>) -> Value {
    match text {
        Ok(text) => Value::Text(text),
        Err(_) => bytes().map(Value::Bytes).unwrap_or(Value::Null),
    }
}

impl Values for MySqlRow {
    fn value(&self, index: usize) -> Value {
        let Ok(raw) = self.try_get_raw(index) else { return Value::Null };
        if raw.is_null() {
            return Value::Null;
        }
        let kind = raw.type_info().name().to_ascii_uppercase();
        let bytes = || self.try_get_unchecked::<Vec<u8>, _>(index).ok();
        if ["BLOB", "BINARY", "BIT", "GEOMETRY"].iter().any(|word| kind.contains(word)) {
            return bytes().map(Value::Bytes).unwrap_or(Value::Null);
        }
        let text = self.try_get_unchecked::<String, _>(index);
        match text {
            Ok(text) if kind == "JSON" => Value::Json(text),
            Ok(text) if ["INT", "DECIMAL", "FLOAT", "DOUBLE", "YEAR", "BOOLEAN"].iter().any(|word| kind.contains(word)) => Value::Number(text),
            text => bytes_or_text(text, bytes),
        }
    }
}

impl Values for PgRow {
    fn value(&self, index: usize) -> Value {
        let Ok(raw) = self.try_get_raw(index) else { return Value::Null };
        if raw.is_null() {
            return Value::Null;
        }
        let kind = raw.type_info().name().to_ascii_uppercase();
        let Ok(text) = self.try_get_unchecked::<String, _>(index) else { return Value::Null };
        match kind.as_str() {
            "INT2" | "INT4" | "INT8" | "FLOAT4" | "FLOAT8" | "NUMERIC" | "OID" => Value::Number(text),
            "BOOL" => Value::Bool(text == "t"),
            "JSON" | "JSONB" => Value::Json(text),
            "BYTEA" => match text.strip_prefix("\\x").and_then(from_hex) {
                Some(bytes) => Value::Bytes(bytes),
                None => Value::Text(text),
            },
            _ => Value::Text(text),
        }
    }
}

impl Values for SqliteRow {
    fn value(&self, index: usize) -> Value {
        let Ok(raw) = self.try_get_raw(index) else { return Value::Null };
        if raw.is_null() {
            return Value::Null;
        }
        let bytes = || self.try_get_unchecked::<Vec<u8>, _>(index).ok();
        match raw.type_info().name().to_ascii_uppercase().as_str() {
            "INTEGER" => self.try_get_unchecked::<i64, _>(index).map(|n| Value::Number(n.to_string())).unwrap_or(Value::Null),
            // `1.0`, not `1`: that would come back as another type.
            "REAL" => match self.try_get_unchecked::<f64, _>(index) {
                Ok(n) if n.is_infinite() => Value::Number(if n > 0.0 { "9e999".into() } else { "-9e999".into() }),
                Ok(n) => Value::Number(format!("{n:?}")),
                Err(_) => Value::Null,
            },
            "BLOB" => bytes().map(Value::Bytes).unwrap_or(Value::Null),
            _ => match self.try_get_unchecked::<String, _>(index) {
                Ok(text) => Value::Text(text),
                Err(_) => bytes().map(Value::BrokenText).unwrap_or(Value::Null),
            },
        }
    }
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// Digits, sign, point and exponent only: safe to write without quotes.
fn plain_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E')) && text.bytes().any(|b| b.is_ascii_digit())
}

impl Value {
    pub fn sql(&self, engine: Engine) -> String {
        match self {
            Value::Null => "NULL".into(),
            Value::Number(text) if plain_number(text) => text.clone(),
            Value::Bool(on) => on.to_string(),
            Value::Number(text) | Value::Text(text) | Value::Json(text) => literal(engine, text),
            Value::Bytes(bytes) if engine == Engine::Postgres => format!("'\\x{}'", hex(bytes)),
            Value::Bytes(bytes) => format!("X'{}'", hex(bytes)),
            Value::BrokenText(bytes) => format!("CAST(X'{}' AS TEXT)", hex(bytes)),
        }
    }

    fn json(&self) -> String {
        let quoted = |text: &str| serde_json::Value::from(text).to_string();
        match self {
            Value::Null => "null".into(),
            Value::Bool(on) => on.to_string(),
            // As written by the server, so that long numbers keep every digit.
            Value::Number(text) if serde_json::from_str::<serde_json::Number>(text).is_ok() => text.clone(),
            Value::Json(text) if serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok() => text.clone(),
            Value::Number(text) | Value::Text(text) | Value::Json(text) => quoted(text),
            Value::Bytes(bytes) => quoted(&format!("\\x{}", hex(bytes))),
            Value::BrokenText(bytes) => quoted(&String::from_utf8_lossy(bytes)),
        }
    }

    /// NULL is an empty cell, and an empty text a quoted one.
    fn csv(&self, delimiter: char) -> String {
        let text = match self {
            Value::Null => return String::new(),
            Value::Bool(on) => return on.to_string(),
            Value::Number(text) | Value::Text(text) | Value::Json(text) => text.clone(),
            Value::Bytes(bytes) => format!("\\x{}", hex(bytes)),
            Value::BrokenText(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        };
        csv_cell(&text, delimiter)
    }
}

fn csv_cell(text: &str, delimiter: char) -> String {
    let quote = text.is_empty() || text.starts_with(' ') || text.ends_with(' ') || text.contains([delimiter, '"', '\n', '\r']);
    if quote { format!("\"{}\"", text.replace('"', "\"\"")) } else { text.to_string() }
}

/// INSERT statements of several rows each.
pub(super) struct Inserts {
    engine: Engine,
    start: String,
    pending: String,
    rows: usize,
}

impl Inserts {
    /// `target` is the table as SQL writes it.
    pub fn new(engine: Engine, target: &str, columns: &[String]) -> Self {
        let names: Vec<String> = columns.iter().map(|column| quote(engine, column)).collect();
        Self { engine, start: format!("INSERT INTO {target} ({}) VALUES", names.join(", ")), pending: String::new(), rows: 0 }
    }

    pub fn add(&mut self, row: &[Value], file: &mut NewFile) -> Result<()> {
        self.pending += if self.rows == 0 { "\n  (" } else { ",\n  (" };
        self.pending += &row.iter().map(|value| value.sql(self.engine)).collect::<Vec<_>>().join(", ");
        self.pending.push(')');
        self.rows += 1;
        if self.rows >= 500 || self.pending.len() > 500_000 {
            self.flush(file)?;
        }
        Ok(())
    }

    pub fn flush(&mut self, file: &mut NewFile) -> Result<()> {
        if self.rows > 0 {
            file.write(&format!("{}{};\n", self.start, self.pending))?;
            self.pending.clear();
            self.rows = 0;
        }
        Ok(())
    }
}

/// Column names as JSON keys: a join may repeat one.
fn unique_names(columns: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for column in columns {
        let mut name = column.clone();
        let mut n = 2;
        while out.contains(&name) {
            name = format!("{column}_{n}");
            n += 1;
        }
        out.push(name);
    }
    out
}

impl DbSession {
    /// Hand every row of one statement to `sink`, as they come.
    pub(super) async fn stream(&mut self, sql: &str, job: &Job, mut sink: impl FnMut(&[String], Vec<Value>) -> Result<()>) -> Result<()> {
        use futures_util::StreamExt;
        let running = self.running.clone();
        let mut failed = None;
        each!(&mut self.conn, c => {
            let mut columns: Vec<String> = Vec::new();
            let mut stream = sqlx::raw_sql(AssertSqlSafe(sql.to_string())).fetch_many(&mut *c);
            let mut seen = 0u32;
            while let Some(item) = stream.next().await {
                seen = seen.wrapping_add(1);
                if seen.is_multiple_of(256) {
                    // Rows that are always ready would keep this thread from everything else.
                    tokio::task::yield_now().await;
                }
                let row = match item {
                    Ok(Either::Right(row)) if failed.is_none() => row,
                    Err(err) if failed.is_none() => return Err(db_error(err)),
                    Err(_) => break,
                    _ => continue,
                };
                if columns.is_empty() {
                    columns = column_names(&row);
                }
                let taken = job.check().and_then(|()| sink(&columns, (0..row.len()).map(|i| row.value(i)).collect()));
                if let Err(err) = taken {
                    // The rows still to come would hold up the connection: have the server stop,
                    // and read on to where it did.
                    failed = Some(err);
                    let _ = stop(&running).await;
                    continue;
                }
                job.rows.fetch_add(1, Ordering::Relaxed);
            }
        });
        if let Some(err) = failed {
            return Err(err);
        }
        Ok(())
    }

    /// The column names of a statement that returns no rows.
    async fn columns_of(&mut self, sql: &str) -> Vec<String> {
        use sqlx::SqlSafeStr;
        each!(&mut self.conn, c => match (&mut *c).prepare(AssertSqlSafe(sql.to_string()).into_sql_str()).await {
            Ok(statement) => statement.columns().iter().map(|column| column.name().to_string()).collect(),
            Err(_) => Vec::new(),
        })
    }

    async fn export(&mut self, source: &ExportSource, format: &ExportFormat, file: &mut NewFile, job: &Job) -> Result<()> {
        let engine = self.engine();
        let sql = match source {
            ExportSource::Table { table, filter, order_by, descending } => {
                // INSERT cannot fill columns the server computes.
                let columns = match format {
                    ExportFormat::Sql { .. } => {
                        let columns = self.design(table).await?.columns;
                        columns.iter().filter(|column| !column.generated).map(|column| quote(engine, &column.name)).collect::<Vec<_>>().join(", ")
                    }
                    _ => "*".into(),
                };
                self.select(&columns, table, order_by.as_deref().map(|column| (column, *descending)), filter.as_deref())?
            }
            ExportSource::Query { sql } => {
                let statements = split_statements(engine, sql);
                if statements.len() != 1 || statement_kind(&statements[0]) != StatementKind::Read {
                    return Err(AppError::new("db_export_read", "only one statement that reads can be exported"));
                }
                sql.clone()
            }
        };
        let mut writer = RowWriter { engine, format, file, names: None, inserts: None, rows: 0 };
        self.stream(&sql, job, |columns, row| writer.row(columns, &row)).await?;
        if writer.names.is_none() {
            writer.begin(&self.columns_of(&sql).await)?;
        }
        writer.end()
    }
}

struct RowWriter<'a> {
    engine: Engine,
    format: &'a ExportFormat,
    file: &'a mut NewFile,
    /// The columns as JSON keys, once they are known.
    names: Option<Vec<String>>,
    inserts: Option<Inserts>,
    rows: u64,
}

impl RowWriter<'_> {
    fn begin(&mut self, columns: &[String]) -> Result<()> {
        match self.format {
            ExportFormat::Csv { delimiter, header: true } => {
                let cells: Vec<String> = columns.iter().map(|column| csv_cell(column, *delimiter)).collect();
                self.file.write(&(cells.join(&delimiter.to_string()) + "\r\n"))?;
            }
            ExportFormat::Csv { .. } => {}
            ExportFormat::Json => self.file.write("[")?,
            ExportFormat::Sql { table } => self.inserts = Some(Inserts::new(self.engine, &quote(self.engine, table), columns)),
        }
        self.names = Some(unique_names(columns).iter().map(|name| serde_json::Value::from(name.as_str()).to_string()).collect());
        Ok(())
    }

    fn row(&mut self, columns: &[String], row: &[Value]) -> Result<()> {
        if self.names.is_none() {
            self.begin(columns)?;
        }
        self.rows += 1;
        match (self.format, &mut self.inserts) {
            (ExportFormat::Csv { delimiter, .. }, _) => {
                let cells: Vec<String> = row.iter().map(|value| value.csv(*delimiter)).collect();
                self.file.write(&(cells.join(&delimiter.to_string()) + "\r\n"))
            }
            (ExportFormat::Sql { .. }, Some(inserts)) => inserts.add(row, self.file),
            _ => {
                let names = self.names.iter().flatten();
                let cells: Vec<String> = names.zip(row).map(|(name, value)| format!("{name}: {}", value.json())).collect();
                self.file.write(&format!("{}\n  {{ {} }}", if self.rows == 1 { "" } else { "," }, cells.join(", ")))
            }
        }
    }

    fn end(mut self) -> Result<()> {
        if let Some(inserts) = &mut self.inserts {
            inserts.flush(self.file)?;
        }
        if matches!(self.format, ExportFormat::Json) {
            self.file.write(if self.rows > 0 { "\n]\n" } else { "]\n" })?;
        }
        Ok(())
    }
}

impl DbSessions {
    /// Write rows to a file; returns how many. Changes waiting in the window are included.
    pub async fn export(&self, session_id: &str, source: &ExportSource, format: &ExportFormat, path: &Path) -> Result<u64> {
        let running = self.running(session_id)?;
        let guard = self.begin_job(session_id, &running)?;
        let mut file = NewFile::create(path)?;
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        let job = &guard.job;
        let guarded = session.begin_read().await?;
        session.begin_running().await?;
        let outcome = session.export(source, format, &mut file, job).await;
        session.end_running().await;
        session.end_read(guarded, outcome.is_ok()).await;
        job.outcome(outcome)?;
        file.finish()?;
        Ok(job.rows.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_for_each_format() {
        let (my, pg, lite) = (Engine::Mysql, Engine::Postgres, Engine::Sqlite);
        let text = Value::Text("a'\\b".into());
        assert_eq!([text.sql(my), text.sql(pg)], [r"'a''\\b'", r"'a''\b'"]);
        assert_eq!([Value::Bytes(vec![0, 255]).sql(my), Value::Bytes(vec![0, 255]).sql(pg)], ["X'00ff'", r"'\x00ff'"]);
        assert_eq!([Value::Number("-1.50".into()).sql(pg), Value::Number("NaN".into()).sql(pg)], ["-1.50", "'NaN'"]);
        assert_eq!(Value::BrokenText(vec![255]).sql(lite), "CAST(X'ff' AS TEXT)");
        assert_eq!([Value::Number("12345678901234567890.10".into()).json(), Value::Number("007".into()).json()], ["12345678901234567890.10", "\"007\""]);
        assert_eq!([Value::Json("{\"a\": 1}".into()).json(), Value::Bool(true).json()], ["{\"a\": 1}", "true"]);
        let csv = |value: Value| value.csv(';');
        assert_eq!([csv(Value::Null), csv(Value::Text(String::new())), csv(Value::Text("a;\"b".into())), csv(Value::Text("a,b".into()))], ["", "\"\"", "\"a;\"\"b\"", "a,b"]);
        assert_eq!(unique_names(&["id".into(), "id".into(), "x".into()]), ["id", "id_2", "x"]);
    }
}
