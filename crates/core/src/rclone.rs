//! Everything that talks to the bundled rclone binary.
//!
//! The remote is never written to an rclone config file: each rclone process gets it through
//! `RCLONE_CONFIG_AWAN_*` environment variables, so the secret key stays out of files and out
//! of the process list.

use crate::config::{Connection, Drive};
use crate::error::{AppError, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Name of the remote that the environment variables define.
pub const REMOTE: &str = "awan";
/// Name of the remote over a mirror drive's folder: rclone's `hasher` over the local folder,
/// which remembers each file's MD5 so that only changed files are read again.
pub const LOCAL_REMOTE: &str = "awanlokal";

pub fn remote_path(bucket: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        format!("{REMOTE}:{bucket}")
    } else {
        format!("{REMOTE}:{bucket}/{prefix}")
    }
}

/// The environment that defines the `awan` remote for one rclone process.
pub fn remote_env(connection: &Connection, secret: &str) -> Vec<(String, String)> {
    let key = |name: &str| format!("RCLONE_CONFIG_{}_{name}", REMOTE.to_uppercase());
    let mut env = vec![
        (key("TYPE"), "s3".to_string()),
        (key("PROVIDER"), connection.provider.clone()),
        (key("ACCESS_KEY_ID"), connection.access_key_id.clone()),
        (key("SECRET_ACCESS_KEY"), secret.to_string()),
        (key("FORCE_PATH_STYLE"), connection.force_path_style.to_string()),
    ];
    if !connection.endpoint.is_empty() {
        env.push((key("ENDPOINT"), connection.endpoint.clone()));
    }
    if !connection.region.is_empty() {
        env.push((key("REGION"), connection.region.clone()));
    }
    env
}

/// What a mount needs besides the drive itself.
pub struct MountOptions {
    pub cache_dir: PathBuf,
    pub log_file: PathBuf,
    /// Loopback port of the mount's remote-control API (used for upload status and shutdown).
    pub rc_port: u16,
}

pub fn mount_args(drive: &Drive, options: &MountOptions) -> Vec<String> {
    let mut args = vec![
        "mount".to_string(),
        drive.remote_path(),
        drive.mount_point.clone(),
        format!("--cache-dir={}", options.cache_dir.display()),
        // How long a folder listing is trusted before the bucket is asked again.
        "--dir-cache-time=1m".to_string(),
        // Reading the exact modification time costs one request per file on S3; use the
        // upload time instead so large folders open quickly.
        "--use-server-modtime".to_string(),
        format!("--volname={}", drive.name),
        "--rc".to_string(),
        format!("--rc-addr=127.0.0.1:{}", options.rc_port),
        format!("--log-file={}", options.log_file.display()),
        "--log-level=INFO".to_string(),
    ];
    if drive.mode == crate::config::DriveMode::Direct {
        args.extend([
            // Reads stream straight from the bucket (read-ahead stays in memory). Only files
            // being written are held on disk, because most programs cannot save otherwise, and
            // they are removed from it soon after their upload.
            "--vfs-cache-mode=writes".to_string(),
            "--vfs-cache-max-age=0s".to_string(),
            "--vfs-cache-poll-interval=10s".to_string(),
        ]);
    } else {
        args.extend([
            // Files are cached on disk: reads download on demand, writes upload in the background.
            "--vfs-cache-mode=full".to_string(),
            format!("--vfs-cache-max-size={}G", drive.cache_gb),
        ]);
    }
    if cfg!(unix) {
        // The name shown as the "device" in `mount` and `df`.
        args.push(format!("--devname=awan-drive:{}", drive.bucket));
    }
    args
}

/// The environment that defines the `awanlokal` remote over a mirror drive's folder.
pub fn local_env(folder: &str) -> Vec<(String, String)> {
    let key = |name: &str| format!("RCLONE_CONFIG_{}_{name}", LOCAL_REMOTE.to_uppercase());
    vec![
        (key("TYPE"), "hasher".to_string()),
        (key("REMOTE"), folder.to_string()),
        (key("HASHES"), "md5".to_string()),
        // A remembered hash stays valid until the file's size or modification time changes.
        (key("MAX_AGE"), "off".to_string()),
    ]
}

