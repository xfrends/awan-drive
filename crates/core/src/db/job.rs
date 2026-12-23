//! Long work with files (exports, imports, dumps, SQL files): one at a time per window, with its
//! progress to look at and a way to stop it.

use super::conn::connect;
use super::session::{DbSession, DbSessions};
use super::stop::{stop, watch, SharedRunning};
use super::types::TxState;
use crate::error::{AppError, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub(super) struct Job {
    cancel: AtomicBool,
    pub rows: AtomicU64,
    pub bytes: AtomicU64,
    /// Bytes to read; 0 when not known.
    pub total: AtomicU64,
    running: SharedRunning,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct JobProgress {
    pub rows: u64,
    pub bytes: u64,
    pub total: u64,
}

pub(super) type JobSlot = Arc<Mutex<Option<Arc<Job>>>>;

impl Job {
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(AppError::new("db_stopped", "stopped"));
        }
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        self.cancel.store(true, Ordering::Relaxed);
        stop(&self.running).await.map(|_| ())
    }

    /// A job that was stopped fails in many ways, and is reported as one.
    pub fn outcome<T>(&self, outcome: Result<T>) -> Result<T> {
        outcome.map_err(|err| if self.cancel.load(Ordering::Relaxed) { AppError::new("db_stopped", err.detail) } else { err })
    }
}

/// Frees the window for the next job when dropped.
pub(super) struct JobGuard {
    slot: JobSlot,
    pub job: Arc<Job>,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        self.slot.lock().unwrap().take();
    }
}

impl DbSessions {
    pub(super) fn begin_job(&self, session_id: &str, running: &SharedRunning) -> Result<JobGuard> {
        let slot = self.job_slot(session_id)?;
        let job = Arc::new(Job { cancel: AtomicBool::new(false), rows: AtomicU64::new(0), bytes: AtomicU64::new(0), total: AtomicU64::new(0), running: running.clone() });
        {
            let mut current = slot.lock().unwrap();
            if current.is_some() {
                return Err(AppError::new("db_job_busy", "another export, import or dump is running in this window"));
            }
            *current = Some(job.clone());
        }
        Ok(JobGuard { slot, job })
    }

    /// How far the job of a window is; none when nothing runs.
    pub fn job_progress(&self, session_id: &str) -> Result<Option<JobProgress>> {
        let slot = self.job_slot(session_id)?;
        let progress = slot.lock().unwrap().as_ref().map(|job| JobProgress {
            rows: job.rows.load(Ordering::Relaxed),
            bytes: job.bytes.load(Ordering::Relaxed),
            total: job.total.load(Ordering::Relaxed),
        });
        Ok(progress)
    }

    pub async fn stop_job(&self, session_id: &str) -> Result<bool> {
        let job = self.job_slot(session_id)?.lock().unwrap().clone();
        match job {
            Some(job) => job.stop().await.map(|_| true),
            None => Ok(false),
        }
    }

    /// A second connection to the database a window is in: what runs there leaves the window's
    /// settings and transaction alone.
    pub(super) async fn beside(&self, session_id: &str, needs_no_changes: bool) -> Result<DbSession> {
        let shared = self.session(session_id)?;
        let mut session = shared.lock().await;
        if needs_no_changes && session.tx.open {
            return Err(DbSession::tx_open_error());
        }
        let database = session.current_database().await?;
        let port = session.tunnel_port();
        let mut conn = connect(&session.connection, session.password.as_deref(), port, database.as_deref()).await?;
        let running = SharedRunning::default();
        watch(&mut conn, &running).await?;
        Ok(DbSession {
            connection: session.connection.clone(),
            password: session.password.clone(),
            tunnel: None,
            borrowed_port: port,
            conn,
            tx: TxState::default(),
            database,
            backend: None,
            running,
        })
    }
}

/// A file being written: it takes its name only when complete, so a failed export leaves no half
/// file and an older one stays as it was.
pub(super) struct NewFile {
    path: PathBuf,
    part: PathBuf,
    pub out: std::io::BufWriter<std::fs::File>,
}

impl NewFile {
    pub fn create(path: &Path) -> Result<Self> {
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(AppError::invalid("the file must be an absolute path"));
        }
        let mut part = path.as_os_str().to_owned();
        part.push(".part");
        let part = PathBuf::from(part);
        let file = std::fs::File::create(&part).map_err(|err| AppError::io("creating the file", err))?;
        Ok(Self { path: path.into(), part, out: std::io::BufWriter::with_capacity(1 << 16, file) })
    }

    pub fn write(&mut self, text: &str) -> Result<()> {
        use std::io::Write;
        self.out.write_all(text.as_bytes()).map_err(|err| AppError::io("writing the file", err))
    }

    pub fn finish(mut self) -> Result<()> {
        use std::io::Write;
        self.out.flush().map_err(|err| AppError::io("writing the file", err))?;
        std::fs::rename(&self.part, &self.path).map_err(|err| AppError::io("saving the file", err))
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        // Already renamed when it was finished.
        let _ = std::fs::remove_file(&self.part);
    }
}
