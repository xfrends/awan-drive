//! What differs between Linux and Windows: where a drive may be mounted, how to tell whether
//! it is mounted, how to unmount it, and which system component the mount needs.

use crate::error::{AppError, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MountState {
    NotMounted,
    Mounted,
    /// Linux only: the mount entry exists but the process behind it is gone.
    Stale,
}

/// Facts about this machine that the UI needs to build the "Drive" step.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    /// "linux" or "windows".
    pub os: &'static str,
    /// Linux: the folder new drives are mounted under (`~/AwanDrive`). Windows: empty.
    pub mount_base: String,
    /// Windows: drive letters not in use, e.g. `["S:", "T:"]`. Linux: empty.
    pub free_letters: Vec<String>,
    /// False when the mount component (FUSE 3 on Linux, WinFsp on Windows) is missing.
    pub mount_support: bool,
}

pub fn info() -> PlatformInfo {
    PlatformInfo {
        os: if cfg!(windows) { "windows" } else { "linux" },
        mount_base: mount_base().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        free_letters: free_letters(),
        mount_support: mount_support(),
    }
}

// ---------- Linux (and other Unix) ----------

#[cfg(unix)]
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg(unix)]
pub fn mount_base() -> Option<PathBuf> {
    home().map(|home| home.join("AwanDrive"))
}

#[cfg(unix)]
pub fn free_letters() -> Vec<String> {
    Vec::new()
}

#[cfg(unix)]
pub fn mount_support() -> bool {
    find_in_path("fusermount3").is_some()
}

#[cfg(unix)]
fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).map(|dir| dir.join(name)).find(|candidate| candidate.is_file())
}

/// A mount point must be a folder inside the home directory, so the app never mounts over
/// system locations and needs no extra permissions.
#[cfg(unix)]
pub fn validate_mount_point(mount_point: &str) -> Result<()> {
    use std::path::Component;
    let path = Path::new(mount_point);
    let home = home().ok_or_else(|| AppError::new("mount_point_invalid", "home directory is unknown"))?;
    let normal = path.is_absolute() && path.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    if !normal || !path.starts_with(&home) || path == home {
        return Err(AppError::new("mount_point_invalid", "the folder must be inside your home directory"));
    }
    Ok(())
}

#[cfg(unix)]
pub fn mount_state(mount_point: &str) -> MountState {
    use std::os::unix::fs::MetadataExt;
    let path = Path::new(mount_point);
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        // ENOTCONN: "Transport endpoint is not connected", a FUSE mount whose process died.
        Err(err) if err.raw_os_error() == Some(107) => return MountState::Stale,
        Err(_) => return MountState::NotMounted,
    };
    // A mounted folder lives on a different device than its parent.
    match path.parent().and_then(|parent| std::fs::metadata(parent).ok()) {
        Some(parent) if parent.dev() != meta.dev() => MountState::Mounted,
        _ => MountState::NotMounted,
    }
}

/// Make the mount folder ready: create it, clear a stale mount, refuse a folder with files in it.
#[cfg(unix)]
pub fn prepare_mount_point(mount_point: &str) -> Result<()> {
    validate_mount_point(mount_point)?;
    match mount_state(mount_point) {
        MountState::Mounted => return Err(AppError::new("mount_point_busy", "something is already mounted there")),
        MountState::Stale => {
            let _ = fusermount(&["-uz", mount_point]);
        }
        MountState::NotMounted => {}
    }
    std::fs::create_dir_all(mount_point).map_err(|err| AppError::io("creating the drive folder", err))?;
    let mut entries = std::fs::read_dir(mount_point).map_err(|err| AppError::io("reading the drive folder", err))?;
    if entries.next().is_some() {
        return Err(AppError::new("mount_point_busy", "the folder is not empty"));
    }
    Ok(())
}

