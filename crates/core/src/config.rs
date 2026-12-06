//! Drive definitions and their storage in `drives.json`.
//!
//! Only non-secret settings live here. The secret access key is kept in the OS keyring
//! (see `secrets.rs`), keyed by the drive id.

use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// rclone's `provider` values for the S3 backend that the app offers.
pub const PROVIDERS: &[&str] = &["AWS", "Cloudflare", "Wasabi", "DigitalOcean", "Minio", "Other"];

pub const MIN_CACHE_GB: u32 = 1;
pub const MAX_CACHE_GB: u32 = 500;

/// How to reach the storage service (everything except the secret key).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub provider: String,
    /// Service URL; empty means the provider's default (AWS only).
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub region: String,
    pub access_key_id: String,
    #[serde(default)]
    pub force_path_style: bool,
}

/// How a drive's files reach this computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DriveMode {
    /// `rclone mount`: files are fetched when opened and kept in a size-limited cache.
    #[default]
    Stream,
    /// `rclone mount` without a read cache: every read streams from the bucket and nothing is
    /// downloaded to disk. Files written to the drive wait on disk only until they are uploaded.
    Direct,
    /// `rclone bisync`: a full copy in a normal folder, kept in step with the bucket both ways.
    Mirror,
}

impl DriveMode {
    /// Stream and direct drives are mounted (`mount.rs`); mirror drives are synced (`mirror.rs`).
    pub fn is_mounted(self) -> bool {
        self != DriveMode::Mirror
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Drive {
    pub id: String,
    /// Shown as the drive's label in the file manager.
    pub name: String,
    /// Drives saved before mirror mode existed are stream drives.
    #[serde(default)]
    pub mode: DriveMode,
    #[serde(flatten)]
    pub connection: Connection,
    pub bucket: String,
    /// Optional folder inside the bucket to use as the drive's root.
    #[serde(default)]
    pub prefix: String,
    /// Stream: where the drive is mounted. Linux: an absolute folder under the home directory;
    /// Windows: a drive letter like `S:`. Mirror: the folder that holds the copy, always
    /// `<mirror base>/<name>` (see `platform::mirror_base`).
    pub mount_point: String,
    /// Upper limit of the local file cache (stream drives only; direct drives keep no cache).
    pub cache_gb: u32,
    /// Mount when the app starts.
    pub auto_mount: bool,
}

impl Connection {
    pub fn validate(&self) -> Result<()> {
        if !PROVIDERS.contains(&self.provider.as_str()) {
            return Err(AppError::invalid("unknown provider"));
        }
        let endpoint = self.endpoint.as_str();
        if endpoint.is_empty() {
            if self.provider != "AWS" {
                return Err(AppError::invalid("endpoint is required for this provider"));
            }
        } else if !(endpoint.starts_with("https://") || endpoint.starts_with("http://"))
            || endpoint.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(AppError::invalid("endpoint must be an http(s) address"));
        }
        if self.region.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
            return Err(AppError::invalid("region contains invalid characters"));
        }
        if self.access_key_id.is_empty() || self.access_key_id.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(AppError::invalid("access key is required"));
        }
        Ok(())
    }
}

pub fn validate_bucket(bucket: &str) -> Result<()> {
    let ok_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let first_ok = bucket.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    if !first_ok || bucket.len() > 255 || !bucket.chars().all(ok_char) {
        return Err(AppError::invalid("bucket name is not valid"));
    }
    Ok(())
}

pub fn validate_prefix(prefix: &str) -> Result<()> {
    let bad = prefix.starts_with('/')
        || prefix.ends_with('/')
        || prefix.len() > 512
        || prefix.chars().any(|c| c.is_control())
        || prefix.split('/').any(|part| part == ".." || part == "." || (part.is_empty() && !prefix.is_empty()));
    if bad {
        return Err(AppError::invalid("folder inside the bucket is not valid"));
    }
    Ok(())
}

pub fn validate_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name != name.trim()
        || name.chars().count() > 40
        || name == "."
        || name == ".."
        || name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'));
    if bad {
        return Err(AppError::invalid("drive name is not valid"));
    }
    Ok(())
}

impl Drive {
    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        self.connection.validate()?;
        validate_bucket(&self.bucket)?;
        validate_prefix(&self.prefix)?;
        match self.mode {
            DriveMode::Stream | DriveMode::Direct => crate::platform::validate_mount_point(&self.mount_point)?,
            DriveMode::Mirror => crate::platform::validate_mirror_folder(&self.mount_point)?,
        }
        if !(MIN_CACHE_GB..=MAX_CACHE_GB).contains(&self.cache_gb) {
            return Err(AppError::invalid("cache size is out of range"));
        }
        Ok(())
    }

    /// The rclone path of the drive's root: `awan:bucket` or `awan:bucket/prefix`.
    pub fn remote_path(&self) -> String {
        crate::rclone::remote_path(&self.bucket, &self.prefix)
    }
}

