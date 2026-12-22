//! CSV files into a table: a look at the file first, then all rows or none.

use super::job::Job;
use super::session::{Bind, DbSession, DbSessions};
use super::types::*;
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::Ordering;

const PREVIEW_ROWS: usize = 20;

#[derive(Debug, Clone, Serialize)]
pub struct CsvPreview {
    /// The one given, or the one the first line suggests.
    pub delimiter: char,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CsvImport {
    pub delimiter: char,
    /// The first line holds names, not values.
    pub header: bool,
    /// For each cell of a line, the column it goes to.
    pub columns: Vec<Option<String>>,
    /// Columns that take NULL for an empty cell.
    pub empty_as_null: Vec<String>,
}

fn open(path: &Path) -> Result<BufReader<File>> {
    let file = File::open(path).map_err(|err| AppError::io("reading the file", err))?;
    let mut reader = BufReader::with_capacity(1 << 16, file);
    // Excel marks UTF-8 with these bytes.
    if reader.fill_buf().map_err(|err| AppError::io("reading the file", err))?.starts_with(b"\xEF\xBB\xBF") {
        reader.consume(3);
    }
    Ok(reader)
}

fn records(reader: impl Read, delimiter: char) -> Result<csv::Reader<impl Read>> {
    let delimiter = u8::try_from(delimiter).ok().filter(u8::is_ascii).ok_or_else(|| AppError::invalid("the separator is not valid"))?;
    Ok(csv::ReaderBuilder::new().delimiter(delimiter).has_headers(false).flexible(true).from_reader(reader))
}

fn csv_error(err: csv::Error) -> AppError {
    let line = err.position().map(|position| position.line()).unwrap_or(0);
    match err.kind() {
        csv::ErrorKind::Utf8 { .. } => AppError::new("db_not_utf8", format!("line {line}")),
        _ => AppError::new("io", err.to_string()),
    }
}

/// The start of a CSV file.
pub fn csv_preview(path: &Path, delimiter: Option<char>) -> Result<CsvPreview> {
    let delimiter = match delimiter {
        Some(delimiter) => delimiter,
        None => {
            let mut first = Vec::new();
            open(path)?.take(1 << 16).read_until(b'\n', &mut first).map_err(|err| AppError::io("reading the file", err))?;
            let count = |c: char| first.iter().filter(|byte| **byte == c as u8).count();
            [',', ';', '\t', '|'].into_iter().rev().max_by_key(|c| count(*c)).unwrap_or(',')
        }
    };
    let rows = records(open(path)?, delimiter)?
        .into_records()
        .take(PREVIEW_ROWS)
        .map(|record| record.map(|record| record.iter().map(str::to_string).collect()).map_err(csv_error))
        .collect::<Result<_>>()?;
    Ok(CsvPreview { delimiter, rows })
}

impl DbSession {
    async fn import_csv(&mut self, table: &TableRef, import: &CsvImport, path: &Path, job: &Job) -> Result<()> {
        let chosen: Vec<(usize, &String)> = import.columns.iter().enumerate().filter_map(|(i, column)| Some((i, column.as_ref()?))).collect();
        let columns: Vec<String> = chosen.iter().map(|(_, column)| column.to_string()).collect();
        let nullable: Vec<bool> = columns.iter().map(|column| import.empty_as_null.contains(column)).collect();
        if columns.is_empty() {
            return Err(AppError::invalid("choose at least one column"));
        }
        job.total.store(std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0), Ordering::Relaxed);
        let casts = self.casts(table).await?;
        let batch_rows = Self::batch_rows(columns.len());
        let mut reader = records(open(path)?, import.delimiter)?;
        let mut record = csv::StringRecord::new();
        let (mut batch, mut first_line, mut last_line) = (Vec::with_capacity(batch_rows), 0, 0);
        let mut skip = import.header;
        loop {
            let more = reader.read_record(&mut record).map_err(csv_error)?;
            let line = record.position().map(|position| position.line()).unwrap_or(0);
            if more && std::mem::take(&mut skip) {
                continue;
            }
            if more {
                last_line = line;
                if batch.is_empty() {
                    first_line = line;
                }
                let cells = chosen.iter().zip(&nullable).map(|((i, _), nullable)| {
                    let text = record.get(*i).filter(|text| !(text.is_empty() && *nullable));
                    Bind::Text(text.map(str::to_string))
                });
                batch.push(cells.collect::<Vec<_>>());
            }
            if batch.len() >= batch_rows || (!more && !batch.is_empty()) {
                job.check()?;
                let count = batch.len() as u64;
                let (sql, binds) = self.insert_rows_sql(table, &columns, &casts, std::mem::take(&mut batch));
                self.run_bound(&sql, &binds).await.map_err(|err| AppError::new(&err.code, format!("lines {first_line}-{last_line}: {}", err.detail)))?;
                job.rows.fetch_add(count, Ordering::Relaxed);
                job.bytes.store(reader.position().byte(), Ordering::Relaxed);
            }
            if !more {
                return Ok(());
            }
        }
    }
}

impl DbSessions {
    /// Add the rows of a CSV file, as one change: in safe mode it waits for a commit.
    pub async fn import_csv(&self, session_id: &str, table: &TableRef, import: &CsvImport, path: &Path) -> Result<(u64, TxState)> {
        let running = self.running(session_id)?;
        let guard = self.begin_job(session_id, &running)?;
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        session.begin_running().await?;
        let outcome = match session.open_change().await {
            Ok(opened) => {
                let outcome = session.import_csv(table, import, path, &guard.job).await;
                // Ending the change must not be interrupted.
                session.end_running().await;
                session.close_change(outcome, opened).await
            }
            Err(err) => Err(err),
        };
        session.end_running().await;
        guard.job.outcome(outcome)?;
        Ok((guard.job.rows.load(Ordering::Relaxed), session.tx))
    }
}
