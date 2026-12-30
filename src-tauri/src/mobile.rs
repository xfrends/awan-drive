//! The Android app: one window that moves between the pages, buckets opened inside the app instead
//! of mounted, and everything saved in one SQLite database.
//!
//! The process may be started by the Files app (for `BucketsProvider`, see `gen/android`) without
//! any window. So the Kotlin side calls `Native.init` as soon as the process starts, and both the
//! window and the provider use what that sets up.

use crate::commands::{self, blocking};
use crate::TerminalState;
use awan_core::buckets::{Bucket, BucketInput, Buckets};
use awan_core::config::Connection;
use awan_core::db::{DbConnections, DbQueries};
use awan_core::error::{AppError, Result};
use awan_core::files::{Listing, Opened};
use awan_core::net::remote::Remote;
use awan_core::ssh::SshManager;
use awan_core::storage::{AppDatabase, SqliteSecrets};
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use serde_json::json;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_fs::{FilePath, FsExt, OpenOptions};

/// Where the app keeps what the user takes out of it, visible in every file manager.
const DOWNLOADS: &str = "/storage/emulated/0/Download/Awan Drive";

struct Shared {
    db: Arc<AppDatabase>,
    key: [u8; 32],
    buckets: Arc<Buckets>,
    /// Runs the network work of calls from the Files app, which come on its own threads.
    runtime: tokio::runtime::Runtime,
}

impl Shared {
    fn secrets(&self) -> Box<SqliteSecrets> {
        Box::new(SqliteSecrets::new(self.db.clone(), &self.key))
    }
}

static SHARED: OnceLock<std::result::Result<Shared, AppError>> = OnceLock::new();

fn shared() -> Result<&'static Shared> {
    match SHARED.get() {
        Some(Ok(shared)) => Ok(shared),
        Some(Err(err)) => Err(err.clone()),
        None => Err(AppError::new("storage", "the app's storage was not opened")),
    }
}

fn start(dir: &Path, key: &[u8]) -> Result<Shared> {
    let key: [u8; 32] = key.try_into().map_err(|_| AppError::new("keyring", "the key of the saved secrets is missing"))?;
    let db = AppDatabase::open(&dir.join("awan.db"))?;
    let buckets = Arc::new(Buckets::new(db.clone(), Box::new(SqliteSecrets::new(db.clone(), &key))));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| AppError::io("starting the app", err))?;
    Ok(Shared { db, key, buckets, runtime })
}

#[tauri::mobile_entry_point]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            // Copies of files picked for an upload that never ran, from an earlier start.
            let _ = std::fs::remove_dir_all(picked_dir(app.handle())?);
            let shared = shared()?;
            let remote = Arc::new(Remote::new(shared.db.clone(), shared.secrets(), &device_name()));
            let _ = REMOTE.set(remote.clone());
            // No ~/.ssh/config on a phone: every host is the app's own.
            let ssh = SshManager::with_storage(shared.db.clone(), None, shared.secrets());
            ssh.use_remote(remote.clone());
            app.manage(TerminalState {
                ssh: Arc::new(ssh),
                remote,
                files: Arc::default(),
                db: Arc::new(DbConnections::with_storage(shared.db.clone(), shared.secrets())),
                dbs: Arc::default(),
                queries: Arc::new(DbQueries::with_storage(shared.db.clone())),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_buckets_saved,
            save_bucket,
            delete_bucket,
            list_buckets,
            check_bucket,
            bucket_open,
            local_home,
            local_list,
            local_mkdir,
            local_rename,
            local_remove,
            import_files,
            drop_imported,
            import_key,
            preview_path,
            read_preview,
            download_path,
            commands::open_website,
            commands::open_server_setup,
            commands::remote_computers,
            commands::remote_pair,
            commands::remote_forget,
            commands::remote_web_ports,
            commands::remote_open_web,
            commands::remote_shared,
            commands::remote_save_shared,
            commands::list_hosts,
            commands::save_host,
            commands::delete_host,
            commands::forget_host_key,
            commands::ssh_open,
            commands::term_write,
            commands::term_resize,
            commands::term_close,
            commands::term_close_all,
            commands::files_open,
            commands::files_list,
            commands::files_mkdir,
            commands::files_rename,
            commands::files_remove,
            commands::files_chmod,
            commands::files_transfer,
            commands::files_cancel,
            commands::files_close,
            commands::db_list,
            commands::db_save,
            commands::db_delete,
            commands::db_test,
            commands::db_open,
            commands::db_databases,
            commands::db_use,
            commands::db_tables,
            commands::db_structure,
            commands::db_rows,
            commands::db_insert,
            commands::db_update,
            commands::db_delete_rows,
            commands::db_query,
            commands::db_schemas,
            commands::db_database_options,
            commands::db_design,
            commands::db_source,
            commands::db_plan,
            commands::db_run_plan,
            commands::db_create_file,
            commands::db_stop,
            commands::db_tx,
            commands::db_columns,
            commands::db_queries,
            commands::db_query_save,
            commands::db_query_delete,
            commands::db_history_clear,
            commands::db_history_set,
            commands::db_objects,
            commands::db_object_source,
            commands::db_users,
            commands::db_grants,
            commands::db_insert_many,
            commands::db_update_many,
            commands::db_load_cell,
            commands::db_save_cell,
            commands::db_export,
            commands::db_csv_preview,
            commands::db_import_csv,
            commands::db_run_file,
            commands::db_dump,
            commands::db_job,
            commands::db_job_stop,
            commands::db_relations,
            commands::db_processes,
            commands::db_end_process,
            commands::db_commit,
            commands::db_rollback,
            commands::db_safe_mode,
            commands::db_close,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Awan Drive");
}

// ---------- Paired computers ----------

/// For the notification that keeps the app running (RemoteService.kt).
static REMOTE: OnceLock<Arc<Remote>> = OnceLock::new();

/// The model of the phone, as computers it is paired with show it.
fn device_name() -> String {
    let model = std::process::Command::new("getprop").arg("ro.product.model").output().ok();
    let model = model.map(|output| String::from_utf8_lossy(&output.stdout).trim().chars().take(40).collect::<String>());
    model.filter(|model| !model.is_empty()).unwrap_or_else(|| "Android".into())
}

/// "Stop" in the notification: the web servers opened here are closed.
#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_closeWebs(_env: JNIEnv, _class: JClass) {
    if let Some(remote) = REMOTE.get() {
        remote.close_webs();
    }
}

