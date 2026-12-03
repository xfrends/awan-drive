//! Awan Drive core: everything the app does that is not user interface.
//!
//! `Core` ties the parts together: the drive list (`config`), secret keys (`secrets`), the
//! bundled rclone (`rclone`), and the running mounts (`mount`). The desktop app is a thin layer
//! of commands over it, and the tests drive it directly.

pub mod config;
pub mod error;
pub mod mount;
pub mod platform;
pub mod rclone;
pub mod secrets;

use config::{Connection, Drive, Store};
use error::{AppError, Result};
use mount::{DriveStatus, MountManager};
use rclone::Rclone;
use secrets::SecretStore;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

/// Random lowercase hex string of `bytes` bytes (ids, local passwords).
pub fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    getrandom::getrandom(&mut buffer).expect("the operating system provides randomness");
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Folders the app keeps its files in.
pub struct Paths {
    /// `drives.json` and the empty rclone config.
    pub config_dir: PathBuf,
    /// The file cache of every drive, one folder per drive id.
    pub cache_dir: PathBuf,
    /// One rclone log per drive id.
    pub log_dir: PathBuf,
}

/// What the setup dialog sends to create a drive or change an existing one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveInput {
    /// `None` creates a new drive.
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(flatten)]
    pub connection: Connection,
    /// `None` keeps the saved secret key (only possible when changing a drive).
    #[serde(default)]
    pub secret_access_key: Option<String>,
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
    pub mount_point: String,
    pub cache_gb: u32,
    pub auto_mount: bool,
}

/// A drive together with its current status, as the drive list shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveView {
    #[serde(flatten)]
    pub drive: Drive,
    pub status: DriveStatus,
}

pub struct Core {
    store: Store,
    /// Held while the drive list is read, changed and written back.
    store_lock: Mutex<()>,
    secrets: Box<dyn SecretStore>,
    rclone: Rclone,
    mounts: MountManager,
}

impl Core {
    pub fn new(paths: Paths, rclone_bin: PathBuf, secrets: Box<dyn SecretStore>) -> Result<Self> {
        let rclone = Rclone::new(rclone_bin, &paths.config_dir)?;
        Ok(Self {
            store: Store::new(&paths.config_dir),
            store_lock: Mutex::new(()),
            secrets,
            mounts: MountManager::new(rclone.clone(), paths.cache_dir, paths.log_dir),
            rclone,
        })
    }

    pub fn drives(&self) -> Result<Vec<DriveView>> {
        let drives = self.store.load()?;
        Ok(drives
            .into_iter()
            .map(|drive| DriveView { status: self.mounts.status(&drive.id), drive })
            .collect())
    }

    fn drive(&self, id: &str) -> Result<Drive> {
        self.store
            .load()?
            .into_iter()
            .find(|drive| drive.id == id)
            .ok_or_else(|| AppError::new("not_found", "the drive no longer exists"))
    }

    /// The secret to use: the one just typed, or the saved one of the drive being changed.
    fn resolve_secret(&self, typed: Option<&str>, drive_id: Option<&str>) -> Result<String> {
        match (typed, drive_id) {
            (Some(secret), _) if !secret.is_empty() => Ok(secret.to_string()),
            (_, Some(id)) => self.secrets.get(id),
            _ => Err(AppError::invalid("secret key is required")),
        }
    }

    /// Check the credentials and return the buckets they can see.
    pub fn list_buckets(&self, connection: &Connection, secret: Option<&str>, drive_id: Option<&str>) -> Result<Vec<String>> {
        connection.validate()?;
        let secret = self.resolve_secret(secret, drive_id)?;
        self.rclone.list_buckets(connection, &secret)
    }

    /// Check that a bucket (and the folder inside it) can be opened with the credentials.
    pub fn check_bucket(
        &self,
        connection: &Connection,
        secret: Option<&str>,
        drive_id: Option<&str>,
        bucket: &str,
        prefix: &str,
    ) -> Result<()> {
        connection.validate()?;
        config::validate_bucket(bucket)?;
        config::validate_prefix(prefix)?;
        let secret = self.resolve_secret(secret, drive_id)?;
        self.rclone.check_bucket(connection, &secret, bucket, prefix)
    }