#[cfg(unix)]
fn fusermount(args: &[&str]) -> std::result::Result<(), String> {
    let output = std::process::Command::new("fusermount3")
        .args(args)
        .output()
        .map_err(|err| format!("fusermount3: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Ask the kernel to unmount. `lazy` detaches even while files are open.
#[cfg(unix)]
pub fn unmount(mount_point: &str, lazy: bool) -> Result<()> {
    fusermount(&[if lazy { "-uz" } else { "-u" }, mount_point]).map_err(|detail| {
        let code = if detail.contains("busy") { "drive_in_use" } else { "unmount_failed" };
        AppError::new(code, detail)
    })
}

/// Remove the (now empty) mount folder; kept if anything is in it.
#[cfg(unix)]
pub fn release_mount_point(mount_point: &str) {
    let _ = std::fs::remove_dir(mount_point);
}

// ---------- Windows ----------

#[cfg(windows)]
pub fn mount_base() -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn letter_in_use(letter: char) -> bool {
    Path::new(&format!("{letter}:\\")).exists()
}

#[cfg(windows)]
pub fn free_letters() -> Vec<String> {
    // Start from S so the first suggestion is easy to remember; A-C are left to the system.
    ('S'..='Z').chain('D'..='R').filter(|&l| !letter_in_use(l)).map(|l| format!("{l}:")).collect()
}

/// WinFsp is the driver rclone mounts through on Windows.
#[cfg(windows)]
pub fn mount_support() -> bool {
    ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(|var| std::env::var_os(var))
        .any(|dir| Path::new(&dir).join("WinFsp").join("bin").join("winfsp-x64.dll").exists()
            || Path::new(&dir).join("WinFsp").join("bin").join("winfsp-a64.dll").exists())
}

#[cfg(windows)]
pub fn validate_mount_point(mount_point: &str) -> Result<()> {
    let mut chars = mount_point.chars();
    let ok = matches!((chars.next(), chars.next(), chars.next()), (Some(letter), Some(':'), None) if letter.is_ascii_uppercase() && letter >= 'D');
    if !ok {
        return Err(AppError::new("mount_point_invalid", "choose a drive letter from D: to Z:"));
    }
    Ok(())
}

#[cfg(windows)]
pub fn mount_state(mount_point: &str) -> MountState {
    if Path::new(&format!("{mount_point}\\")).exists() {
        MountState::Mounted
    } else {
        MountState::NotMounted
    }
}

#[cfg(windows)]
pub fn prepare_mount_point(mount_point: &str) -> Result<()> {
    validate_mount_point(mount_point)?;
    if mount_state(mount_point) == MountState::Mounted {
        return Err(AppError::new("mount_point_busy", "the drive letter is already in use"));
    }
    Ok(())
}

/// On Windows the mount goes away when rclone exits; the mount manager stops the process.
#[cfg(windows)]
pub fn unmount(_mount_point: &str, _lazy: bool) -> Result<()> {
    Ok(())
}

#[cfg(windows)]
pub fn release_mount_point(_mount_point: &str) {}

/// The path to open in the file manager for a mounted drive.
pub fn open_path(mount_point: &str) -> String {
    if cfg!(windows) {
        format!("{mount_point}\\")
    } else {
        mount_point.to_string()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn mount_point_must_be_inside_home() {
        let home = home().unwrap();
        let inside = home.join("AwanDrive").join("Kantor");
        assert!(validate_mount_point(inside.to_str().unwrap()).is_ok());
        assert!(validate_mount_point(home.to_str().unwrap()).is_err());
        assert!(validate_mount_point("/etc/awan").is_err());
        assert!(validate_mount_point("relative/path").is_err());
        assert!(validate_mount_point(&format!("{}/../etc", inside.display())).is_err());
    }

    #[test]
    fn plain_folder_is_not_mounted() {
        let dir = std::env::temp_dir();
        assert_eq!(mount_state(dir.join("awan-does-not-exist").to_str().unwrap()), MountState::NotMounted);
    }
}