// ---------- Buckets ----------

pub fn buckets() -> Result<&'static Buckets> {
    Ok(&shared()?.buckets)
}

#[tauri::command]
async fn list_buckets_saved() -> Result<Vec<Bucket>> {
    blocking(|| shared()?.buckets.list()).await
}

#[tauri::command]
async fn save_bucket(input: BucketInput) -> Result<Bucket> {
    blocking(move || shared()?.buckets.save(input)).await
}

#[tauri::command]
async fn delete_bucket(id: String) -> Result<()> {
    blocking(move || shared()?.buckets.delete(&id)).await
}

/// Check the credentials and return the buckets they can see. `drive_id` is the saved bucket being
/// changed, whose secret key is used when none is typed.
#[tauri::command]
async fn list_buckets(connection: Connection, secret: Option<String>, drive_id: Option<String>) -> Result<Vec<String>> {
    shared()?.buckets.names(&connection, secret.as_deref(), drive_id.as_deref()).await
}

#[tauri::command]
async fn check_bucket(connection: Connection, secret: Option<String>, drive_id: Option<String>, bucket: String, prefix: String) -> Result<()> {
    shared()?.buckets.check(&connection, secret.as_deref(), drive_id.as_deref(), &bucket, &prefix).await
}

/// Browse a saved bucket; the session works like one of `files_open`.
#[tauri::command]
async fn bucket_open(window: WebviewWindow, state: State<'_, TerminalState>, id: String) -> Result<Opened> {
    state.files.open_bucket(&shared()?.buckets, &id, window.label()).await
}

// ---------- This phone ----------

/// The app's folder in Download. It cannot see other apps' files there, nor needs to.
#[tauri::command]
async fn local_home() -> Result<String> {
    blocking(|| {
        std::fs::create_dir_all(DOWNLOADS).map_err(|err| AppError::io("creating the download folder", err))?;
        Ok(DOWNLOADS.to_string())
    })
    .await
}

/// Only what is inside the app's folder is offered to the page.
fn inside(path: &str) -> Result<()> {
    let path = Path::new(path);
    let plain = path.components().all(|part| !matches!(part, std::path::Component::ParentDir));
    if plain && path.starts_with(DOWNLOADS) {
        Ok(())
    } else {
        Err(AppError::new("local_denied", path.display().to_string()))
    }
}

#[tauri::command]
async fn local_list(path: String) -> Result<Listing> {
    inside(&path)?;
    blocking(move || {
        let mut listing = awan_core::files::local_list(&path)?;
        if inside(listing.parent.as_deref().unwrap_or("/")).is_err() {
            listing.parent = None;
        }
        Ok(listing)
    })
    .await
}

#[tauri::command]
async fn local_mkdir(dir: String, name: String) -> Result<()> {
    inside(&dir)?;
    blocking(move || awan_core::files::local_mkdir(&dir, &name)).await
}

#[tauri::command]
async fn local_rename(path: String, name: String) -> Result<()> {
    inside(&path)?;
    blocking(move || awan_core::files::local_rename(&path, &name)).await
}