#[derive(Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    drives: Vec<Drive>,
}

/// Reads and writes `drives.json`. Callers serialize access themselves (see `Core`).
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(config_dir: &Path) -> Self {
        Self { path: config_dir.join("drives.json") }
    }

    pub fn load(&self) -> Result<Vec<Drive>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(AppError::io("reading drives.json", err)),
        };
        let file: StoreFile =
            serde_json::from_str(&text).map_err(|err| AppError::new("config_corrupt", err.to_string()))?;
        Ok(file.drives)
    }

    /// Written to a temporary file first, then renamed, so a crash never leaves half a file.
    pub fn save(&self, drives: &[Drive]) -> Result<()> {
        let file = StoreFile { version: 1, drives: drives.to_vec() };
        let text = serde_json::to_string_pretty(&file).map_err(|err| AppError::new("io", err.to_string()))?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(|err| AppError::io("creating the config folder", err))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, text + "\n").map_err(|err| AppError::io("writing drives.json", err))?;
        fs::rename(&tmp, &self.path).map_err(|err| AppError::io("saving drives.json", err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection() -> Connection {
        Connection {
            provider: "Other".into(),
            endpoint: "https://s3.example.com".into(),
            region: "".into(),
            access_key_id: "AKID".into(),
            force_path_style: true,
        }
    }

    #[test]
    fn connection_rules() {
        assert!(connection().validate().is_ok());
        assert!(Connection { provider: "Nope".into(), ..connection() }.validate().is_err());
        assert!(Connection { endpoint: "".into(), ..connection() }.validate().is_err());
        assert!(Connection { endpoint: "".into(), provider: "AWS".into(), ..connection() }.validate().is_ok());
        assert!(Connection { endpoint: "s3.example.com".into(), ..connection() }.validate().is_err());
        assert!(Connection { endpoint: "https://a b".into(), ..connection() }.validate().is_err());
        assert!(Connection { region: "us east".into(), ..connection() }.validate().is_err());
        assert!(Connection { access_key_id: "".into(), ..connection() }.validate().is_err());
    }

    #[test]
    fn names_buckets_prefixes() {
        for ok in ["my-bucket", "a", "Bucket_1.backup"] {
            assert!(validate_bucket(ok).is_ok(), "{ok}");
        }
        for bad in ["", "-flag", "a/b", "a b", "../x"] {
            assert!(validate_bucket(bad).is_err(), "{bad}");
        }
        for ok in ["", "photos", "team/2026"] {
            assert!(validate_prefix(ok).is_ok(), "{ok}");
        }
        for bad in ["/photos", "photos/", "a//b", "a/../b", "."] {
            assert!(validate_prefix(bad).is_err(), "{bad}");
        }
        for ok in ["Kantor", "Foto Keluarga 2026"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", " x", "a/b", "a:b", "..", "x".repeat(41).as_str()] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn store_round_trip_keeps_flat_json() {
        let dir = std::env::temp_dir().join(format!("awan-store-{}", crate::random_hex(6)));
        let store = Store::new(&dir);
        assert_eq!(store.load().unwrap(), vec![]);
        let drive = Drive {
            id: "d1".into(),
            name: "Kantor".into(),
            mode: DriveMode::Mirror,
            connection: connection(),
            bucket: "files".into(),
            prefix: "".into(),
            mount_point: "/home/u/AwanDrive/Kantor".into(),
            cache_gb: 10,
            auto_mount: true,
        };
        store.save(&[drive.clone()]).unwrap();
        assert_eq!(store.load().unwrap(), vec![drive]);
        let text = fs::read_to_string(dir.join("drives.json")).unwrap();
        // Connection fields are flattened into the drive, in camelCase, and no secret is stored.
        assert!(text.contains("\"accessKeyId\": \"AKID\""));
        assert!(text.contains("\"mountPoint\""));
        assert!(!text.to_lowercase().contains("secret"));
        assert!(text.contains("\"mode\": \"mirror\""));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn drives_without_a_mode_are_stream_drives() {
        let json = r#"{"id":"d1","name":"Lama","provider":"Other","endpoint":"https://s3.example.com",
            "accessKeyId":"AKID","bucket":"files","mountPoint":"/home/u/AwanDrive/Lama","cacheGb":10,"autoMount":false}"#;
        let drive: Drive = serde_json::from_str(json).unwrap();
        assert_eq!(drive.mode, DriveMode::Stream);
    }
}
