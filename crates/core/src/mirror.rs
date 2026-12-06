//! Mirror mode: a complete copy of the bucket in a normal folder on this computer, kept in step
//! with the bucket in both directions by `rclone bisync`.
//!
//! Each running mirror drive has one thread. It runs bisync
//! - right after the drive is started,
//! - a few seconds after files in the folder change (once they stop changing),
//! - every minute, to bring in changes made elsewhere,
//! - when the user asks for it.
//!
//! The folder stays usable without internet: changes wait there until the bucket can be reached.
//! Nothing is ever deleted to recover from a problem: a run that cannot trust what it knows
//! about the last sync merges both sides instead (`--resync`), and bisync's safety stops (most
//! files changed or deleted at once, one side suddenly empty) are passed only when the user
//! says so.

use crate::config::{Connection, Drive};
use crate::error::{AppError, Result};
use crate::mount::DriveStatus;
use crate::rclone::{classify_error, conflict_name, last_error_line, BisyncOptions, Rclone, LOCAL_REMOTE, MIRROR_EXCLUDES};
use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{sleep, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often the folder is checked for changes.
const TICK: Duration = Duration::from_secs(3);
/// How often the bucket is checked for changes made elsewhere.
const REMOTE_POLL: Duration = Duration::from_secs(60);
/// How soon a failed sync (offline, say) is tried again.
const RETRY: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(200);
/// The log of a mirror drive is started over once it grows past this many bytes.
const MAX_LOG: u64 = 2 * 1024 * 1024;

/// Room left free on the disk after a mirror drive's copy, so that filling the disk with the
/// bucket never leaves the computer itself without space.
pub const RESERVE: u64 = 2_000_000_000; // 2 GB, as file managers count it
/// How soon a sync held back by disk space is tried again. Each try may list the whole bucket
/// (to size it) or download again what did not fit, so not every 30 seconds.
const DISK_RETRY: Duration = Duration::from_secs(10 * 60);

/// The disk cannot hold the bucket: detail is `"<bytes still needed> <bytes free>"`.
pub const DISK_SPACE_LOW: &str = "disk_space_low";
/// The disk is (nearly) full: less than `RESERVE` is left, or a download ran out of space.
pub const DISK_FULL: &str = "disk_full";

/// Whether this computer can hold a mirror copy of a bucket, as the setup dialog shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorSpace {
    pub bucket_bytes: u64,
    /// Already in the folder (when it exists): those bytes need not be downloaded again.
    pub local_bytes: u64,
    /// `None` when the free space cannot be read; the copy is then not held back.
    pub free_bytes: Option<u64>,
    /// What the first sync still has to download.
    pub needed_bytes: u64,
    /// The download fits and leaves `RESERVE` free.
    pub enough: bool,
}

impl MirrorSpace {
    pub fn new(bucket_bytes: u64, local_bytes: u64, free_bytes: Option<u64>) -> Self {
        let needed_bytes = bucket_bytes.saturating_sub(local_bytes);
        let enough = free_bytes.is_none_or(|free| needed_bytes.saturating_add(RESERVE) <= free);
        Self { bucket_bytes, local_bytes, free_bytes, needed_bytes, enough }
    }

    /// Size the bucket and the disk for a mirror copy in `folder`.
    pub fn measure(rclone: &Rclone, connection: &Connection, secret: &str, bucket: &str, prefix: &str, folder: &Path) -> Result<Self> {
        let bucket_bytes = rclone.size(connection, secret, bucket, prefix)?;
        Ok(Self::new(bucket_bytes, folder_size(folder), crate::platform::free_space(folder)))
    }

    fn check(&self) -> Result<()> {
        if self.enough {
            return Ok(());
        }
        Err(AppError::new(DISK_SPACE_LOW, format!("{} {}", self.needed_bytes, self.free_bytes.unwrap_or(0))))
    }
}

/// Problem codes of bisync's safety stops. The UI asks before `sync_now` goes past them.
pub const LOCAL_EMPTY: &str = "mirror_local_empty";
pub const BUCKET_EMPTY: &str = "mirror_bucket_empty";
pub const TOO_MANY_CHANGES: &str = "mirror_too_many_changes";