#[tauri::command]
async fn local_remove(paths: Vec<String>) -> Result<()> {
    paths.iter().try_for_each(|path| inside(path))?;
    blocking(move || awan_core::files::local_remove(&paths)).await
}

/// `dir/name`, or `dir/name (2)` and so on when that is taken.
fn unused(dir: &Path, name: &str) -> PathBuf {
    let clean: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let clean = if clean.trim_matches(['.', ' ']).is_empty() { "file".to_string() } else { clean };
    let (stem, extension) = match clean.rfind('.') {
        Some(dot) if dot > 0 => clean.split_at(dot),
        _ => (clean.as_str(), ""),
    };
    (1..)
        .map(|n| dir.join(if n == 1 { clean.clone() } else { format!("{stem} ({n}){extension}") }))
        .find(|path| !path.exists())
        .expect("some number is free")
}

/// Where to write a new file for the user (an export, a dump), in the app's folder in Download.
#[tauri::command]
async fn download_path(name: String) -> Result<String> {
    let dir = local_home().await?;
    blocking(move || Ok(unused(Path::new(&dir), &name).display().to_string())).await
}

fn picked_dir(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_cache_dir().map_err(|err| AppError::new("io", err.to_string()))?.join("picked"))
}

/// Android hands a picked file over as a `content://` address that only the system can open.
fn open_picked(app: &AppHandle, uri: &str) -> Result<(String, std::fs::File)> {
    let name = app.path().file_name(uri).unwrap_or_else(|| "file".into());
    let address: FilePath = uri.parse().map_err(|_| AppError::new("local_not_found", uri))?;
    let mut options = OpenOptions::new();
    options.read(true);
    let file = app.fs().open(address, options).map_err(|err| AppError::io(&format!("opening {name}"), err))?;
    Ok((name, file))
}

/// Copy picked files to where the core can read them and return the copies' paths: the app's
/// folder in Download when they are to stay (`keep`), or its cache.
#[tauri::command]
async fn import_files(app: AppHandle, uris: Vec<String>, keep: bool) -> Result<Vec<String>> {
    let dir = if keep { PathBuf::from(local_home().await?) } else { picked_dir(&app)?.join(awan_core::random_hex(6)) };
    blocking(move || {
        std::fs::create_dir_all(&dir).map_err(|err| AppError::io("creating a folder", err))?;
        uris.iter()
            .map(|uri| {
                let (name, mut file) = open_picked(&app, uri)?;
                let target = unused(&dir, &name);
                let copied = std::fs::File::create(&target).and_then(|mut copy| std::io::copy(&mut file, &mut copy));
                if let Err(err) = copied {
                    let _ = std::fs::remove_file(&target);
                    return Err(AppError::io(&format!("copying {name}"), err));
                }
                Ok(target.display().to_string())
            })
            .collect()
    })
    .await
}

/// Where to download a file the user only wants to look at (`drop_imported` deletes it).
#[tauri::command]
async fn preview_path(app: AppHandle, name: String) -> Result<String> {
    let dir = picked_dir(&app)?.join(awan_core::random_hex(6));
    blocking(move || {
        std::fs::create_dir_all(&dir).map_err(|err| AppError::io("creating a folder", err))?;
        Ok(unused(&dir, &name).display().to_string())
    })
    .await
}

/// The content of a small file, from the app's folder in Download or from `preview_path`.
#[tauri::command]
async fn read_preview(app: AppHandle, path: String) -> Result<tauri::ipc::Response> {
    let ours = Path::new(&path).parent().and_then(Path::parent) == Some(&picked_dir(&app)?);
    if !ours {
        inside(&path)?;
    }
    blocking(move || Ok(tauri::ipc::Response::new(std::fs::read(&path).map_err(|err| AppError::io("reading the file", err))?))).await
}

/// Delete copies `import_files` made in the cache, once they are uploaded.
#[tauri::command]
async fn drop_imported(app: AppHandle, paths: Vec<String>) -> Result<()> {
    let dir = picked_dir(&app)?;
    blocking(move || {
        for path in paths.iter().map(Path::new) {
            // Each pick has a folder of its own right under `dir`.
            if let Some(own) = path.parent().filter(|own| own.parent() == Some(&dir)) {
                let _ = std::fs::remove_file(path);
                let _ = std::fs::remove_dir(own);
            }
        }
        Ok(())
    })
    .await
}

/// Keep a picked private key with the app's secrets; returns the `keyPath` for the host.
#[tauri::command]
async fn import_key(app: AppHandle, state: State<'_, TerminalState>, uri: String) -> Result<String> {
    let ssh = state.ssh.clone();
    blocking(move || {
        let (name, file) = open_picked(&app, &uri)?;
        let mut text = String::new();
        // No private key comes near this size.
        file.take(256 * 1024).read_to_string(&mut text).map_err(|err| AppError::new("ssh_key_invalid", err.to_string()))?;
        ssh.keep_key(&name, &text)
    })
    .await
}

