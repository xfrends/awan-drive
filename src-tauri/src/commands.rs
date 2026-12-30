//! Commands the pages call, on the desktop and on Android alike. Each one hands the work to the
//! core on a blocking thread or to its async code, so the interface stays responsive. What only
//! one of the two has is in `desktop.rs` and `mobile.rs`.

use crate::TerminalState;
use awan_core::db::{CsvImport, CsvPreview, DumpDone, ExportFormat, ExportSource, JobProgress, Process, Relation, 
    CellValue, DatabaseOptions, DbConnection, DbConnectionInput, DbOpened, Grant, ObjectInfo, Queries, QueryOutcome, ResultSet, SavedQuery, SchemaChange, SchemaDone, SchemaPlan, Structure, TableColumns, TableDesign, TableInfo, TableRef, TxState, UserInfo, UserRef,
};
use awan_core::error::{AppError, Result};
use awan_core::files::{Direction, Listing, Opened, TransferEvent, TransferItem, TransferSink};
use awan_core::net::remote::ComputerView;
use awan_core::net::share::{Shared, Waiting};
use awan_core::ssh::{SshHost, SshHostInput};
use awan_core::terminal::{TermEvent, TermSink};
#[cfg(desktop)]
use awan_core::terminal::is_local;
use tauri::ipc::Channel;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| AppError::new("internal", err.to_string()))?
}

/// Open the author's site (the footer credit) in the system browser.
#[tauri::command]
pub fn open_website(app: AppHandle) -> Result<()> {
    app.opener()
        .open_url("https://frendi.web.id", None::<&str>)
        .map_err(|err| AppError::new("browser_failed", err.to_string()))
}

/// Open the page that puts the server for remote access in the user's own Cloudflare account.
#[tauri::command]
pub fn open_server_setup(app: AppHandle) -> Result<()> {
    app.opener()
        .open_url("https://deploy.workers.cloudflare.com/?url=https://github.com/xfrends/awan-drive/tree/main/server", None::<&str>)
        .map_err(|err| AppError::new("browser_failed", err.to_string()))
}

// ---------- Paired computers ----------

#[tauri::command]
pub async fn remote_computers(state: State<'_, TerminalState>) -> Result<Vec<ComputerView>> {
    let remote = state.remote.clone();
    blocking(move || remote.computers()).await
}

/// Pair with the computer that shows this code.
#[tauri::command]
pub async fn remote_pair(state: State<'_, TerminalState>, code: String) -> Result<ComputerView> {
    #[cfg(desktop)]
    if state.remote.is_own_code(&code) {
        return Err(AppError::new("net_own_code", "the code is from this computer"));
    }
    state.remote.pair(&code).await
}

#[tauri::command]
pub async fn remote_forget(state: State<'_, TerminalState>, id: String) -> Result<()> {
    let remote = state.remote.clone();
    blocking(move || remote.forget(&id)).await
}

/// The web ports a computer shares.
#[tauri::command]
pub async fn remote_web_ports(state: State<'_, TerminalState>, id: String) -> Result<Vec<u16>> {
    state.remote.web_ports(&id).await
}

/// Open a web server of a computer in the browser of this device.
#[tauri::command]
pub async fn remote_open_web(app: AppHandle, state: State<'_, TerminalState>, id: String, port: u16) -> Result<()> {
    let local = state.remote.open_web(&id, port).await?;
    app.opener()
        .open_url(format!("http://127.0.0.1:{local}/"), None::<&str>)
        .map_err(|err| AppError::new("browser_failed", err.to_string()))
}

/// The connections a computer wants to share with this device.
#[tauri::command]
pub async fn remote_shared(state: State<'_, TerminalState>, id: String) -> Result<Option<Waiting>> {
    state.remote.shared(&id).await
}

/// Take them, and save them with the ones here.
#[tauri::command]
pub async fn remote_save_shared(state: State<'_, TerminalState>, id: String) -> Result<Shared> {
    let parcel = std::sync::Arc::new(state.remote.take_shared(&id).await?);
    let (remote, ssh, db) = (state.remote.clone(), state.ssh.clone(), state.db.clone());
    let (taken, from) = (parcel.clone(), id.clone());
    let saved = blocking(move || {
        #[cfg(target_os = "android")]
        let buckets = Some(crate::mobile::buckets()?);
        #[cfg(desktop)]
        let buckets = None;
        remote.save_shared(&from, &taken, &ssh, &db, buckets)
    })
    .await?;
    // It is saved; should this fail, the offer ends by itself.
    let _ = state.remote.shared_done(&id, &parcel).await;
    Ok(saved)
}

