//! End-to-end tests against a real rclone and a local S3 server (`rclone serve s3`): a stream
//! drive (mounted with FUSE) and a mirror drive (synced with bisync).
//!
//! Needs the rclone binary and FUSE, so it is ignored by default:
//!
//!   AWAN_RCLONE=src-tauri/binaries/rclone/rclone \
//!     cargo test -p awan-core --test e2e -- --ignored --nocapture
//!
//! (`scripts/e2e.sh` does exactly that.)
#![cfg(unix)]

use awan_core::config::{Connection, DriveMode};
use awan_core::mount::DriveStatus;
use awan_core::secrets::MemoryStore;
use awan_core::{Core, DriveInput, Paths};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ACCESS: &str = "AKIDAWANTEST";
const SECRET: &str = "awan-test-secret-0123456789";

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn rclone_bin() -> PathBuf {
    let path = PathBuf::from(std::env::var_os("AWAN_RCLONE").expect("set AWAN_RCLONE to the rclone binary"));
    std::fs::canonicalize(path).expect("AWAN_RCLONE points to a file")
}

/// A local S3 server; every folder in `store` is a bucket.
fn serve(store: &Path) -> Server {
    // In its own statement, so the probe listener is closed before rclone binds the port.
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    serve_on(store, port)
}

fn serve_on(store: &Path, port: u16) -> Server {
    let (auth, addr) = (format!("{ACCESS},{SECRET}"), format!("127.0.0.1:{port}"));
    let log = store.with_file_name(format!("serve-{port}.log"));
    let child = Command::new(rclone_bin())
        .args(["serve", "s3", "--auth-key", auth.as_str(), "--addr", addr.as_str()])
        .arg(store)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut server = Server { child, port };
    // Wait for rclone to say it listens. Probing the port with connect() instead can connect
    // the probe to itself (a local port in the ephemeral range), which then holds the port.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&log).unwrap_or_default().contains("Starting s3 server") {
        assert!(server.child.try_wait().unwrap().is_none(), "the S3 test server exited: {}", std::fs::read_to_string(&log).unwrap_or_default());
        assert!(Instant::now() < deadline, "the S3 test server did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    server
}

fn connection(port: u16) -> Connection {
    Connection {
        provider: "Other".into(),
        endpoint: format!("http://127.0.0.1:{port}"),
        region: "".into(),
        access_key_id: ACCESS.into(),
        force_path_style: true,
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "needs rclone and FUSE; run through scripts/e2e.sh"]
fn drive_round_trip() {
    let id = awan_core::random_hex(4);
    let work = std::env::temp_dir().join(format!("awan-e2e-{id}"));
    let store = work.join("store");
    std::fs::create_dir_all(store.join("demo-bucket/docs")).unwrap();
    std::fs::write(store.join("demo-bucket/hello.txt"), "hello from the bucket").unwrap();
    std::fs::write(store.join("demo-bucket/docs/inside.txt"), "inside docs").unwrap();
    let server = serve(&store);
    let conn = connection(server.port);

    let core = Core::new(
        Paths { config_dir: work.join("config"), cache_dir: work.join("cache"), log_dir: work.join("logs") },
        rclone_bin(),
        Box::new(MemoryStore::default()),
    )
    .unwrap();

    // --- Setup dialog: credentials and bucket checks ---
    assert_eq!(core.list_buckets(&conn, Some(SECRET), None).unwrap(), vec!["demo-bucket"]);
    assert_eq!(core.list_buckets(&conn, Some("wrong-secret"), None).unwrap_err().code, "auth_failed");
    let dead = Connection { endpoint: "http://127.0.0.1:9".into(), ..conn.clone() };
    assert_eq!(core.list_buckets(&dead, Some(SECRET), None).unwrap_err().code, "endpoint_unreachable");
    core.check_bucket(&conn, Some(SECRET), None, "demo-bucket", "").unwrap();
    core.check_bucket(&conn, Some(SECRET), None, "demo-bucket", "docs").unwrap();
    assert_eq!(
        core.check_bucket(&conn, Some(SECRET), None, "no-such-bucket", "").unwrap_err().code,
        "bucket_not_found"
    );

    // --- Create the drive ---
    let mount_point = awan_core::platform::mount_base().unwrap().join(format!("e2e-{id}"));
    let mount_point_text = mount_point.to_str().unwrap().to_string();
    let input = DriveInput {
        id: None,
        name: format!("E2E {id}"),
        mode: DriveMode::Stream,
        connection: conn.clone(),
        secret_access_key: Some(SECRET.into()),
        bucket: "demo-bucket".into(),
        prefix: "".into(),
        mount_point: mount_point_text.clone(),
        cache_gb: 1,
        auto_mount: false,
    };
    let drive = core.save_drive(input.clone()).unwrap();
    assert_eq!(core.save_drive(input.clone()).unwrap_err().code, "name_taken");
    assert_eq!(core.drives().unwrap()[0].status, DriveStatus::Stopped);
    // The saved secret is reused when the dialog is reopened without typing it again.
    assert_eq!(core.list_buckets(&conn, None, Some(&drive.id)).unwrap(), vec!["demo-bucket"]);

    // --- Mount, and use it like a folder ---
    core.mount(&drive.id).unwrap();
    assert_eq!(core.mount(&drive.id).unwrap_err().code, "already_mounted");
    assert!(matches!(core.drives().unwrap()[0].status, DriveStatus::Mounted { .. }));
    assert_eq!(core.save_drive(DriveInput { id: Some(drive.id.clone()), ..input.clone() }).unwrap_err().code, "drive_mounted");
    assert_eq!(core.delete_drive(&drive.id).unwrap_err().code, "drive_mounted");
    assert_eq!(std::fs::read_to_string(mount_point.join("hello.txt")).unwrap(), "hello from the bucket");

    // Local -> bucket: a 3 MB file and a new folder.
    let payload: Vec<u8> = (0..3_000_000u32).map(|i| (i.wrapping_mul(31) >> 3) as u8).collect();
    let local = work.join("payload.bin");
    std::fs::write(&local, &payload).unwrap();
    std::fs::copy(&local, mount_point.join("payload.bin")).unwrap();
    std::fs::create_dir(mount_point.join("new-folder")).unwrap();
    std::fs::copy(&local, mount_point.join("new-folder/copy.bin")).unwrap();
    wait_until("uploads to finish", || {
        core.pending_uploads() == 0
            && store.join("demo-bucket/payload.bin").exists()
            && store.join("demo-bucket/new-folder/copy.bin").exists()
    });
    assert_eq!(std::fs::read(store.join("demo-bucket/payload.bin")).unwrap(), payload);

    // Bucket -> local.
    std::fs::copy(mount_point.join("new-folder/copy.bin"), work.join("back.bin")).unwrap();
    assert_eq!(std::fs::read(work.join("back.bin")).unwrap(), payload);

    // Delete on the drive deletes in the bucket.
    std::fs::remove_file(mount_point.join("hello.txt")).unwrap();
    wait_until("the delete to reach the bucket", || !store.join("demo-bucket/hello.txt").exists());

    // --- Unmount cleanly; the folder goes away ---
    core.unmount(&drive.id, false).unwrap();
    assert_eq!(core.drives().unwrap()[0].status, DriveStatus::Stopped);
    assert!(!mount_point.exists());

    // --- A drive that cannot mount reports why ---
    let broken = core
        .save_drive(DriveInput {
            name: format!("Broken {id}"),
            bucket: "no-such-bucket".into(),
            mount_point: format!("{mount_point_text}-broken"),
            ..input.clone()
        })
        .unwrap();
    assert_eq!(core.mount(&broken.id).unwrap_err().code, "bucket_not_found");
    assert!(matches!(core.drives().unwrap()[1].status, DriveStatus::Failed { .. }));
    assert!(!std::path::Path::new(&format!("{mount_point_text}-broken")).exists());

    // --- Remove: settings and cache go, the bucket stays ---
    core.delete_drive(&broken.id).unwrap();
    core.delete_drive(&drive.id).unwrap();
    assert!(core.drives().unwrap().is_empty());
    assert!(!work.join("cache").join(&drive.id).exists());
    assert!(store.join("demo-bucket/payload.bin").exists());

    drop(server);
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir(awan_core::platform::mount_base().unwrap()); // only if it is empty
}

/// Write an object through the S3 API, like another computer would. (`rclone serve s3` keeps
/// its listings for a while, so files put straight into its folder are not seen at once.)
fn put_remote(port: u16, path: &str, content: &str) {
    use std::io::Write;
    let mut child = Command::new(rclone_bin())
        .envs(awan_core::rclone::remote_env(&connection(port), SECRET))
        .env("RCLONE_CONFIG", "/dev/null")
        .args(["rcat", &format!("awan:{path}")])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(content.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success(), "rcat {path}");
}

/// (syncing, changes waiting, synced at least once, problem code) of a running mirror drive.
fn mirror_state(core: &Core) -> (bool, bool, Option<u64>, Option<String>) {
    match &core.drives().unwrap()[0].status {
        DriveStatus::Mirroring { syncing, changes_waiting, last_synced, problem } => {
            (*syncing, *changes_waiting, *last_synced, problem.as_ref().map(|p| p.code.clone()))
        }
        other => panic!("not mirroring: {other:?}"),
    }
}

#[test]
#[ignore = "needs rclone; run through scripts/e2e.sh"]
fn mirror_round_trip() {
    let id = awan_core::random_hex(4);
    let work = std::env::temp_dir().join(format!("awan-e2e-mirror-{id}"));
    let store = work.join("store");
    std::fs::create_dir_all(store.join("mirror-bucket/docs")).unwrap();
    std::fs::write(store.join("mirror-bucket/hello.txt"), "hello from the bucket").unwrap();
    std::fs::write(store.join("mirror-bucket/docs/inside.txt"), "inside docs").unwrap();
    let server = serve(&store);
    let port = server.port;

    let core = Core::new(
        Paths { config_dir: work.join("config"), cache_dir: work.join("cache"), log_dir: work.join("logs") },
        rclone_bin(),
        Box::new(MemoryStore::default()),
    )
    .unwrap();
    let name = format!("E2E Mirror {id}");
    let folder = awan_core::platform::mirror_base().unwrap().join(&name);
    let input = DriveInput {
        id: None,
        name: name.clone(),
        mode: DriveMode::Mirror,
        connection: connection(port),
        secret_access_key: Some(SECRET.into()),
        bucket: "mirror-bucket".into(),
        prefix: "".into(),
        mount_point: folder.to_str().unwrap().into(),
        cache_gb: 10,
        auto_mount: false,
    };
    // A mirror folder must be a named folder in the mirror base.
    let wrong = DriveInput { mount_point: work.join("elsewhere").to_str().unwrap().into(), ..input.clone() };
    assert_eq!(core.save_drive(wrong).unwrap_err().code, "mount_point_invalid");
    let drive = core.save_drive(input.clone()).unwrap();
    // The mode is fixed once the drive exists.
    let switched = DriveInput { id: Some(drive.id.clone()), mode: DriveMode::Stream, ..input.clone() };
    assert_eq!(core.save_drive(switched).unwrap_err().code, "invalid_input");

    // --- The setup dialog sizes the bucket against the disk before a mirror drive is made ---
    let space = core.mirror_space(&connection(port), None, Some(&drive.id), "mirror-bucket", "", folder.to_str().unwrap()).unwrap();
    let seeded = ("hello from the bucket".len() + "inside docs".len()) as u64;
    assert_eq!((space.bucket_bytes, space.local_bytes, space.needed_bytes), (seeded, 0, seeded));
    assert!(space.free_bytes.is_some() && space.enough);

    // --- Start: the folder fills with the bucket's files ---
    core.mount(&drive.id).unwrap();
    assert_eq!(core.mount(&drive.id).unwrap_err().code, "already_mounted");
    assert_eq!(core.save_drive(DriveInput { id: Some(drive.id.clone()), ..input.clone() }).unwrap_err().code, "drive_mounted");
    wait_until("the first sync", || mirror_state(&core).2.is_some());
    assert_eq!(std::fs::read_to_string(folder.join("hello.txt")).unwrap(), "hello from the bucket");
    assert_eq!(std::fs::read_to_string(folder.join("docs/inside.txt")).unwrap(), "inside docs");
    assert_eq!(core.open_path(&drive.id).unwrap(), folder.to_str().unwrap());

    // --- This computer -> bucket, found without being asked ---
    std::fs::write(folder.join("local.txt"), "made on this computer").unwrap();
    std::fs::create_dir(folder.join("new-folder")).unwrap();
    std::fs::write(folder.join("new-folder/deep.txt"), "deep").unwrap();
    wait_until("local files to reach the bucket", || {
        store.join("mirror-bucket/local.txt").exists() && store.join("mirror-bucket/new-folder/deep.txt").exists()
    });
    assert_eq!(std::fs::read_to_string(store.join("mirror-bucket/local.txt")).unwrap(), "made on this computer");
    wait_until("the sync to settle", || !mirror_state(&core).1);

    // --- Bucket -> this computer ---
    put_remote(port, "mirror-bucket/from-elsewhere.txt", "made elsewhere");
    core.sync_now(&drive.id).unwrap();
    wait_until("the remote file to arrive", || folder.join("from-elsewhere.txt").exists());
    assert_eq!(std::fs::read_to_string(folder.join("from-elsewhere.txt")).unwrap(), "made elsewhere");

    // --- Deleting here deletes in the bucket ---
    std::fs::remove_file(folder.join("local.txt")).unwrap();
    wait_until("the delete to reach the bucket", || !store.join("mirror-bucket/local.txt").exists());

    // --- Changed on both sides: this computer's version keeps the name ---
    wait_until("the sync to settle", || { let s = mirror_state(&core); !s.0 && !s.1 });
    put_remote(port, "mirror-bucket/hello.txt", "changed in the bucket");
    std::fs::write(folder.join("hello.txt"), "changed on this computer").unwrap();
    core.sync_now(&drive.id).unwrap();
    wait_until("the conflict copy", || folder.join("hello.dari-bucket1.txt").exists());
    assert_eq!(std::fs::read_to_string(folder.join("hello.txt")).unwrap(), "changed on this computer");
    assert_eq!(std::fs::read_to_string(folder.join("hello.dari-bucket1.txt")).unwrap(), "changed in the bucket");

    // --- Folder emptied: the sync stops instead of emptying the bucket; asking brings it back ---
    wait_until("the sync to settle", || { let s = mirror_state(&core); !s.0 && !s.1 });
    std::fs::remove_dir_all(&folder).unwrap();
    wait_until("the safety stop", || mirror_state(&core).3.as_deref() == Some("mirror_local_empty"));
    assert!(store.join("mirror-bucket/from-elsewhere.txt").exists());
    core.sync_now(&drive.id).unwrap();
    wait_until("the files to come back", || folder.join("from-elsewhere.txt").exists() && mirror_state(&core).3.is_none());

    // --- Offline: the folder keeps working, changes wait, and go out once the bucket is back ---
    wait_until("the sync to settle", || { let s = mirror_state(&core); !s.0 && !s.1 });
    drop(server);
    std::fs::write(folder.join("offline.txt"), "written offline").unwrap();
    core.sync_now(&drive.id).unwrap();
    wait_until("the offline problem", || mirror_state(&core).3.as_deref() == Some("endpoint_unreachable"));
    assert!(mirror_state(&core).1, "the change is waiting");
    let server = serve_on(&store, port);
    core.sync_now(&drive.id).unwrap();
    wait_until("the offline change to go out", || store.join("mirror-bucket/offline.txt").exists() && mirror_state(&core).3.is_none());

    // --- Stop: the folder stays, with its files; start again picks up changes made meanwhile ---
    core.unmount(&drive.id, false).unwrap();
    assert_eq!(core.drives().unwrap()[0].status, DriveStatus::Stopped);
    assert!(folder.join("offline.txt").exists());
    std::fs::write(folder.join("while-stopped.txt"), "x").unwrap();
    core.mount(&drive.id).unwrap();
    wait_until("the change made while stopped", || store.join("mirror-bucket/while-stopped.txt").exists());
    core.unmount(&drive.id, false).unwrap();

    // --- Rename: the folder moves along, and syncing goes on from there without a fresh start ---
    let renamed_name = format!("{name} Baru");
    let renamed = awan_core::platform::mirror_base().unwrap().join(&renamed_name);
    let rename = DriveInput {
        id: Some(drive.id.clone()),
        name: renamed_name,
        mount_point: renamed.to_str().unwrap().into(),
        secret_access_key: None,
        ..input.clone()
    };
    core.save_drive(rename).unwrap();
    assert!(!folder.exists());
    assert!(renamed.join("offline.txt").exists());
    assert!(work.join("cache").join(&drive.id).join("bisync").exists(), "the sync state is kept");
    std::fs::write(renamed.join("after-rename.txt"), "y").unwrap();
    core.mount(&drive.id).unwrap();
    wait_until("the change after the rename", || store.join("mirror-bucket/after-rename.txt").exists());
    assert!(store.join("mirror-bucket/offline.txt").exists(), "nothing was deleted by the move");
    core.unmount(&drive.id, false).unwrap();
    let folder = renamed;

    // --- Remove: settings and sync state go; the folder and the bucket stay ---
    core.delete_drive(&drive.id).unwrap();
    assert!(!work.join("cache").join(&drive.id).exists());
    assert!(folder.join("offline.txt").exists());
    assert!(store.join("mirror-bucket/offline.txt").exists());

    // --- Added again later, over the kept folder, after the bucket moved on: both versions of
    // a file that differs are kept (this computer's under its name), nothing is overwritten ---
    put_remote(port, "mirror-bucket/offline.txt", "newer, in the bucket");
    let again = core
        .save_drive(DriveInput {
            name: folder.file_name().unwrap().to_str().unwrap().into(),
            mount_point: folder.to_str().unwrap().into(),
            ..input.clone()
        })
        .unwrap();
    core.mount(&again.id).unwrap();
    wait_until("the merge", || mirror_state(&core).2.is_some());
    assert_eq!(std::fs::read_to_string(folder.join("offline.txt")).unwrap(), "written offline");
    assert_eq!(std::fs::read_to_string(folder.join("offline.dari-bucket1.txt")).unwrap(), "newer, in the bucket");
    wait_until("the bucket's copy to be kept in the bucket too", || store.join("mirror-bucket/offline.dari-bucket1.txt").exists());
    assert_eq!(std::fs::read_to_string(store.join("mirror-bucket/offline.dari-bucket1.txt")).unwrap(), "newer, in the bucket");
    core.unmount(&again.id, false).unwrap();
    core.delete_drive(&again.id).unwrap();

    drop(server);
    let _ = std::fs::remove_dir_all(&folder);
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir(awan_core::platform::mirror_base().unwrap()); // only if it is empty
}

/// Every file under `dir` (for looking into a drive's cache).
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() { stack.push(path) } else { found.push(path) }
        }
    }
    found
}