/// Returned by a run that was ended because the drive is being stopped.
const STOPPED: &str = "stopped";

#[derive(Default)]
struct Shared {
    stop: bool,
    sync_now: bool,
    syncing: bool,
    changes_waiting: bool,
    last_synced: Option<u64>,
    problem: Option<AppError>,
    /// The bisync run in progress, so that stopping the drive can end it.
    child: Option<Child>,
}

type Signal = Arc<(Mutex<Shared>, Condvar)>;

struct Worker {
    shared: Signal,
    thread: JoinHandle<()>,
}

pub struct MirrorManager {
    rclone: Rclone,
    cache_root: PathBuf,
    log_dir: PathBuf,
    workers: Mutex<HashMap<String, Worker>>,
}

impl MirrorManager {
    pub fn new(rclone: Rclone, cache_root: PathBuf, log_dir: PathBuf) -> Self {
        Self { rclone, cache_root, log_dir, workers: Mutex::new(HashMap::new()) }
    }

    /// Where bisync keeps the listings of the last run. Inside the drive's cache folder, so
    /// removing the drive removes it too.
    pub fn workdir(&self, id: &str) -> PathBuf {
        self.cache_root.join(id).join("bisync")
    }

    /// Forget what is known about the last sync, so the next start merges both sides. Used
    /// when the drive's settings change: the old listings describe another place.
    pub fn reset(&self, id: &str) {
        let _ = fs::remove_dir_all(self.workdir(id));
        let _ = fs::remove_dir_all(self.cache_root.join(id).join("hashes"));
    }

    pub fn is_active(&self, id: &str) -> bool {
        self.workers.lock().unwrap().contains_key(id)
    }

    pub fn running_ids(&self) -> Vec<String> {
        self.workers.lock().unwrap().keys().cloned().collect()
    }

    /// Start keeping the drive's folder in step with its bucket. Returns at once: the first
    /// sync runs in the background, and works offline too (it waits for the bucket).
    pub fn start(&self, drive: &Drive, secret: &str) -> Result<()> {
        let mut workers = self.workers.lock().unwrap();
        if workers.contains_key(&drive.id) {
            return Err(AppError::new("already_mounted", "the drive is already syncing"));
        }
        crate::platform::validate_mirror_folder(&drive.mount_point)?;
        let workdir = self.workdir(&drive.id);
        for dir in [Path::new(&drive.mount_point), &workdir, &self.log_dir] {
            fs::create_dir_all(dir).map_err(|err| AppError::io("creating the drive folders", err))?;
        }
        let shared: Signal = Arc::default();
        let job = Job {
            rclone: self.rclone.clone(),
            drive: drive.clone(),
            secret: secret.to_string(),
            workdir,
            hash_cache: self.cache_root.join(&drive.id).join("hashes"),
            log_file: self.log_dir.join(format!("{}.log", drive.id)),
            shared: shared.clone(),
        };
        let thread = std::thread::Builder::new()
            .name(format!("mirror-{}", drive.id))
            .spawn(move || job.run())
            .map_err(|err| AppError::io("starting the sync", err))?;
        workers.insert(drive.id.clone(), Worker { shared, thread });
        Ok(())
    }

    /// Stop syncing. A run in progress is ended; the next start picks up where it left off,
    /// and changes made in the folder meanwhile are sent then.
    pub fn stop(&self, id: &str) {
        let Some(worker) = self.workers.lock().unwrap().remove(id) else { return };
        {
            let (lock, signal) = &*worker.shared;
            let mut shared = lock.lock().unwrap();
            shared.stop = true;
            if let Some(child) = shared.child.as_mut() {
                let _ = child.kill();
            }
            signal.notify_all();
        }
        let _ = worker.thread.join();
    }

    pub fn stop_all(&self) {
        for id in self.running_ids() {
            self.stop(&id);
        }
    }

    /// Sync now instead of waiting. When the last sync hit one of bisync's safety stops, this
    /// run goes past it (the UI asks the user first): `LOCAL_EMPTY` and `BUCKET_EMPTY` merge
    /// both sides back together, `TOO_MANY_CHANGES` lets the changes through.
    pub fn sync_now(&self, id: &str) -> Result<()> {
        let workers = self.workers.lock().unwrap();
        let worker = workers.get(id).ok_or_else(|| AppError::new("not_mounted", "the drive is not syncing"))?;
        let (lock, signal) = &*worker.shared;
        lock.lock().unwrap().sync_now = true;
        signal.notify_all();
        Ok(())
    }

