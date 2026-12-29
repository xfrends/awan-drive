//! Buckets opened inside the app, against a local S3 server (`rclone serve s3`). Needs the rclone
//! binary (but no FUSE), so it is ignored by default:
//!
//!   AWAN_RCLONE=src-tauri/binaries/rclone/rclone cargo test -p awan-core --test buckets -- --ignored
#![cfg(unix)]

use awan_core::buckets::{BucketInput, Buckets};
use awan_core::config::Connection;
use awan_core::files::{Direction, FileSessions, TransferEvent, TransferItem};
use awan_core::storage::{AppDatabase, SqliteSecrets};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(store: &Path) -> (Server, u16) {
    let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let bin = std::env::var_os("AWAN_RCLONE").expect("set AWAN_RCLONE to the rclone binary");
    let bin = Path::new("../..").join(bin);
    let log = store.with_file_name("serve.log");
    let child = Command::new(std::fs::canonicalize(bin).unwrap())
        .args(["serve", "s3", "--auth-key", "AKID,rahasia", "--addr", &format!("127.0.0.1:{port}")])
        .arg(store)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while !std::fs::read_to_string(&log).unwrap_or_default().contains("Starting s3 server") {
        assert!(started.elapsed() < Duration::from_secs(10), "the S3 test server did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    (Server(child), port)
}

async fn transfer(files: &FileSessions, session: &str, direction: Direction, source: &str, target: &str) -> Vec<TransferEvent> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let items = vec![TransferItem { source: source.into(), target: target.into() }];
    files.transfer(session, "main", direction, items, Arc::new(move |event| sink.lock().unwrap().push(event))).unwrap();
    let started = Instant::now();
    while files.transfer_count() > 0 {
        assert!(started.elapsed() < Duration::from_secs(20), "the transfer did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    let events = events.lock().unwrap().clone();
    events
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs rclone"]
async fn browse_a_bucket() {
    let dir = std::env::temp_dir().join(format!("awan-buckets-{}", awan_core::random_hex(6)));
    let store = dir.join("store");
    std::fs::create_dir_all(store.join("foto/tim/dalam")).unwrap();
    std::fs::write(store.join("foto/tim/a & b + ü.txt"), "halo").unwrap();
    std::fs::write(store.join("foto/tim/dalam/x.txt"), "xx").unwrap();
    std::fs::write(store.join("foto/luar.txt"), "tak terlihat").unwrap();
    let (_server, port) = serve(&store);

    let db = AppDatabase::open(&dir.join("awan.db")).unwrap();
    let buckets = Buckets::new(db.clone(), Box::new(SqliteSecrets::new(db.clone(), &[1; 32])));
    let connection = Connection {
        provider: "Other".into(),
        endpoint: format!("http://127.0.0.1:{port}"),
        region: "".into(),
        access_key_id: "AKID".into(),
        force_path_style: true,
    };
    assert_eq!(buckets.names(&connection, Some("rahasia"), None).await.unwrap(), ["foto"]);
    assert_eq!(buckets.names(&connection, Some("salah"), None).await.unwrap_err().code, "auth_failed");
    assert_eq!(buckets.check(&connection, Some("rahasia"), None, "tidak-ada", "").await.unwrap_err().code, "bucket_not_found");
    let input = |name: &str| BucketInput {
        id: None,
        name: name.into(),
        connection: connection.clone(),
        secret_access_key: Some("rahasia".into()),
        bucket: "foto".into(),
        prefix: "tim".into(),
    };
    let saved = buckets.save(input("Foto")).unwrap();
    assert_eq!(buckets.save(input("foto")).unwrap_err().code, "name_taken");

    // The list and the key are there again after a restart.
    let buckets = Buckets::new(db.clone(), Box::new(SqliteSecrets::new(db, &[1; 32])));
    let files = FileSessions::default();
    let opened = files.open_bucket(&buckets, &saved.id, "main").await.unwrap();
    let id = opened.session_id.as_str();
    let names = |listing: awan_core::files::Listing| listing.entries.into_iter().map(|entry| entry.name).collect::<Vec<_>>();
    let root = files.list(id, "/").await.unwrap();
    assert_eq!(root.parent, None);
    assert_eq!(names(root), ["dalam", "a & b + ü.txt"]);
    assert_eq!(files.list(id, "/hilang").await.unwrap_err().code, "remote_not_found");

    // A file large enough to go up in parts, and back.
    let big: Vec<u8> = (0..20_000_000u32).map(|n| (n % 251) as u8).collect();
    let local = dir.join("lokal");
    std::fs::create_dir_all(local.join("kosong")).unwrap();
    std::fs::write(local.join("besar.bin"), &big).unwrap();
    std::fs::write(local.join("nol.txt"), "").unwrap();
    let events = transfer(&files, id, Direction::Upload, local.to_str().unwrap(), "/unggah").await;
    assert_eq!(events.last(), Some(&TransferEvent::Done), "{events:?}");
    assert!(events.iter().any(|event| matches!(event, TransferEvent::Progress { bytes_done: 20_000_000, bytes_total: 20_000_000, files_done: 2, .. })), "{events:?}");
    assert_eq!(std::fs::read(store.join("foto/tim/unggah/besar.bin")).unwrap(), big);

    files.rename(id, "/unggah", "/pindah & baru").await.unwrap();
    assert_eq!(files.rename(id, "/dalam", "/pindah & baru").await.unwrap_err().code, "file_exists");
    files.rename(id, "/a & b + ü.txt", "/pindah & baru/ü.txt").await.unwrap();
    let back = dir.join("kembali");
    let events = transfer(&files, id, Direction::Download, "/pindah & baru", back.to_str().unwrap()).await;
    assert_eq!(events.last(), Some(&TransferEvent::Done), "{events:?}");
    assert_eq!(std::fs::read(back.join("besar.bin")).unwrap(), big);
    assert_eq!(std::fs::read(back.join("ü.txt")).unwrap(), b"halo");
    assert_eq!(std::fs::read(back.join("nol.txt")).unwrap(), b"");

    files.mkdir(id, "/map baru").await.unwrap();
    files.remove(id, vec!["/pindah & baru".into(), "/dalam/x.txt".into()]).await.unwrap();
    assert!(!store.join("foto/tim/pindah & baru/besar.bin").exists());
    assert_eq!(std::fs::read(store.join("foto/luar.txt")).unwrap(), b"tak terlihat");
    buckets.delete(&saved.id).unwrap();
    assert_eq!(buckets.client(&saved.id).err().unwrap().code, "not_found");
    let _ = std::fs::remove_dir_all(dir);
}
