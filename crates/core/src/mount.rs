//! Lifecycle of the mounts: start `rclone mount`, wait until the drive is really there, report
//! its status, and take it down again without losing uploads.

use crate::config::Drive;
use crate::error::{AppError, Result};
use crate::platform::{self, MountState};
use crate::rclone::{last_error_line, MountOptions, Rclone};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Child;
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// How long a mount may take before it is given up on (slow networks, cold WinFsp start).
const MOUNT_TIMEOUT: Duration = Duration::from_secs(30);
const EXIT_TIMEOUT: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DriveStatus {
    Stopped,
    /// A mount is being started.
    Starting,
    Mounted {
        /// Files written to the drive that are being uploaded right now / are waiting to be.
        uploads_in_progress: u64,
        uploads_queued: u64,
    },
    /// The last mount attempt failed, or the mount died; `detail` says why.
    Failed { detail: String },
    /// A mirror drive whose folder is being kept in step with its bucket (see `mirror.rs`).
    Mirroring {
        /// A sync is running right now.
        syncing: bool,
        /// Files in the folder changed since the last successful sync.
        changes_waiting: bool,
        /// Unix time of the last successful sync.
        last_synced: Option<u64>,
        /// Why the last sync failed (offline, a safety stop, ...). It is tried again.
        problem: Option<AppError>,
    },
}

struct Running {
    child: Child,
    mount_point: String,
    rc_port: u16,
    rc_user: String,
    rc_pass: String,
}

#[derive(Default)]
struct State {
    running: HashMap<String, Running>,
    starting: HashSet<String>,
    failed: HashMap<String, String>,
}

pub struct MountManager {
    rclone: Rclone,
    cache_root: PathBuf,
    log_dir: PathBuf,
    state: Mutex<State>,
}

/// Uploads that have not reached the bucket yet: (in progress, queued).
pub type Pending = (u64, u64);

impl MountManager {
    pub fn new(rclone: Rclone, cache_root: PathBuf, log_dir: PathBuf) -> Self {
        Self { rclone, cache_root, log_dir, state: Mutex::new(State::default()) }
    }

    pub fn cache_dir(&self, id: &str) -> PathBuf {
        self.cache_root.join(id)
    }

    pub fn log_file(&self, id: &str) -> PathBuf {
        self.log_dir.join(format!("{id}.log"))
    }

    pub fn is_active(&self, id: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.running.contains_key(id) || state.starting.contains(id)
    }

    /// Mount the drive and return once it is usable. Fails with the reason from rclone's log.
    pub fn mount(&self, drive: &Drive, secret: &str) -> Result<()> {
        {
            let mut state = self.state.lock().unwrap();
            if state.running.contains_key(&drive.id) || !state.starting.insert(drive.id.clone()) {
                return Err(AppError::new("already_mounted", "the drive is already mounted"));
            }
            state.failed.remove(&drive.id);
        }
        let result = self.start(drive, secret);
        let mut state = self.state.lock().unwrap();
        state.starting.remove(&drive.id);
        match result {
            Ok(running) => {
                state.running.insert(drive.id.clone(), running);
                Ok(())
            }
            Err(err) => {
                state.failed.insert(drive.id.clone(), err.detail.clone());
                Err(err)
            }
        }
    }