// ---------- SSH ----------

#[tauri::command]
pub async fn list_hosts(state: State<'_, TerminalState>) -> Result<Vec<SshHost>> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.all_hosts()).await
}

#[tauri::command]
pub async fn save_host(state: State<'_, TerminalState>, input: SshHostInput) -> Result<SshHost> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.save_host(input)).await
}

#[tauri::command]
pub async fn delete_host(state: State<'_, TerminalState>, id: String) -> Result<()> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.delete_host(&id)).await
}

/// Stop trusting the server key known for a host (after the server was reinstalled).
#[tauri::command]
pub async fn forget_host_key(state: State<'_, TerminalState>, id: String) -> Result<()> {
    let ssh = state.ssh.clone();
    blocking(move || ssh.forget_host_key(&id)).await
}

/// Log in to a host and start a shell; output and the end of the session arrive on `events`.
/// Returns the session id.
#[tauri::command]
pub async fn ssh_open(
    window: WebviewWindow,
    state: State<'_, TerminalState>,
    host_id: String,
    cols: u32,
    rows: u32,
    trust_new: bool,
    events: Channel<TermEvent>,
) -> Result<String> {
    let sink: TermSink = Box::new(move |event| {
        let _ = events.send(event);
    });
    state.ssh.open(&host_id, window.label(), cols, rows, trust_new, sink).await
}

#[tauri::command]
pub fn term_write(state: State<'_, TerminalState>, session_id: String, data: String) -> Result<()> {
    #[cfg(desktop)]
    if is_local(&session_id) {
        return state.local.write(&session_id, data.as_bytes());
    }
    state.ssh.write(&session_id, data.into_bytes())
}

#[tauri::command]
pub fn term_resize(state: State<'_, TerminalState>, session_id: String, cols: u16, rows: u16) -> Result<()> {
    #[cfg(desktop)]
    if is_local(&session_id) {
        return state.local.resize(&session_id, cols, rows);
    }
    state.ssh.resize(&session_id, cols.into(), rows.into())
}

#[tauri::command]
pub fn term_close(state: State<'_, TerminalState>, session_id: String) {
    #[cfg(desktop)]
    if is_local(&session_id) {
        return state.local.close(&session_id);
    }
    state.ssh.close(&session_id);
}

/// End every terminal session (the user agreed to quit while some were open).
#[tauri::command]
pub fn term_close_all(state: State<'_, TerminalState>) {
    state.close_all();
}

// ---------- Files (SFTP, FTP, FTPS) ----------

/// Log in to a host for browsing (SFTP for SSH hosts). See `ssh_open` about `trust_new`.
#[tauri::command]
pub async fn files_open(window: WebviewWindow, state: State<'_, TerminalState>, host_id: String, trust_new: bool) -> Result<Opened> {
    state.files.open(&state.ssh, &host_id, window.label(), trust_new).await
}

#[tauri::command]
pub async fn files_list(state: State<'_, TerminalState>, session_id: String, path: String) -> Result<Listing> {
    state.files.list(&session_id, &path).await
}

#[tauri::command]
pub async fn files_mkdir(state: State<'_, TerminalState>, session_id: String, path: String) -> Result<()> {
    state.files.mkdir(&session_id, &path).await
}

#[tauri::command]
pub async fn files_rename(state: State<'_, TerminalState>, session_id: String, from: String, to: String) -> Result<()> {
    state.files.rename(&session_id, &from, &to).await
}

#[tauri::command]
pub async fn files_remove(state: State<'_, TerminalState>, session_id: String, paths: Vec<String>) -> Result<()> {
    state.files.remove(&session_id, paths).await
}

#[tauri::command]
pub async fn files_chmod(state: State<'_, TerminalState>, session_id: String, path: String, mode: u32) -> Result<()> {
    state.files.chmod(&session_id, &path, mode).await
}

/// Start copying files between this computer and the host; progress arrives on `events`.
/// Returns the transfer id.
#[tauri::command]
pub async fn files_transfer(
    window: WebviewWindow,
    state: State<'_, TerminalState>,
    session_id: String,
    direction: Direction,
    items: Vec<TransferItem>,
    events: Channel<TransferEvent>,
) -> Result<String> {
    let sink: TransferSink = std::sync::Arc::new(move |event| {
        let _ = events.send(event);
    });
    state.files.transfer(&session_id, window.label(), direction, items, sink)
}