/// What one `rclone bisync` run of a mirror drive needs besides the drive itself.
pub struct BisyncOptions {
    /// Where bisync keeps the listings of the last run (one folder per drive).
    pub workdir: PathBuf,
    /// Where the `hasher` remote keeps the remembered hashes of the folder's files.
    pub hash_cache: PathBuf,
    pub log_file: PathBuf,
    /// Merge both sides without deleting anything: needed on the first run, and to recover
    /// when the listings of the last run are gone or cannot be trusted.
    pub resync: bool,
    /// Go past bisync's safety stop when most files changed or were deleted at once.
    pub force: bool,
}

/// Suffix of the copy a conflict leaves behind: `laporan.dari-bucket1.docx` is the bucket's
/// version of `laporan.docx`, after both sides changed it.
pub const CONFLICT_SUFFIX: &str = "dari-bucket";

/// Files that are not the user's: lock files of office programs and the desktop trash. Left out
/// of every mirror operation.
pub const MIRROR_EXCLUDES: &[&str] = &["--exclude=.~lock.*#", "--exclude=~$*", "--exclude=.Trash-*/**"];

/// Name of the copy of `path` that keeps the bucket's version: `docs/laporan.docx` ->
/// `docs/laporan.dari-bucket<n>.docx`, as bisync names the loser of a conflict.
pub fn conflict_name(path: &str, n: u32) -> String {
    let (dir, file) = match path.rfind('/') {
        Some(slash) => path.split_at(slash + 1),
        None => ("", path),
    };
    match file.rfind('.') {
        Some(dot) if dot > 0 => format!("{dir}{}.{CONFLICT_SUFFIX}{n}{}", &file[..dot], &file[dot..]),
        _ => format!("{dir}{file}.{CONFLICT_SUFFIX}{n}"),
    }
}

pub fn bisync_args(drive: &Drive, options: &BisyncOptions) -> Vec<String> {
    let mut args = vec![
        "bisync".to_string(),
        format!("{LOCAL_REMOTE}:"),
        drive.remote_path(),
        format!("--workdir={}", options.workdir.display()),
        format!("--cache-dir={}", options.hash_cache.display()),
        // Changes are found by content (size and MD5), not by time. On S3 the MD5 comes with
        // the listing, and modification times cannot be both cheap and right: with
        // --use-server-modtime, a file bisync overwrites in the bucket is listed afterwards with
        // another time than bisync recorded, so the next local change looked like a conflict.
        "--compare=size,checksum".to_string(),
        "--create-empty-src-dirs".to_string(),
        // Recover from interrupted runs and passing errors without a full resync.
        "--resilient".to_string(),
        "--recover".to_string(),
        "--max-lock=2m".to_string(),
        // Times are not compared (see above); this only spares one request per file whenever
        // rclone would read an object's time.
        "--use-server-modtime".to_string(),
        "--fast-list".to_string(),
        // A file changed on both sides (and different now): this computer's version keeps the
        // name, the bucket's version is kept next to it with the conflict suffix.
        "--conflict-resolve=path1".to_string(),
        "--conflict-loser=num".to_string(),
        format!("--conflict-suffix={CONFLICT_SUFFIX}"),
        "--suffix-keep-extension".to_string(),
        // Give up quickly when offline; the next run tries again.
        "--contimeout=15s".to_string(),
        "--timeout=60s".to_string(),
        "--low-level-retries=3".to_string(),
        "--color=NEVER".to_string(),
        format!("--log-file={}", options.log_file.display()),
        "--log-level=INFO".to_string(),
    ];
    args.extend(MIRROR_EXCLUDES.iter().map(|arg| arg.to_string()));
    if options.resync {
        // Both sides may have files: keep all of them. Without times there is no "newer", so a
        // name with different content on both sides keeps this computer's version; the
        // bucket's version is saved first (see `MirrorManager`), so nothing is lost.
        args.extend(["--resync".to_string(), "--resync-mode=path1".to_string()]);
    }
    if options.force {
        args.push("--force".to_string());
    }
    args
}

/// Turn rclone's error output into an error the UI can explain.
pub fn classify_error(stderr: &str) -> AppError {
    let text = stderr.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    let code = if has(&["signaturedoesnotmatch", "invalidaccesskeyid", "invalid access key", "unauthorized", "statuscode: 401"]) {
        "auth_failed"
    } else if has(&["nosuchbucket", "directory not found", "bucket does not exist"]) {
        "bucket_not_found"
    } else if has(&["accessdenied", "access denied", "statuscode: 403", "forbidden"]) {
        "access_denied"
    } else if has(&["no such host", "connection refused", "dial tcp", "i/o timeout", "timeout", "tls:", "x509", "certificate", "unsupported protocol"]) {
        "endpoint_unreachable"
    } else {
        "rclone_failed"
    };
    AppError::new(code, last_error_line(stderr))
}