    /// Create a drive, or change one (which must not be mounted at that moment).
    pub fn save_drive(&self, input: DriveInput) -> Result<Drive> {
        let _guard = self.store_lock.lock().unwrap();
        let mut drives = self.store.load()?;
        let existing = match &input.id {
            Some(id) => Some(
                drives
                    .iter()
                    .position(|drive| &drive.id == id)
                    .ok_or_else(|| AppError::new("not_found", "the drive no longer exists"))?,
            ),
            None => None,
        };
        let id = input.id.clone().unwrap_or_else(|| format!("d{}", random_hex(6)));
        if existing.is_some() && self.mounts.is_active(&id) {
            return Err(AppError::new("drive_mounted", "unmount the drive before changing it"));
        }
        let secret = input.secret_access_key.as_deref().filter(|secret| !secret.is_empty());
        if existing.is_none() && secret.is_none() {
            return Err(AppError::invalid("secret key is required"));
        }

        let drive = Drive {
            id: id.clone(),
            name: input.name,
            connection: input.connection,
            bucket: input.bucket,
            prefix: input.prefix,
            mount_point: input.mount_point,
            cache_gb: input.cache_gb,
            auto_mount: input.auto_mount,
        };
        drive.validate()?;
        for other in drives.iter().filter(|other| other.id != id) {
            if other.name.eq_ignore_ascii_case(&drive.name) {
                return Err(AppError::new("name_taken", "another drive already has this name"));
            }
            if other.mount_point.eq_ignore_ascii_case(&drive.mount_point) {
                return Err(AppError::new("mount_point_taken", "another drive already uses this location"));
            }
        }

        if let Some(secret) = secret {
            self.secrets.set(&id, secret)?;
        }
        match existing {
            Some(index) => drives[index] = drive.clone(),
            None => drives.push(drive.clone()),
        }
        self.store.save(&drives)?;
        Ok(drive)
    }

    /// Remove a drive from the app: its settings, saved secret key and local cache. Nothing in
    /// the bucket is touched. The drive must not be mounted.
    pub fn delete_drive(&self, id: &str) -> Result<()> {
        let _guard = self.store_lock.lock().unwrap();
        if self.mounts.is_active(id) {
            return Err(AppError::new("drive_mounted", "unmount the drive before removing it"));
        }
        let mut drives = self.store.load()?;
        let before = drives.len();
        drives.retain(|drive| drive.id != id);
        if drives.len() == before {
            return Err(AppError::new("not_found", "the drive no longer exists"));
        }
        self.store.save(&drives)?;
        self.secrets.delete(id)?;
        let _ = std::fs::remove_dir_all(self.mounts.cache_dir(id));
        let _ = std::fs::remove_file(self.mounts.log_file(id));
        self.mounts.forget(id);
        Ok(())
    }

    pub fn mount(&self, id: &str) -> Result<()> {
        let drive = self.drive(id)?;
        let secret = self.secrets.get(id)?;
        self.mounts.mount(&drive, &secret)
    }

    pub fn unmount(&self, id: &str, force: bool) -> Result<()> {
        self.mounts.unmount(id, force)
    }

    /// Mount every drive marked "mount at start". Failures show up in the drive's status.
    pub fn mount_auto(&self) {
        let Ok(drives) = self.store.load() else { return };
        for drive in drives.iter().filter(|drive| drive.auto_mount) {
            let _ = self.mount(&drive.id);
        }
    }

    /// Path to open in the file manager for a mounted drive.
    pub fn open_path(&self, id: &str) -> Result<String> {
        let drive = self.drive(id)?;
        if !self.mounts.is_active(id) {
            return Err(AppError::new("not_mounted", "the drive is not mounted"));
        }
        Ok(platform::open_path(&drive.mount_point))
    }

    /// Uploads that have not reached their bucket yet, over all drives.
    pub fn pending_uploads(&self) -> u64 {
        self.mounts.pending_total()
    }

    /// Take all drives down before the app exits.
    pub fn shutdown(&self, force: bool) -> Vec<(String, AppError)> {
        self.mounts.unmount_all(force)
    }
}