#[tauri::command]
pub fn files_cancel(state: State<'_, TerminalState>, transfer_id: String) {
    state.files.cancel(&transfer_id);
}

#[tauri::command]
pub async fn files_close(state: State<'_, TerminalState>, session_id: String) -> Result<()> {
    state.files.close(&session_id);
    Ok(())
}

// ---------- Databases ----------

#[tauri::command]
pub async fn db_list(state: State<'_, TerminalState>) -> Result<Vec<DbConnection>> {
    let db = state.db.clone();
    blocking(move || db.list()).await
}

#[tauri::command]
pub async fn db_save(state: State<'_, TerminalState>, input: DbConnectionInput) -> Result<DbConnection> {
    let (db, ssh) = (state.db.clone(), state.ssh.clone());
    blocking(move || db.save(input, &ssh)).await
}

#[tauri::command]
pub async fn db_delete(state: State<'_, TerminalState>, id: String) -> Result<()> {
    let (db, queries) = (state.db.clone(), state.queries.clone());
    blocking(move || {
        db.delete(&id)?;
        queries.forget(&id)
    })
    .await
}

/// Connect once with the dialog's settings; returns the server's version. See `ssh_open` about
/// `trust_new` (for the SSH host the connection goes through).
#[tauri::command]
pub async fn db_test(state: State<'_, TerminalState>, input: DbConnectionInput, trust_new: bool) -> Result<String> {
    let db = state.db.clone();
    let (connection, password) = blocking(move || db.resolve(&input)).await?;
    awan_core::db::test_connection(&state.ssh, &connection, password.as_deref(), trust_new).await
}

#[tauri::command]
pub async fn db_open(window: WebviewWindow, state: State<'_, TerminalState>, id: String, trust_new: bool) -> Result<DbOpened> {
    state.dbs.open(&state.db, &state.ssh, &id, window.label(), trust_new).await
}

#[tauri::command]
pub async fn db_databases(state: State<'_, TerminalState>, session_id: String) -> Result<Vec<String>> {
    state.dbs.databases(&session_id).await
}

#[tauri::command]
pub async fn db_use(state: State<'_, TerminalState>, session_id: String, name: String) -> Result<()> {
    state.dbs.use_database(&session_id, &name).await
}

#[tauri::command]
pub async fn db_tables(state: State<'_, TerminalState>, session_id: String, database: String) -> Result<Vec<TableInfo>> {
    state.dbs.tables(&session_id, &database).await
}