#[test]
#[ignore = "needs rclone and FUSE; run through scripts/e2e.sh"]
fn direct_round_trip() {
    let id = awan_core::random_hex(4);
    let work = std::env::temp_dir().join(format!("awan-e2e-direct-{id}"));
    let store = work.join("store");
    std::fs::create_dir_all(store.join("direct-bucket")).unwrap();
    let big: Vec<u8> = (0..2_000_000u32).map(|i| (i.wrapping_mul(17) >> 2) as u8).collect();
    std::fs::write(store.join("direct-bucket/big.bin"), &big).unwrap();
    let server = serve(&store);

    let core = Core::new(
        Paths { config_dir: work.join("config"), cache_dir: work.join("cache"), log_dir: work.join("logs") },
        rclone_bin(),
        Box::new(MemoryStore::default()),
    )
    .unwrap();
    let mount_point = awan_core::platform::mount_base().unwrap().join(format!("e2e-direct-{id}"));
    let input = DriveInput {
        id: None,
        name: format!("E2E Direct {id}"),
        mode: DriveMode::Stream,
        connection: connection(server.port),
        secret_access_key: Some(SECRET.into()),
        bucket: "direct-bucket".into(),
        prefix: "".into(),
        mount_point: mount_point.to_str().unwrap().into(),
        cache_gb: 1,
        auto_mount: false,
    };
    let drive = core.save_drive(input.clone()).unwrap();
    let cache = work.join("cache").join(&drive.id);

    // As a stream drive, reading a file leaves a copy in the cache.
    core.mount(&drive.id).unwrap();
    assert_eq!(std::fs::read(mount_point.join("big.bin")).unwrap(), big);
    assert!(files_under(&cache).iter().any(|f| f.file_name().unwrap() == "big.bin"), "stream caches what it reads");
    core.unmount(&drive.id, false).unwrap();

    // Turned direct (allowed: both are mounts), the downloaded copies go.
    let direct = DriveInput { id: Some(drive.id.clone()), mode: DriveMode::Direct, secret_access_key: None, ..input.clone() };
    core.save_drive(direct).unwrap();
    assert!(!cache.exists(), "switching to direct drops the cache");
    // Mirror is a folder, not a mount: no switching to it.
    let mirror = DriveInput { id: Some(drive.id.clone()), mode: DriveMode::Mirror, secret_access_key: None, ..input.clone() };
    assert_eq!(core.save_drive(mirror).unwrap_err().code, "invalid_input");

    // Reading streams from the bucket and stores nothing.
    core.mount(&drive.id).unwrap();
    assert_eq!(std::fs::read(mount_point.join("big.bin")).unwrap(), big);
    assert_eq!(std::fs::read(mount_point.join("big.bin")).unwrap(), big, "and again, straight from the bucket");
    let cached: Vec<_> = files_under(&cache).into_iter().filter(|f| f.file_name().unwrap() == "big.bin").collect();
    assert!(cached.is_empty(), "a direct drive downloaded a copy: {cached:?}");

    // Writing works like any folder; the staged copy is gone once uploaded.
    std::fs::write(mount_point.join("new.txt"), "written to a direct drive").unwrap();
    std::fs::create_dir(mount_point.join("folder")).unwrap();
    std::fs::copy(work.join("store/direct-bucket/big.bin"), mount_point.join("folder/copy.bin")).unwrap();
    wait_until("uploads to finish", || {
        core.pending_uploads() == 0 && store.join("direct-bucket/new.txt").exists() && store.join("direct-bucket/folder/copy.bin").exists()
    });
    assert_eq!(std::fs::read(store.join("direct-bucket/folder/copy.bin")).unwrap(), big);
    wait_until("the staged uploads to be cleaned from the cache", || {
        !files_under(&cache).iter().any(|f| matches!(f.file_name().unwrap().to_str(), Some("new.txt" | "copy.bin")))
    });
    assert_eq!(std::fs::read_to_string(mount_point.join("new.txt")).unwrap(), "written to a direct drive");

    core.unmount(&drive.id, false).unwrap();
    core.delete_drive(&drive.id).unwrap();
    drop(server);
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir(awan_core::platform::mount_base().unwrap());
}