    /// Status of a running mirror drive; `None` when it is not running.
    pub fn status(&self, id: &str) -> Option<DriveStatus> {
        let workers = self.workers.lock().unwrap();
        let shared = workers.get(id)?.shared.0.lock().unwrap();
        Some(DriveStatus::Mirroring {
            syncing: shared.syncing,
            changes_waiting: shared.changes_waiting,
            last_synced: shared.last_synced,
            problem: shared.problem.clone(),
        })
    }
}

/// Everything the sync thread of one drive works with.
struct Job {
    rclone: Rclone,
    drive: Drive,
    secret: String,
    workdir: PathBuf,
    hash_cache: PathBuf,
    log_file: PathBuf,
    shared: Signal,
}

impl Job {
    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.0.lock().unwrap()
    }

    fn run(self) {
        let folder = PathBuf::from(&self.drive.mount_point);
        // Fingerprint of the folder right after the last successful sync, and at the last tick.
        let mut synced: Option<u64> = None;
        let mut previous: Option<u64> = None;
        let mut next_run = Instant::now();
        // Set when bisync says its listings cannot be trusted any more.
        let mut needs_resync = false;
        loop {
            let (requested, last_problem) = {
                let mut shared = self.lock();
                if shared.stop {
                    return;
                }
                (std::mem::take(&mut shared.sync_now), shared.problem.as_ref().map(|p| p.code.clone()))
            };
            let current = fingerprint(&folder);
            let changed = synced != Some(current);
            // Wait for a change to settle (a copy in progress) before sending it.
            let settled = previous == Some(current);
            self.lock().changes_waiting = changed;

            if requested || Instant::now() >= next_run || (changed && settled && last_problem.is_none()) {
                let code = last_problem.as_deref();
                let resync = needs_resync
                    || listings_missing(&self.workdir)
                    || (requested && matches!(code, Some(LOCAL_EMPTY | BUCKET_EMPTY)));
                let force = requested && code == Some(TOO_MANY_CHANGES);
                self.lock().syncing = true;
                let result = self.bisync(&folder, resync, force);
                // Changes made while the run was going may have been missed by it: compare the
                // next ticks with the folder as it was when the run started. Files the run
                // brought in then cause one more, quick run that finds nothing to do.
                let after = fingerprint(&folder);
                let mut shared = self.lock();
                shared.syncing = false;
                match result {
                    Ok(()) => {
                        needs_resync = false;
                        synced = Some(current);
                        shared.changes_waiting = after != current;
                        shared.problem = None;
                        shared.last_synced = Some(unix_now());
                        next_run = Instant::now() + REMOTE_POLL;
                    }
                    Err(err) if err.code == STOPPED => return,
                    Err(err) => {
                        needs_resync = err.detail.to_lowercase().contains("must run --resync");
                        let disk = err.code == DISK_SPACE_LOW || err.code == DISK_FULL;
                        next_run = Instant::now() + if disk { DISK_RETRY } else { RETRY };
                        shared.problem = Some(err);
                    }
                }
                previous = Some(after);
            } else {
                previous = Some(current);
            }

            let (lock, signal) = &*self.shared;
            let guard = lock.lock().unwrap();
            let _ = signal.wait_timeout_while(guard, TICK, |shared| !shared.stop && !shared.sync_now);
        }
    }

    /// Before a resync: a file that is in both places with different content would lose the
    /// bucket's version (this computer's wins). Save the bucket's version next to it first, as
    /// `name.dari-bucket<n>.ext`, the way a conflict is kept; the resync then uploads it too.
    fn keep_bucket_versions(&self, folder: &Path) -> Result<()> {
        let differ = self.workdir.join("differ.txt");
        let _ = fs::remove_file(&differ);
        let mut args = vec![
            "check".to_string(),
            format!("{LOCAL_REMOTE}:"),
            self.drive.remote_path(),
            format!("--differ={}", differ.display()),
            format!("--cache-dir={}", self.hash_cache.display()),
            "--use-server-modtime".to_string(),
            "--fast-list".to_string(),
            "--contimeout=15s".to_string(),
            "--timeout=60s".to_string(),
        ];
        args.extend(MIRROR_EXCLUDES.iter().map(|arg| arg.to_string()));
        let output = self.rclone.run_mirror(&self.drive, &self.secret, &args)?;
        // `check` fails when it finds differences, so its exit code alone says little.
        let Ok(list) = fs::read_to_string(&differ) else {
            return Err(classify_bisync(&String::from_utf8_lossy(&output.stderr)));
        };
        for path in list.lines().map(str::trim).filter(|line| !line.is_empty()) {
            let target = (1..)
                .map(|n| conflict_name(path, n))
                .find(|name| !folder.join(name).exists())
                .expect("some number is free");
            let args = [
                "copyto".to_string(),
                format!("{}/{path}", self.drive.remote_path()),
                format!("{LOCAL_REMOTE}:{target}"),
                format!("--cache-dir={}", self.hash_cache.display()),
                "--use-server-modtime".to_string(),
            ];
            let output = self.rclone.run_mirror(&self.drive, &self.secret, &args)?;
            if !output.status.success() {
                return Err(classify_bisync(&String::from_utf8_lossy(&output.stderr)));
            }
        }
        let _ = fs::remove_file(&differ);
        Ok(())
    }

    /// One bisync run. Ends early, with `STOPPED`, when the drive is stopped meanwhile.
    fn bisync(&self, folder: &Path, resync: bool, force: bool) -> Result<()> {
        // A deleted folder comes back empty; bisync then refuses to empty the bucket too.
        fs::create_dir_all(folder).map_err(|err| AppError::io("creating the drive folder", err))?;
        clear_stale_locks(&self.workdir);
        // Never fill the disk: hold back while it is nearly full, and before a merge (which
        // downloads everything the folder lacks) check that the bucket fits.
        if let Some(free) = crate::platform::free_space(folder) {
            if free < RESERVE {
                return Err(AppError::new(DISK_FULL, free.to_string()));
            }
        }
        if resync {
            let drive = &self.drive;
            MirrorSpace::measure(&self.rclone, &drive.connection, &self.secret, &drive.bucket, &drive.prefix, folder)?.check()?;
        }
        let folder_has_files = fs::read_dir(folder).map(|mut entries| entries.next().is_some()).unwrap_or(false);
        if resync && folder_has_files {
            self.keep_bucket_versions(folder)?;
        }
        // The log keeps the history of recent runs; this run's part starts at `start`.
        let start = match fs::metadata(&self.log_file) {
            Ok(meta) if meta.len() > MAX_LOG => {
                let _ = fs::remove_file(&self.log_file);
                0
            }
            Ok(meta) => meta.len(),
            Err(_) => 0,
        };
        let options = BisyncOptions {
            workdir: self.workdir.clone(),
            hash_cache: self.hash_cache.clone(),
            log_file: self.log_file.clone(),
            resync,
            force,
        };
        let child = self.rclone.spawn_bisync(&self.drive, &self.secret, &options)?;
        {
            let mut shared = self.lock();
            shared.child = Some(child);
            if shared.stop {
                if let Some(child) = shared.child.as_mut() {
                    let _ = child.kill();
                }
            }
        }
        let status = loop {
            sleep(POLL);
            let mut shared = self.lock();
            let Some(child) = shared.child.as_mut() else { break None };
            match child.try_wait() {
                Ok(None) => continue,
                Ok(Some(status)) => {
                    shared.child = None;
                    break Some(status);
                }
                Err(err) => {
                    shared.child = None;
                    return Err(AppError::io("watching rclone", err));
                }
            }
        };
        if self.lock().stop {
            return Err(AppError::new(STOPPED, ""));
        }
        if status.is_some_and(|status| status.success()) {
            return Ok(());
        }
        let log = fs::read(&self.log_file).unwrap_or_default();
        let run = log.get(start as usize..).unwrap_or_default();
        Err(classify_bisync(&String::from_utf8_lossy(run)))
    }
}

