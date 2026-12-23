//! Running an SQL file of any size, on a connection of its own.

use super::conn::{db_error, Conn};
use super::job::Job;
use super::saved::Engine;
use super::session::{DbSession, DbSessions};
use super::split::{Splitter, Statement};
use super::sql::{statement_kind, StatementKind};
use crate::error::{AppError, Result};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::atomic::Ordering;

struct Lines {
    reader: BufReader<File>,
    line: u64,
}

impl Lines {
    /// The next line with its line break, into `text`; false at the end of the file.
    fn next(&mut self, text: &mut String, job: &Job) -> Result<bool> {
        let mut bytes = std::mem::take(text).into_bytes();
        bytes.clear();
        let read = self.reader.read_until(b'\n', &mut bytes).map_err(|err| AppError::io("reading the file", err))?;
        self.line += 1;
        job.bytes.fetch_add(read as u64, Ordering::Relaxed);
        if self.line == 1 && bytes.starts_with(b"\xEF\xBB\xBF") {
            bytes.drain(..3);
        }
        *text = String::from_utf8(bytes).map_err(|_| AppError::new("db_not_utf8", format!("line {}", self.line)))?;
        Ok(read > 0)
    }
}

/// pg_dump puts rows after `COPY ... FROM stdin;`.
fn copies_from_file(bare: &str) -> bool {
    let upper = bare.to_ascii_uppercase();
    upper.starts_with("COPY") && upper.split_whitespace().collect::<Vec<_>>().windows(2).any(|pair| pair == ["FROM", "STDIN"])
}

impl DbSession {
    async fn copy_rows(&mut self, sql: &str, lines: &mut Lines, job: &Job) -> Result<()> {
        let Conn::Pg(conn) = &mut self.conn else { return Err(AppError::new("db_not_supported", "COPY")) };
        let mut copy = conn.copy_in_raw(sql).await.map_err(db_error)?;
        let mut line = String::new();
        let mut chunk = String::new();
        loop {
            let read = match job.check().and_then(|()| lines.next(&mut line, job)) {
                Ok(read) => read,
                Err(err) => {
                    let _ = copy.abort("stopped").await;
                    return Err(err);
                }
            };
            let last = !read || line.trim_end_matches(['\r', '\n']) == "\\.";
            if !last {
                chunk.push_str(&line);
            }
            if last || chunk.len() > 1 << 16 {
                copy.send(std::mem::take(&mut chunk).into_bytes()).await.map_err(db_error)?;
            }
            if last {
                return copy.finish().await.map_err(db_error).map(|_| ());
            }
        }
    }

    /// `whole`: the file's own BEGIN and COMMIT are left out, as the app has a transaction open.
    async fn run_statement(&mut self, statement: &Statement, whole: bool, lines: &mut Lines, job: &Job) -> Result<()> {
        job.check()?;
        match statement_kind(&statement.bare) {
            StatementKind::Begin if whole => return Ok(()),
            StatementKind::Finish if whole => {
                if statement.bare.to_ascii_uppercase().starts_with("ROLLBACK") {
                    return Err(AppError::new("db_file_rollback", "ROLLBACK"));
                }
                return Ok(());
            }
            _ => {}
        }
        if self.engine() == Engine::Postgres && copies_from_file(&statement.bare) {
            self.copy_rows(&statement.text, lines, job).await?;
        } else {
            self.raw(&statement.text, 0).await?;
        }
        job.rows.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn run_file(&mut self, path: &Path, whole: bool, job: &Job) -> Result<()> {
        let engine = self.engine();
        let file = File::open(path).map_err(|err| AppError::io("reading the file", err))?;
        job.total.store(file.metadata().map(|meta| meta.len()).unwrap_or(0), Ordering::Relaxed);
        let mut lines = Lines { reader: BufReader::with_capacity(1 << 16, file), line: 0 };
        let mut splitter = Splitter::new(engine);
        let mut line = String::new();
        let mut found = Vec::new();
        loop {
            let more = lines.next(&mut line, job)?;
            // psql's own commands: recent dumps guard themselves with \restrict.
            if engine == Engine::Postgres && splitter.idle() && line.starts_with('\\') {
                if line.starts_with("\\restrict") || line.starts_with("\\unrestrict") {
                    splitter.feed("\n", &mut found);
                    continue;
                }
                return Err(AppError::new("db_psql_command", format!("line {}: {}", lines.line, line.trim())));
            }
            if more {
                splitter.feed(&line, &mut found);
            } else {
                splitter.finish(&mut found);
            }
            for statement in std::mem::take(&mut found) {
                let before = lines.line;
                self.run_statement(&statement, whole, &mut lines, job).await.map_err(|err| {
                    let detail = if err.code == "db_not_utf8" { err.detail } else { format!("line {}: {}", statement.line, err.detail) };
                    AppError::new(&err.code, detail)
                })?;
                splitter.skip_lines(lines.line - before);
            }
            if !more {
                return Ok(());
            }
        }
    }
}

impl DbSessions {
    /// Run a file; returns how many statements ran. `whole` puts it in one transaction, so that
    /// an error undoes all of it (PostgreSQL and SQLite).
    pub async fn run_file(&self, session_id: &str, path: &Path, whole: bool) -> Result<u64> {
        let mut session = self.beside(session_id, true).await?;
        let whole = whole && session.engine() != Engine::Mysql;
        let guard = self.begin_job(session_id, &session.running)?;
        let job = &guard.job;
        if session.engine() == Engine::Sqlite {
            // Files fill tables in any order, as with SQLite's own tool.
            session.exec("PRAGMA foreign_keys = OFF").await?;
        }
        if whole {
            session.exec("BEGIN").await?;
        }
        session.begin_running().await?;
        let outcome = session.run_file(path, whole, job).await;
        session.end_running().await;
        let outcome = match outcome {
            Ok(()) if whole => session.exec("COMMIT").await,
            other => other,
        };
        session.close().await;
        job.outcome(outcome)?;
        Ok(job.rows.load(Ordering::Relaxed))
    }
}