// ---------- Called from Kotlin (Native.kt) ----------

/// Answers a call from Kotlin; an error becomes an `IOException` that says `code: detail`.
fn answer(env: &mut JNIEnv, work: impl FnOnce(&mut JNIEnv) -> Result<String>) -> jstring {
    let result = work(env).and_then(|text| env.new_string(text).map_err(jni_error));
    match result {
        Ok(text) => text.into_raw(),
        Err(err) => {
            let _ = env.throw_new("java/io/IOException", err.to_string());
            std::ptr::null_mut()
        }
    }
}

fn jni_error(err: jni::errors::Error) -> AppError {
    AppError::new("internal", err.to_string())
}

fn text(env: &mut JNIEnv, value: &JString) -> Result<String> {
    Ok(env.get_string(value).map_err(jni_error)?.into())
}

fn wait<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    shared()?.runtime.block_on(work)
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_init(mut env: JNIEnv, _class: JClass, dir: JString, key: JByteArray) {
    let dir = text(&mut env, &dir);
    let key = env.convert_byte_array(&key).unwrap_or_default();
    SHARED.get_or_init(|| start(Path::new(&dir?), &key));
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_buckets(mut env: JNIEnv, _class: JClass) -> jstring {
    answer(&mut env, |_| {
        let buckets = shared()?.buckets.list()?;
        Ok(json!(buckets.iter().map(|bucket| json!({ "id": bucket.id, "name": bucket.name, "bucket": bucket.bucket })).collect::<Vec<_>>()).to_string())
    })
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_list(mut env: JNIEnv, _class: JClass, id: JString, path: JString) -> jstring {
    answer(&mut env, |env| {
        let (id, path) = (text(env, &id)?, text(env, &path)?);
        let client = shared()?.buckets.client(&id)?;
        let listing = wait(client.list(&path))?;
        serde_json::to_string(&listing.entries).map_err(|err| AppError::new("internal", err.to_string()))
    })
}

/// One entry: `{"isDir": .., "size": .., "modified": ..}`; fails when there is nothing there.
#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_stat(mut env: JNIEnv, _class: JClass, id: JString, path: JString) -> jstring {
    answer(&mut env, |env| {
        let (id, path) = (text(env, &id)?, text(env, &path)?);
        let client = shared()?.buckets.client(&id)?;
        wait(async {
            Ok(match client.file(&path).await? {
                Some((size, modified)) => json!({ "isDir": false, "size": size, "modified": modified }),
                None => {
                    client.list(&path).await?;
                    json!({ "isDir": true, "size": 0, "modified": null })
                }
            }
            .to_string())
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_download(mut env: JNIEnv, _class: JClass, id: JString, path: JString, target: JString) -> jstring {
    answer(&mut env, |env| {
        let (id, path, target) = (text(env, &id)?, text(env, &path)?, text(env, &target)?);
        let client = shared()?.buckets.client(&id)?;
        wait(client.download(&path, Path::new(&target), &mut |_| Ok(())))?;
        Ok(target)
    })
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_upload(mut env: JNIEnv, _class: JClass, id: JString, source: JString, path: JString) -> jstring {
    answer(&mut env, |env| {
        let (id, source, path) = (text(env, &id)?, text(env, &source)?, text(env, &path)?);
        let client = shared()?.buckets.client(&id)?;
        wait(client.upload(Path::new(&source), &path, &mut |_| Ok(())))?;
        Ok(path)
    })
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_mkdir(mut env: JNIEnv, _class: JClass, id: JString, path: JString) -> jstring {
    answer(&mut env, |env| {
        let (id, path) = (text(env, &id)?, text(env, &path)?);
        let client = shared()?.buckets.client(&id)?;
        wait(client.mkdir(&path))?;
        Ok(path)
    })
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_remove(mut env: JNIEnv, _class: JClass, id: JString, path: JString) -> jstring {
    answer(&mut env, |env| {
        let (id, path) = (text(env, &id)?, text(env, &path)?);
        let client = shared()?.buckets.client(&id)?;
        wait(client.remove(&path))?;
        Ok(path)
    })
}

#[no_mangle]
pub extern "system" fn Java_id_web_frendi_awandrive_Native_rename(mut env: JNIEnv, _class: JClass, id: JString, from: JString, to: JString) -> jstring {
    answer(&mut env, |env| {
        let (id, from, to) = (text(env, &id)?, text(env, &from)?, text(env, &to)?);
        let client = shared()?.buckets.client(&id)?;
        wait(client.rename(&from, &to))?;
        Ok(to)
    })
}