/// Explain why a bisync run failed, from its log.
pub fn classify_bisync(log: &str) -> AppError {
    // Only the lines that report a problem: file names in INFO lines must not count.
    let problems: String = log
        .lines()
        .filter(|line| ["ERROR", "CRITICAL", "NOTICE: Failed", "Bisync aborted", "Safety abort"].iter().any(|mark| line.contains(mark)))
        .collect::<Vec<_>>()
        .join("\n");
    let lower = problems.to_lowercase();
    let code = if lower.contains("no space left on device") || lower.contains("not enough space on the disk") {
        DISK_FULL.to_string()
    } else if lower.contains("empty current path1 listing") {
        LOCAL_EMPTY.to_string()
    } else if lower.contains("empty current path2 listing") {
        BUCKET_EMPTY.to_string()
    } else if lower.contains("safety abort") || lower.contains("too many deletes") {
        TOO_MANY_CHANGES.to_string()
    } else {
        match classify_error(&problems).code.as_str() {
            "rclone_failed" => "mirror_failed".to_string(),
            other => other.to_string(),
        }
    };
    let mut detail = last_error_line(if problems.is_empty() { log } else { &problems });
    // `run` looks for this hint to recover by merging, whatever line is shown.
    if lower.contains("must run --resync") && !detail.to_lowercase().contains("must run --resync") {
        detail.push_str(" (must run --resync)");
    }
    AppError::new(&code, detail)
}