    fn start(&self, drive: &Drive, secret: &str) -> Result<Running> {
        if !platform::mount_support() {
            return Err(AppError::new("mount_support_missing", "FUSE 3 (Linux) or WinFsp (Windows) is not installed"));
        }
        // rclone mounts a missing bucket or a bad key as an empty drive; check before mounting.
        self.rclone.check_bucket(&drive.connection, secret, &drive.bucket, &drive.prefix)?;
        platform::prepare_mount_point(&drive.mount_point)?;
        let log_file = self.log_file(&drive.id);
        let cache_dir = self.cache_dir(&drive.id);
        for dir in [&self.log_dir, &cache_dir] {
            std::fs::create_dir_all(dir).map_err(|err| AppError::io("creating app folders", err))?;
        }
        let _ = std::fs::remove_file(&log_file); // each mount starts a fresh log

        let rc_port = free_port()?;
        let (rc_user, rc_pass) = ("awan".to_string(), crate::random_hex(24));
        let options = MountOptions { cache_dir, log_file: log_file.clone(), rc_port };
        let mut child = self.rclone.spawn_mount(drive, secret, &options, &rc_user, &rc_pass)?;

        let deadline = Instant::now() + MOUNT_TIMEOUT;
        loop {
            if platform::mount_state(&drive.mount_point) == MountState::Mounted {
                return Ok(Running { child, mount_point: drive.mount_point.clone(), rc_port, rc_user, rc_pass });
            }
            let exited = child.try_wait().map_err(|err| AppError::io("watching rclone", err))?.is_some();
            if exited || Instant::now() >= deadline {
                if !exited {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                platform::release_mount_point(&drive.mount_point);
                let log = std::fs::read_to_string(&log_file).unwrap_or_default();
                let mut err = crate::rclone::classify_error(&log);
                if err.code == "rclone_failed" {
                    err.code = if exited { "mount_failed" } else { "mount_timeout" }.to_string();
                }
                return Err(err);
            }
            sleep(POLL);
        }
    }

    /// Status of one drive. Notices a mount whose process has died and reports it as failed.
    pub fn status(&self, id: &str) -> DriveStatus {
        let rc = {
            let mut guard = self.state.lock().unwrap();
            let state = &mut *guard;
            if state.starting.contains(id) {
                return DriveStatus::Starting;
            }
            let died = match state.running.get_mut(id) {
                None => {
                    return match state.failed.get(id) {
                        Some(detail) => DriveStatus::Failed { detail: detail.clone() },
                        None => DriveStatus::Stopped,
                    }
                }
                Some(running) => !matches!(running.child.try_wait(), Ok(None)),
            };
            if died {
                let running = state.running.remove(id).unwrap();
                // Clear what the dead process left behind, so the next mount can start cleanly.
                let _ = platform::unmount(&running.mount_point, true);
                platform::release_mount_point(&running.mount_point);
                let log = std::fs::read_to_string(self.log_file(id)).unwrap_or_default();
                let detail = last_error_line(&log);
                state.failed.insert(id.to_string(), detail.clone());
                return DriveStatus::Failed { detail };
            }
            let running = &state.running[id];
            (running.rc_port, running.rc_user.clone(), running.rc_pass.clone())
        };
        // The lock is released before asking rclone, which can take a moment.
        let (uploads_in_progress, uploads_queued) = self.pending_of(rc).unwrap_or((0, 0));
        DriveStatus::Mounted { uploads_in_progress, uploads_queued }
    }

    fn pending_of(&self, (port, user, pass): (u16, String, String)) -> Result<Pending> {
        let stats = self.rclone.rc(port, &user, &pass, "vfs/stats")?;
        let cache = &stats["diskCache"];
        Ok((cache["uploadsInProgress"].as_u64().unwrap_or(0), cache["uploadsQueued"].as_u64().unwrap_or(0)))
    }

    /// Uploads still to do for a mounted drive; `(0, 0)` when it is not mounted.
    pub fn pending(&self, id: &str) -> Result<Pending> {
        let rc = {
            let state = self.state.lock().unwrap();
            match state.running.get(id) {
                Some(running) => (running.rc_port, running.rc_user.clone(), running.rc_pass.clone()),
                None => return Ok((0, 0)),
            }
        };
        self.pending_of(rc)
    }

    /// Drop what is remembered about a drive that is not mounted (its last failure).
    pub fn forget(&self, id: &str) {
        self.state.lock().unwrap().failed.remove(id);
    }

    /// Ids of the mounted drives.
    pub fn mounted_ids(&self) -> Vec<String> {
        self.state.lock().unwrap().running.keys().cloned().collect()
    }

    /// Take a drive down.
    ///
    /// Without `force` this refuses while files are still uploading (`uploads_pending`) or a
    /// program has files open on the drive (`drive_in_use`). With `force` it goes down anyway;
    /// files that were not uploaded stay in the cache and are uploaded at the next mount.
    pub fn unmount(&self, id: &str, force: bool) -> Result<()> {
        if !force {
            // If rclone cannot be asked, it is safer to assume there is work left.
            let (in_progress, queued) = self.pending(id)?;
            if in_progress + queued > 0 {
                return Err(AppError::new("uploads_pending", (in_progress + queued).to_string()));
            }
        }
        let removed = {
            let mut state = self.state.lock().unwrap();
            state.failed.remove(id);
            state.running.remove(id)
        };
        let Some(mut running) = removed else { return Ok(()) };

        if cfg!(windows) {
            // WinFsp removes the drive when rclone exits; ask it to quit cleanly.
            let _ = self.rclone.rc(running.rc_port, &running.rc_user, &running.rc_pass, "core/quit");
        } else if let Err(err) = platform::unmount(&running.mount_point, force) {
            if matches!(running.child.try_wait(), Ok(None)) {
                // Still mounted and alive: keep managing it.
                self.state.lock().unwrap().running.insert(id.to_string(), running);
                return Err(err);
            }
        }

        let deadline = Instant::now() + EXIT_TIMEOUT;
        while matches!(running.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            sleep(POLL);
        }
        if matches!(running.child.try_wait(), Ok(None)) {
            let _ = running.child.kill();
        }
        let _ = running.child.wait();
        platform::release_mount_point(&running.mount_point);
        Ok(())
    }

    /// Total uploads still to do across all mounted drives.
    pub fn pending_total(&self) -> u64 {
        self.mounted_ids()
            .iter()
            .map(|id| self.pending(id).map(|(a, b)| a + b).unwrap_or(0))
            .sum()
    }

    /// Take every drive down (used when the app quits). Errors are returned per drive id.
    pub fn unmount_all(&self, force: bool) -> Vec<(String, AppError)> {
        self.mounted_ids()
            .into_iter()
            .filter_map(|id| self.unmount(&id, force).err().map(|err| (id, err)))
            .collect()
    }
}

/// A loopback port that is free right now.
fn free_port() -> Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| AppError::io("finding a free port", err))?;
    Ok(listener.local_addr().map_err(|err| AppError::io("finding a free port", err))?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_serializes_for_the_ui() {
        let mounted = DriveStatus::Mounted { uploads_in_progress: 1, uploads_queued: 2 };
        assert_eq!(
            serde_json::to_string(&mounted).unwrap(),
            r#"{"state":"mounted","uploadsInProgress":1,"uploadsQueued":2}"#
        );
        assert_eq!(serde_json::to_string(&DriveStatus::Stopped).unwrap(), r#"{"state":"stopped"}"#);
        assert_eq!(
            serde_json::to_string(&DriveStatus::Failed { detail: "x".into() }).unwrap(),
            r#"{"state":"failed","detail":"x"}"#
        );
    }
}
