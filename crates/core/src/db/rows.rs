//! Changing many rows at once, and binary values to and from files.

use super::conn::{db_error, each, Conn};
use super::saved::Engine;
use super::session::{read, Bind, DbSession, DbSessions};
use super::sql::{param, qualified, quote};
use super::types::*;
use crate::error::{AppError, Result};
use sqlx::{AssertSqlSafe, Row};
use std::collections::HashMap;
use std::path::Path;

/// The largest file put into a cell. Servers refuse far less by default, and say so themselves.
const MAX_FILE: u64 = 256 * 1024 * 1024;
/// Parameters one INSERT may hold on every engine (old SQLite is the tightest).
const MAX_PARAMS: usize = 900;

impl DbSession {
    /// Add rows (pasted ones), all or none.
    async fn insert_many(&mut self, table: &TableRef, columns: &[String], rows: &[Vec<Option<String>>]) -> Result<u64> {
        if columns.is_empty() || rows.is_empty() || rows.iter().any(|row| row.len() != columns.len()) {
            return Err(AppError::invalid("the rows do not fit the columns"));
        }
        let casts = self.casts(table).await?;
        let batches = rows.chunks(Self::batch_rows(columns.len()));
        let statements = batches.map(|batch| {
            let batch = batch.iter().map(|row| row.iter().cloned().map(Bind::Text).collect()).collect();
            self.insert_rows_sql(table, columns, &casts, batch)
        });
        let statements = statements.collect();
        self.change(statements, false).await
    }

    /// How many rows of so many columns one INSERT takes.
    pub(super) fn batch_rows(columns: usize) -> usize {
        (MAX_PARAMS / columns.max(1)).max(1)
    }

    pub(super) fn insert_rows_sql(&self, table: &TableRef, columns: &[String], casts: &HashMap<String, String>, rows: Vec<Vec<Bind>>) -> (String, Vec<Bind>) {
        let engine = self.engine();
        let names: Vec<String> = columns.iter().map(|column| quote(engine, column)).collect();
        let mut n = 0;
        let values: Vec<String> = rows
            .iter()
            .map(|_| {
                let params: Vec<String> = columns
                    .iter()
                    .map(|column| {
                        n += 1;
                        param(engine, n, casts.get(column).map(String::as_str))
                    })
                    .collect();
                format!("({})", params.join(", "))
            })
            .collect();
        let sql = format!("INSERT INTO {} ({}) VALUES {}", qualified(engine, table), names.join(", "), values.join(", "));
        (sql, rows.into_iter().flatten().collect())
    }

    /// Set the same values in several rows, all or none.
    async fn update_many(&mut self, table: &TableRef, keys: &[Vec<CellValue>], values: &[CellValue]) -> Result<u64> {
        if keys.is_empty() || values.is_empty() {
            return Err(AppError::invalid("there is nothing to change"));
        }
        let engine = self.engine();
        let casts = self.casts(table).await?;
        let sets: Vec<String> = values
            .iter()
            .enumerate()
            .map(|(i, cell)| format!("{} = {}", quote(engine, &cell.column), param(engine, i + 1, casts.get(&cell.column).map(String::as_str))))
            .collect();
        let mut statements = Vec::new();
        for key in keys {
            let mut binds: Vec<Bind> = values.iter().map(|cell| Bind::Text(cell.value.clone())).collect();
            let (condition, key_binds) = self.where_key(key, &casts, binds.len() + 1)?;
            binds.extend(key_binds);
            statements.push((format!("UPDATE {} SET {} WHERE {condition}", qualified(engine, table), sets.join(", ")), binds));
        }
        self.change(statements, true).await
    }

    /// Put a file's bytes into a cell.
    async fn load_cell(&mut self, table: &TableRef, key: &[CellValue], column: &str, path: &Path) -> Result<u64> {
        let size = tokio::fs::metadata(path).await.map_err(|err| AppError::io("reading the file", err))?.len();
        if size > MAX_FILE {
            return Err(AppError::invalid("the file is larger than 256 MB"));
        }
        let bytes = tokio::fs::read(path).await.map_err(|err| AppError::io("reading the file", err))?;
        let engine = self.engine();
        let casts = self.casts(table).await?;
        let (condition, key_binds) = self.where_key(key, &casts, 2)?;
        let sql = format!("UPDATE {} SET {} = {} WHERE {condition}", qualified(engine, table), quote(engine, column), param(engine, 1, None));
        let binds = std::iter::once(Bind::Bytes(bytes)).chain(key_binds).collect();
        self.change(vec![(sql, binds)], true).await
    }

    /// Write a cell's whole value to a file; returns its size.
    async fn save_cell(&mut self, table: &TableRef, key: &[CellValue], column: &str, path: &Path) -> Result<u64> {
        let engine = self.engine();
        let casts = self.casts(table).await?;
        let (condition, binds) = self.where_key(key, &casts, 1)?;
        let name = quote(engine, column);
        // Anything but bytes is written as its text.
        let value = match engine {
            Engine::Postgres if casts.get(column).is_some_and(|kind| kind == "bytea") => name,
            Engine::Postgres => format!("convert_to({name}::text, 'UTF8')"),
            Engine::Mysql => format!("CAST({name} AS BINARY)"),
            Engine::Sqlite => format!("CAST({name} AS BLOB)"),
        };
        let sql = format!("SELECT {value} FROM {} WHERE {condition}", qualified(engine, table));
        let found: Option<Option<Vec<u8>>> = each!(&mut self.conn, c => {
            let mut query = sqlx::query(AssertSqlSafe(sql.clone()));
            for bind in &binds {
                if let Bind::Text(text) = bind {
                    query = query.bind(text.clone());
                }
            }
            match query.fetch_optional(&mut *c).await.map_err(db_error)? {
                Some(row) => Some(row.try_get_unchecked::<Option<Vec<u8>>, _>(0).map_err(db_error)?),
                None => None,
            }
        });
        let bytes = found
            .ok_or_else(|| AppError::new("db_row_gone", "the row is no longer there (changed or deleted meanwhile)"))?
            .ok_or_else(|| AppError::invalid("the value is NULL"))?;
        tokio::fs::write(path, &bytes).await.map_err(|err| AppError::io("writing the file", err))?;
        Ok(bytes.len() as u64)
    }
}

impl DbSessions {
    pub async fn insert_many(&self, session_id: &str, table: &TableRef, columns: &[String], rows: &[Vec<Option<String>>]) -> Result<TxState> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        session.insert_many(table, columns, rows).await?;
        Ok(session.tx)
    }

    pub async fn update_many(&self, session_id: &str, table: &TableRef, keys: &[Vec<CellValue>], values: &[CellValue]) -> Result<TxState> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        session.update_many(table, keys, values).await?;
        Ok(session.tx)
    }

    pub async fn load_cell(&self, session_id: &str, table: &TableRef, key: &[CellValue], column: &str, path: &Path) -> Result<TxState> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        session.load_cell(table, key, column, path).await?;
        Ok(session.tx)
    }

    pub async fn save_cell(&self, session_id: &str, table: &TableRef, key: &[CellValue], column: &str, path: &Path) -> Result<u64> {
        read!(self, session_id, session => session.save_cell(table, key, column, path))
    }
}