/// True when bisync has no usable listings of a last run: there was none yet, the drive was
/// changed, or the last listings are empty (bisync refuses to compare against an empty one).
fn listings_missing(workdir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(workdir) else { return true };
    let names: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    let listing = |suffix: &str| names.iter().find(|path| path.to_string_lossy().ends_with(suffix)).cloned();
    match (listing(".path1.lst"), listing(".path2.lst")) {
        (Some(path1), Some(_)) => {
            let text = fs::read_to_string(path1).unwrap_or_default();
            !text.lines().any(|line| !line.starts_with('#') && !line.trim().is_empty())
        }
        _ => true,
    }
}

/// Only this thread runs bisync in its work folder, so a lock file there is left over from a
/// run that was ended (stop, quit, crash).
fn clear_stale_locks(workdir: &Path) {
    let Ok(entries) = fs::read_dir(workdir) else { return };
    for entry in entries.flatten() {
        if entry.path().extension().is_some_and(|ext| ext == "lck") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Visit every file and folder under `dir`, in a fixed order, without following links.
fn walk(dir: &Path, mut visit: impl FnMut(&Path, &fs::Metadata)) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            // Read from the file itself, not following links. `DirEntry::metadata` would be
            // cheaper, but on Windows it returns the copy kept in the folder's index, which NTFS
            // updates late: right after a write, two walks could then see different sizes/times.
            let Ok(meta) = fs::symlink_metadata(entry.path()) else { continue };
            visit(&entry.path(), &meta);
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
}

/// A number that changes when any file or folder in `dir` is added, removed, resized or
/// modified. Cheap enough to take every few seconds: it only reads metadata.
fn fingerprint(dir: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    walk(dir, |path, meta| {
        path.hash(&mut hasher);
        meta.len().hash(&mut hasher);
        meta.is_dir().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().hash(&mut hasher);
        }
    });
    hasher.finish()
}