#[tauri::command]
pub async fn db_structure(state: State<'_, TerminalState>, session_id: String, table: TableRef) -> Result<Structure> {
    state.dbs.structure(&session_id, &table).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn db_rows(
    state: State<'_, TerminalState>,
    session_id: String,
    table: TableRef,
    offset: u64,
    limit: u32,
    order_by: Option<String>,
    descending: bool,
    filter: Option<String>,
) -> Result<ResultSet> {
    let order = order_by.map(|column| (column, descending));
    state.dbs.rows(&session_id, &table, offset, limit, order, filter).await
}

#[tauri::command]
pub async fn db_insert(state: State<'_, TerminalState>, session_id: String, table: TableRef, values: Vec<CellValue>) -> Result<TxState> {
    state.dbs.insert(&session_id, &table, &values).await
}

#[tauri::command]
pub async fn db_update(
    state: State<'_, TerminalState>,
    session_id: String,
    table: TableRef,
    key: Vec<CellValue>,
    values: Vec<CellValue>,
) -> Result<TxState> {
    state.dbs.update(&session_id, &table, &key, &values).await
}

#[tauri::command]
pub async fn db_delete_rows(state: State<'_, TerminalState>, session_id: String, table: TableRef, keys: Vec<Vec<CellValue>>) -> Result<TxState> {
    state.dbs.delete(&session_id, &table, &keys).await
}

#[tauri::command]
pub async fn db_query(state: State<'_, TerminalState>, session_id: String, sql: String) -> Result<QueryOutcome> {
    let started = std::time::Instant::now();
    let outcome = state.dbs.query(&session_id, &sql).await;
    if let Some(id) = state.dbs.connection_id(&session_id) {
        let (queries, ok, elapsed) = (state.queries.clone(), outcome.is_ok(), started.elapsed().as_millis() as u64);
        // The result matters more than a history that could not be written.
        let _ = blocking(move || queries.record(&id, &sql, ok, elapsed)).await;
    }
    outcome
}

/// Stop the query in progress; false when there is none.
#[tauri::command]
pub async fn db_stop(state: State<'_, TerminalState>, session_id: String) -> Result<bool> {
    state.dbs.stop(&session_id).await
}

#[tauri::command]
pub async fn db_tx(state: State<'_, TerminalState>, session_id: String) -> Result<TxState> {
    state.dbs.tx(&session_id).await
}

/// Every table's columns, for completion.
#[tauri::command]
pub async fn db_columns(state: State<'_, TerminalState>, session_id: String, database: String) -> Result<Vec<TableColumns>> {
    state.dbs.columns(&session_id, &database).await
}

/// The saved queries and the history of a connection.
#[tauri::command]
pub async fn db_queries(state: State<'_, TerminalState>, id: String) -> Result<Queries> {
    let queries = state.queries.clone();
    blocking(move || queries.get(&id)).await
}

#[tauri::command]
pub async fn db_query_save(state: State<'_, TerminalState>, id: String, query_id: Option<String>, name: String, sql: String) -> Result<SavedQuery> {
    let queries = state.queries.clone();
    blocking(move || queries.save(&id, query_id.as_deref(), &name, &sql)).await
}

#[tauri::command]
pub async fn db_query_delete(state: State<'_, TerminalState>, id: String, query_id: String) -> Result<()> {
    let queries = state.queries.clone();
    blocking(move || queries.delete(&id, &query_id)).await
}

#[tauri::command]
pub async fn db_history_clear(state: State<'_, TerminalState>, id: String) -> Result<()> {
    let queries = state.queries.clone();
    blocking(move || queries.clear_history(&id)).await
}

#[tauri::command]
pub async fn db_history_set(state: State<'_, TerminalState>, id: String, on: bool) -> Result<()> {
    let queries = state.queries.clone();
    blocking(move || queries.set_history(&id, on)).await
}

/// PostgreSQL's schemas (none for the other engines).
#[tauri::command]
pub async fn db_schemas(state: State<'_, TerminalState>, session_id: String) -> Result<Vec<String>> {
    state.dbs.schemas(&session_id).await
}

/// Charsets or owners a database can have, and those of `name`.
#[tauri::command]
pub async fn db_database_options(state: State<'_, TerminalState>, session_id: String, name: Option<String>) -> Result<DatabaseOptions> {
    state.dbs.database_options(&session_id, name.as_deref()).await
}

#[tauri::command]
pub async fn db_design(state: State<'_, TerminalState>, session_id: String, table: TableRef) -> Result<TableDesign> {
    state.dbs.design(&session_id, &table).await
}

#[tauri::command]
pub async fn db_source(state: State<'_, TerminalState>, session_id: String, table: TableInfo) -> Result<String> {
    state.dbs.source(&session_id, &table).await
}

/// The SQL a change to databases or tables needs; nothing runs.
#[tauri::command]
pub async fn db_plan(state: State<'_, TerminalState>, session_id: String, change: SchemaChange) -> Result<SchemaPlan> {
    state.dbs.plan(&session_id, change).await
}

#[tauri::command]
pub async fn db_run_plan(state: State<'_, TerminalState>, session_id: String, plan: SchemaPlan, password: Option<String>) -> Result<SchemaDone> {
    state.dbs.run_plan(&session_id, &plan, password.as_deref()).await
}

/// Routines, triggers, events, sequences and materialized views.
#[tauri::command]
pub async fn db_objects(state: State<'_, TerminalState>, session_id: String, database: String) -> Result<Vec<ObjectInfo>> {
    state.dbs.objects(&session_id, &database).await
}

#[tauri::command]
pub async fn db_object_source(state: State<'_, TerminalState>, session_id: String, object: ObjectInfo) -> Result<String> {
    state.dbs.object_source(&session_id, &object).await
}

#[tauri::command]
pub async fn db_users(state: State<'_, TerminalState>, session_id: String) -> Result<Vec<UserInfo>> {
    state.dbs.users(&session_id).await
}

#[tauri::command]
pub async fn db_grants(state: State<'_, TerminalState>, session_id: String, user: UserRef) -> Result<Vec<Grant>> {
    state.dbs.grants(&session_id, &user).await
}

#[tauri::command]
pub async fn db_insert_many(
    state: State<'_, TerminalState>,
    session_id: String,
    table: TableRef,
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
) -> Result<TxState> {
    state.dbs.insert_many(&session_id, &table, &columns, &rows).await
}

#[tauri::command]
pub async fn db_update_many(
    state: State<'_, TerminalState>,
    session_id: String,
    table: TableRef,
    keys: Vec<Vec<CellValue>>,
    values: Vec<CellValue>,
) -> Result<TxState> {
    state.dbs.update_many(&session_id, &table, &keys, &values).await
}

/// Put a file into a cell.
#[tauri::command]
pub async fn db_load_cell(state: State<'_, TerminalState>, session_id: String, table: TableRef, key: Vec<CellValue>, column: String, path: String) -> Result<TxState> {
    state.dbs.load_cell(&session_id, &table, &key, &column, std::path::Path::new(&path)).await
}

/// Write a cell's whole value to a file.
#[tauri::command]
pub async fn db_save_cell(state: State<'_, TerminalState>, session_id: String, table: TableRef, key: Vec<CellValue>, column: String, path: String) -> Result<u64> {
    state.dbs.save_cell(&session_id, &table, &key, &column, std::path::Path::new(&path)).await
}

/// Write rows to a file: a table's, or those a query finds.
#[tauri::command]
pub async fn db_export(state: State<'_, TerminalState>, session_id: String, source: ExportSource, format: ExportFormat, path: String) -> Result<u64> {
    state.dbs.export(&session_id, &source, &format, std::path::Path::new(&path)).await
}

/// The first rows of a CSV file.
#[tauri::command]
pub async fn db_csv_preview(path: String, delimiter: Option<char>) -> Result<CsvPreview> {
    blocking(move || awan_core::db::csv_preview(std::path::Path::new(&path), delimiter)).await
}

#[tauri::command]
pub async fn db_import_csv(state: State<'_, TerminalState>, session_id: String, table: TableRef, import: CsvImport, path: String) -> Result<(u64, TxState)> {
    state.dbs.import_csv(&session_id, &table, &import, std::path::Path::new(&path)).await
}

/// Run an SQL file; returns how many statements ran.
#[tauri::command]
pub async fn db_run_file(state: State<'_, TerminalState>, session_id: String, path: String, whole: bool) -> Result<u64> {
    state.dbs.run_file(&session_id, std::path::Path::new(&path), whole).await
}

/// Write the database in use to an SQL file.
#[tauri::command]
pub async fn db_dump(state: State<'_, TerminalState>, session_id: String, path: String, data: bool) -> Result<DumpDone> {
    state.dbs.dump(&session_id, std::path::Path::new(&path), data).await
}

/// How far the window's export, import, dump or SQL file is.
#[tauri::command]
pub async fn db_job(state: State<'_, TerminalState>, session_id: String) -> Result<Option<JobProgress>> {
    state.dbs.job_progress(&session_id)
}

#[tauri::command]
pub async fn db_job_stop(state: State<'_, TerminalState>, session_id: String) -> Result<bool> {
    state.dbs.stop_job(&session_id).await
}

/// Every foreign key of a database.
#[tauri::command]
pub async fn db_relations(state: State<'_, TerminalState>, session_id: String, database: String) -> Result<Vec<Relation>> {
    state.dbs.relations(&session_id, &database).await
}

/// What the server is doing, for whom.
#[tauri::command]
pub async fn db_processes(state: State<'_, TerminalState>, session_id: String) -> Result<Vec<Process>> {
    state.dbs.processes(&session_id).await
}

/// Stop what a connection runs, or end the connection.
#[tauri::command]
pub async fn db_end_process(state: State<'_, TerminalState>, session_id: String, id: String, connection: bool) -> Result<()> {
    state.dbs.end_process(&session_id, &id, connection).await
}

/// Create an empty SQLite file for a new connection.
#[tauri::command]
pub async fn db_create_file(path: String) -> Result<()> {
    blocking(move || awan_core::db::create_sqlite_file(std::path::Path::new(&path))).await
}

#[tauri::command]
pub async fn db_commit(state: State<'_, TerminalState>, session_id: String) -> Result<TxState> {
    state.dbs.commit(&session_id).await
}

#[tauri::command]
pub async fn db_rollback(state: State<'_, TerminalState>, session_id: String) -> Result<TxState> {
    state.dbs.rollback(&session_id).await
}

#[tauri::command]
pub async fn db_safe_mode(state: State<'_, TerminalState>, session_id: String, on: bool) -> Result<TxState> {
    state.dbs.set_safe_mode(&session_id, on).await
}

#[tauri::command]
pub async fn db_close(state: State<'_, TerminalState>, session_id: String) -> Result<()> {
    state.dbs.close(&session_id);
    Ok(())
}