/// The most useful line of an rclone log: the last one that reports an error.
pub fn last_error_line(log: &str) -> String {
    let lines: Vec<&str> = log.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let line = lines
        .iter()
        .rev()
        .find(|line| ["ERROR", "CRITICAL", "Fatal", "NOTICE: Failed"].iter().any(|mark| line.contains(mark)))
        .or(lines.last())
        .copied()
        .unwrap_or("rclone gave no error message");
    line.chars().take(400).collect()
}

#[derive(Clone)]
pub struct Rclone {
    bin: PathBuf,
    /// An empty config file, so rclone never reads the user's own rclone.conf.
    config_file: PathBuf,
}

impl Rclone {
    pub fn new(bin: PathBuf, config_dir: &Path) -> Result<Self> {
        if !bin.is_file() {
            return Err(AppError::new("rclone_missing", bin.display().to_string()));
        }
        std::fs::create_dir_all(config_dir).map_err(|err| AppError::io("creating the config folder", err))?;
        let config_file = config_dir.join("rclone-empty.conf");
        if !config_file.exists() {
            std::fs::write(&config_file, "").map_err(|err| AppError::io("creating the rclone config", err))?;
        }
        Ok(Self { bin, config_file })
    }

    /// Where the rclone binary is: `AWAN_RCLONE` if set, otherwise the copy that ships with the
    /// app, in the `rclone` folder of its resources (`resource_dir`) or next to its executable.
    /// The user's own rclone on the PATH is never used: the app is tested against one version.
    pub fn locate(resource_dir: Option<&Path>) -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("AWAN_RCLONE").map(PathBuf::from) {
            return path.is_file().then_some(path);
        }
        let name = if cfg!(windows) { "rclone.exe" } else { "rclone" };
        let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        for dir in [resource_dir, exe_dir.as_deref()].into_iter().flatten() {
            let path = dir.join("rclone").join(name);
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.bin);
        command.env("RCLONE_CONFIG", &self.config_file).stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console window pops up
        }
        command
    }

    /// Run a short listing command and return its stdout, or the classified error.
    fn list(&self, connection: &Connection, secret: &str, path: &str) -> Result<Vec<u8>> {
        let output = self
            .command()
            .envs(remote_env(connection, secret))
            .args(["lsjson", path, "--max-depth=1", "--no-modtime", "--no-mimetype"])
            // Fail fast: this runs while the user waits in the setup dialog.
            .args(["--retries=1", "--low-level-retries=1", "--contimeout=10s", "--timeout=20s"])
            .output()
            .map_err(|err| AppError::new("rclone_missing", err.to_string()))?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(classify_error(&String::from_utf8_lossy(&output.stderr)))
        }
    }

    /// Names of the buckets the key can see. `access_denied` means the key works for a specific
    /// bucket only, so the user has to type the bucket name.
    pub fn list_buckets(&self, connection: &Connection, secret: &str) -> Result<Vec<String>> {
        let stdout = self.list(connection, secret, &format!("{REMOTE}:"))?;
        let items: Vec<serde_json::Value> =
            serde_json::from_slice(&stdout).map_err(|err| AppError::new("rclone_failed", err.to_string()))?;
        let mut names: Vec<String> =
            items.iter().filter_map(|item| item.get("Name")?.as_str().map(str::to_string)).collect();
        names.sort();
        Ok(names)
    }

    /// Check that the bucket (and the folder inside it, if any) can be listed with this key.
    pub fn check_bucket(&self, connection: &Connection, secret: &str, bucket: &str, prefix: &str) -> Result<()> {
        self.list(connection, secret, &remote_path(bucket, prefix)).map(|_| ())
    }

    /// Total size in bytes of everything in the bucket (or the folder inside it). Lists every
    /// object, so it takes a while on large buckets.
    pub fn size(&self, connection: &Connection, secret: &str, bucket: &str, prefix: &str) -> Result<u64> {
        let output = self
            .command()
            .envs(remote_env(connection, secret))
            .args(["size", &remote_path(bucket, prefix), "--json", "--fast-list"])
            .args(MIRROR_EXCLUDES)
            .args(["--retries=1", "--low-level-retries=2", "--contimeout=10s", "--timeout=60s"])
            .output()
            .map_err(|err| AppError::new("rclone_missing", err.to_string()))?;
        if !output.status.success() {
            return Err(classify_error(&String::from_utf8_lossy(&output.stderr)));
        }
        let answer: serde_json::Value =
            serde_json::from_slice(&output.stdout).map_err(|err| AppError::new("rclone_failed", err.to_string()))?;
        answer["bytes"].as_u64().ok_or_else(|| AppError::new("rclone_failed", "rclone size gave no byte count"))
    }

    /// Start `rclone mount` for a drive. The remote-control credentials go in through the
    /// environment, like the secret key.
    pub fn spawn_mount(&self, drive: &Drive, secret: &str, options: &MountOptions, rc_user: &str, rc_pass: &str) -> Result<Child> {
        self.command()
            .envs(remote_env(&drive.connection, secret))
            .env("RCLONE_RC_USER", rc_user)
            .env("RCLONE_RC_PASS", rc_pass)
            .args(mount_args(drive, options))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| AppError::new("rclone_missing", err.to_string()))
    }

    /// Start one `rclone bisync` run for a mirror drive. Its output goes to the log file.
    pub fn spawn_bisync(&self, drive: &Drive, secret: &str, options: &BisyncOptions) -> Result<Child> {
        self.command()
            .envs(remote_env(&drive.connection, secret))
            .envs(local_env(&drive.mount_point))
            .args(bisync_args(drive, options))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| AppError::new("rclone_missing", err.to_string()))
    }

    /// Run a short rclone command with a mirror drive's two remotes (`awanlokal:` for its
    /// folder, `awan:` for its bucket) defined.
    pub fn run_mirror(&self, drive: &Drive, secret: &str, args: &[String]) -> Result<std::process::Output> {
        self.command()
            .envs(remote_env(&drive.connection, secret))
            .envs(local_env(&drive.mount_point))
            .args(args)
            .output()
            .map_err(|err| AppError::new("rclone_missing", err.to_string()))
    }

    /// Call a remote-control method of a running mount and return its JSON answer.
    pub fn rc(&self, port: u16, user: &str, pass: &str, method: &str) -> Result<serde_json::Value> {
        let url = format!("--url=http://127.0.0.1:{port}/");
        let output = self
            .command()
            .env("RCLONE_USER", user)
            .env("RCLONE_PASS", pass)
            .args(["rc", url.as_str(), method])
            .args(["--contimeout=3s", "--timeout=5s"])
            .output()
            .map_err(|err| AppError::new("rclone_missing", err.to_string()))?;
        if !output.status.success() {
            return Err(AppError::new("rc_failed", last_error_line(&String::from_utf8_lossy(&output.stderr))));
        }
        serde_json::from_slice(&output.stdout).map_err(|err| AppError::new("rc_failed", err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive() -> Drive {
        Drive {
            id: "d1".into(),
            name: "Foto Keluarga".into(),
            mode: crate::config::DriveMode::Stream,
            connection: Connection {
                provider: "Cloudflare".into(),
                endpoint: "https://acc.r2.cloudflarestorage.com".into(),
                region: "auto".into(),
                access_key_id: "AKID".into(),
                force_path_style: false,
            },
            bucket: "photos".into(),
            prefix: "2026".into(),
            mount_point: "/home/u/AwanDrive/Foto Keluarga".into(),
            cache_gb: 20,
            auto_mount: true,
        }
    }

    #[test]
    fn remote_is_defined_by_environment() {
        let env = remote_env(&drive().connection, "s3cr3t");
        let get = |name: &str| env.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        assert_eq!(get("RCLONE_CONFIG_AWAN_TYPE"), Some("s3"));
        assert_eq!(get("RCLONE_CONFIG_AWAN_PROVIDER"), Some("Cloudflare"));
        assert_eq!(get("RCLONE_CONFIG_AWAN_SECRET_ACCESS_KEY"), Some("s3cr3t"));
        assert_eq!(get("RCLONE_CONFIG_AWAN_ENDPOINT"), Some("https://acc.r2.cloudflarestorage.com"));
        assert_eq!(get("RCLONE_CONFIG_AWAN_REGION"), Some("auto"));
        assert_eq!(get("RCLONE_CONFIG_AWAN_FORCE_PATH_STYLE"), Some("false"));

        let aws = Connection { provider: "AWS".into(), endpoint: "".into(), region: "".into(), ..drive().connection };
        let env = remote_env(&aws, "x");
        assert!(!env.iter().any(|(key, _)| key.ends_with("_ENDPOINT") || key.ends_with("_REGION")));
    }

    #[test]
    fn mount_arguments() {
        let options = MountOptions { cache_dir: "/c/d1".into(), log_file: "/l/d1.log".into(), rc_port: 4000 };
        let args = mount_args(&drive(), &options);
        assert_eq!(&args[..3], ["mount", "awan:photos/2026", "/home/u/AwanDrive/Foto Keluarga"]);
        for expected in [
            "--vfs-cache-mode=full",
            "--vfs-cache-max-size=20G",
            "--cache-dir=/c/d1",
            "--volname=Foto Keluarga",
            "--rc-addr=127.0.0.1:4000",
            "--log-file=/l/d1.log",
        ] {
            assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
        }
        // Neither the secret nor the remote-control password is ever an argument.
        assert!(!args.iter().any(|arg| arg.contains("rc-pass") || arg.contains("secret")));

        // A direct drive caches nothing it reads.
        let direct = Drive { mode: crate::config::DriveMode::Direct, ..drive() };
        let args = mount_args(&direct, &options);
        assert!(args.iter().any(|arg| arg == "--vfs-cache-mode=writes"));
        assert!(args.iter().any(|arg| arg == "--vfs-cache-max-age=0s"));
        assert!(!args.iter().any(|arg| arg == "--vfs-cache-mode=full" || arg.starts_with("--vfs-cache-max-size")));
    }

    #[test]
    fn bisync_arguments() {
        let mut options = BisyncOptions {
            workdir: "/c/d1/bisync".into(),
            hash_cache: "/c/d1/hashes".into(),
            log_file: "/l/d1.log".into(),
            resync: false,
            force: false,
        };
        let args = bisync_args(&drive(), &options);
        assert_eq!(&args[..3], ["bisync", "awanlokal:", "awan:photos/2026"]);
        for expected in [
            "--workdir=/c/d1/bisync",
            "--cache-dir=/c/d1/hashes",
            "--compare=size,checksum",
            "--resilient",
            "--recover",
            "--conflict-resolve=path1",
            "--log-file=/l/d1.log",
        ] {
            assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
        }
        assert!(!args.iter().any(|arg| arg == "--resync" || arg == "--force"));
        options.resync = true;
        options.force = true;
        let args = bisync_args(&drive(), &options);
        assert!(args.iter().any(|arg| arg == "--resync") && args.iter().any(|arg| arg == "--force"));
        assert!(!args.iter().any(|arg| arg.contains("secret")));

        let env = local_env("/home/u/AwanDrive/Foto Keluarga");
        assert!(env.contains(&("RCLONE_CONFIG_AWANLOKAL_TYPE".into(), "hasher".into())));
        assert!(env.contains(&("RCLONE_CONFIG_AWANLOKAL_REMOTE".into(), "/home/u/AwanDrive/Foto Keluarga".into())));
    }

    #[test]
    fn conflict_names() {
        assert_eq!(conflict_name("laporan.docx", 1), "laporan.dari-bucket1.docx");
        assert_eq!(conflict_name("tim/2026/data.tar.gz", 2), "tim/2026/data.tar.dari-bucket2.gz");
        assert_eq!(conflict_name("README", 1), "README.dari-bucket1");
        assert_eq!(conflict_name("a.b/.env", 1), "a.b/.env.dari-bucket1");
    }

    #[test]
    fn errors_are_classified() {
        let cases = [
            ("ERROR : error listing: api error SignatureDoesNotMatch: The request signature", "auth_failed"),
            ("ERROR : api error InvalidAccessKeyId: The key does not exist", "auth_failed"),
            ("ERROR : StatusCode: 403, api error AccessDenied: Access Denied", "access_denied"),
            ("ERROR : error listing: directory not found", "bucket_not_found"),
            ("ERROR : dial tcp: lookup nope.example: no such host", "endpoint_unreachable"),
            ("ERROR : dial tcp 127.0.0.1:9: connect: connection refused", "endpoint_unreachable"),
            ("ERROR : something else entirely", "rclone_failed"),
        ];
        for (stderr, code) in cases {
            assert_eq!(classify_error(stderr).code, code, "{stderr}");
        }
    }

    #[test]
    fn last_error_line_prefers_errors() {
        let log = "2026/01/01 INFO  : starting\n2026/01/01 ERROR : boom\n2026/01/01 INFO  : bye\n";
        assert_eq!(last_error_line(log), "2026/01/01 ERROR : boom");
        assert_eq!(last_error_line("only line"), "only line");
        assert_eq!(last_error_line(""), "rclone gave no error message");
    }
}