/// Total size of the files under `dir`; 0 when it does not exist.
fn folder_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    walk(dir, |_, meta| {
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    });
    total
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bisync_failures_are_classified() {
        let cases = [
            ("ERROR : Empty current Path1 listing. Cannot sync to an empty directory: x\nERROR : Bisync critical error: empty current Path1 listing: x", LOCAL_EMPTY),
            ("ERROR : Bisync critical error: empty current Path2 listing: x", BUCKET_EMPTY),
            ("ERROR : Safety abort: all files were changed on Path2 \"awan:b/\". Run with --force if desired.", TOO_MANY_CHANGES),
            ("ERROR : Safety abort: too many deletes (>50%, 8 of 11) on Path1 \"/x\". Run with --force if desired.", TOO_MANY_CHANGES),
            ("ERROR : S3 bucket b: error reading source root directory: dial tcp 127.0.0.1:9: connect: connection refused", "endpoint_unreachable"),
            ("ERROR : api error InvalidAccessKeyId: The key does not exist\nERROR : Bisync aborted. Must run --resync to recover.", "auth_failed"),
            ("ERROR : Bisync critical error: something new\nERROR : Bisync aborted. Error is retryable without --resync due to --resilient mode.", "mirror_failed"),
        ];
        for (log, code) in cases {
            assert_eq!(classify_bisync(log).code, code, "{log}");
        }
        // File names in INFO lines are not problems.
        let log = "INFO  : - Path1 File was new - forbidden-timeout.txt\nERROR : Bisync critical error: odd";
        assert_eq!(classify_bisync(log).code, "mirror_failed");
        // The resync hint survives, so the next run can recover by merging.
        let log = "ERROR : Bisync critical error: odd\nERROR : Bisync aborted. Must run --resync to recover.\nNOTICE: Failed to bisync: bisync aborted";
        assert!(classify_bisync(log).detail.to_lowercase().contains("must run --resync"));
    }

    #[test]
    fn disk_space() {
        const GB: u64 = 1_000_000_000;
        // 100 GB bucket, 40 GB free: not enough.
        let space = MirrorSpace::new(100 * GB, 0, Some(40 * GB));
        assert_eq!(space.needed_bytes, 100 * GB);
        assert!(!space.enough);
        let err = space.check().unwrap_err();
        assert_eq!((err.code.as_str(), err.detail.as_str()), (DISK_SPACE_LOW, "100000000000 40000000000"));
        // What is already in the folder need not be downloaded again.
        assert!(MirrorSpace::new(100 * GB, 70 * GB, Some(40 * GB)).enough);
        // The reserve must stay free.
        assert!(!MirrorSpace::new(10 * GB, 0, Some(10 * GB + RESERVE - 1)).enough);
        assert!(MirrorSpace::new(10 * GB, 0, Some(10 * GB + RESERVE)).enough);
        // Unknown free space does not hold the copy back.
        assert!(MirrorSpace::new(100 * GB, 0, None).enough);
        // Out of space in the middle of a run.
        assert_eq!(classify_bisync("ERROR : big.iso: Failed to copy: write /x/big.iso.partial: no space left on device").code, DISK_FULL);
        assert_eq!(classify_bisync("ERROR : big.iso: Failed to copy: There is not enough space on the disk.").code, DISK_FULL);

        let dir = std::env::temp_dir().join(format!("awan-size-{}", crate::random_hex(6)));
        assert_eq!(folder_size(&dir), 0);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.bin"), [0u8; 1000]).unwrap();
        fs::write(dir.join("sub/b.bin"), [0u8; 234]).unwrap();
        assert_eq!(folder_size(&dir), 1234);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn listings_and_fingerprints() {
        let dir = std::env::temp_dir().join(format!("awan-mirror-{}", crate::random_hex(6)));
        let work = dir.join("work");
        fs::create_dir_all(&work).unwrap();
        assert!(listings_missing(&work));
        fs::write(work.join("a..b.path1.lst"), "# bisync listing v1\n").unwrap();
        fs::write(work.join("a..b.path2.lst"), "# bisync listing v1\n").unwrap();
        assert!(listings_missing(&work), "empty listings cannot be compared against");
        fs::write(work.join("a..b.path1.lst"), "# bisync listing v1\n-  7 - - 2026-01-01T00:00:00Z \"x.txt\"\n").unwrap();
        assert!(!listings_missing(&work));
        fs::write(work.join("a..b.lck"), "").unwrap();
        clear_stale_locks(&work);
        assert!(!work.join("a..b.lck").exists());

        let folder = dir.join("folder");
        fs::create_dir_all(folder.join("sub")).unwrap();
        let empty = fingerprint(&folder);
        fs::write(folder.join("sub/file.txt"), "one").unwrap();
        let one = fingerprint(&folder);
        assert_ne!(empty, one);
        assert_eq!(one, fingerprint(&folder));
        fs::write(folder.join("sub/file.txt"), "longer").unwrap();
        assert_ne!(one, fingerprint(&folder));
        fs::remove_dir_all(dir).unwrap();
    }
}
