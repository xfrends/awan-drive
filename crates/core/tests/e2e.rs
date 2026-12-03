//! End-to-end test against a real rclone and a local S3 server (`rclone serve s3`).
//!
//! Needs the rclone binary and FUSE, so it is ignored by default:
//!
//!   AWAN_RCLONE=src-tauri/binaries/rclone-x86_64-unknown-linux-gnu \
//!     cargo test -p awan-core --test e2e -- --ignored --nocapture
//!
//! (`scripts/e2e.sh` does exactly that.)
#![cfg(unix)]

use awan_core::config::Connection;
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
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let (auth, addr) = (format!("{ACCESS},{SECRET}"), format!("127.0.0.1:{port}"));
    let child = Command::new(rclone_bin())
        .args(["serve", "s3", "--auth-key", auth.as_str(), "--addr", addr.as_str()])
        .arg(store)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "the S3 test server did not start");
        std::thread::sleep(Duration::from_millis(100));
    }
    Server { child, port }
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
