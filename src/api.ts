/**
 * The window's side of the app's commands (see src-tauri/src/commands.rs).
 *
 * Outside the app (plain `npm run dev` in a browser) there is no backend, so a small
 * in-memory stand-in answers instead; it exists only to work on the interface.
 */
import { Channel, invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { t } from './i18n.ts';
import { goTo, mobile } from './mobile.ts';

export interface Connection {
  provider: string;
  endpoint: string;
  region: string;
  accessKeyId: string;
  forcePathStyle: boolean;
}

/**
 * direct: mounted, every read streams from the bucket, nothing downloaded to disk.
 * stream: mounted, files fetched when opened and kept in a size-limited cache.
 * mirror: a full copy in a folder, synced both ways.
 */
export type DriveMode = 'direct' | 'stream' | 'mirror';

export interface Drive extends Connection {
  id: string;
  name: string;
  mode: DriveMode;
  bucket: string;
  prefix: string;
  mountPoint: string;
  cacheGb: number;
  autoMount: boolean;
}

export type DriveStatus =
  | { state: 'stopped' }
  | { state: 'starting' }
  | { state: 'mounted'; uploadsInProgress: number; uploadsQueued: number }
  | { state: 'failed'; detail: string }
  | {
      state: 'mirroring';
      syncing: boolean;
      changesWaiting: boolean;
      /** Unix seconds of the last successful sync. */
      lastSynced: number | null;
      /** Why the last sync failed; it is tried again. */
      problem: AppError | null;
    };

export interface DriveView extends Drive {
  status: DriveStatus;
}

export interface DriveInput extends Connection {
  id: string | null;
  name: string;
  mode: DriveMode;
  /** null keeps the saved secret key (only when changing a drive). */
  secretAccessKey: string | null;
  bucket: string;
  prefix: string;
  mountPoint: string;
  cacheGb: number;
  autoMount: boolean;
}

/** Whether this computer can hold a mirror copy of a bucket (see `MirrorSpace` in mirror.rs). */
export interface MirrorSpace {
  bucketBytes: number;
  localBytes: number;
  /** null when the free space cannot be read. */
  freeBytes: number | null;
  neededBytes: number;
  enough: boolean;
}

/** Room the core keeps free on the disk after a mirror copy (`RESERVE` in mirror.rs). */
export const DISK_RESERVE_BYTES = 2_000_000_000;

export interface PlatformInfo {
  os: 'linux' | 'windows' | 'android';
  mountBase: string;
  mirrorBase: string;
  freeLetters: string[];
  mountSupport: boolean;
}

/** What a failed command rejects with. `code` picks the message, `detail` is technical text. */
export interface AppError {
  code: string;
  detail: string;
}

export interface QuitBlocked {
  pendingUploads: number;
  inUse: boolean;
  /** Terminal sessions still open. */
  sshSessions: number;
  /** File transfers still running. */
  transfers: number;
  /** Database windows with changes not yet committed. */
  dbChanges: number;
  /** Database windows still running something. */
  dbBusy: number;
}

/** MariaDB or MySQL (`mysql`), PostgreSQL, SQLite. */
export type Engine = 'mysql' | 'postgres' | 'sqlite';
export type DbTls = 'off' | 'prefer' | 'require';
export const DB_PORTS: Record<Engine, number> = { mysql: 3306, postgres: 5432, sqlite: 0 };
export const ENGINE_NAMES: Record<Engine, string> = { mysql: 'MariaDB / MySQL', postgres: 'PostgreSQL', sqlite: 'SQLite' };

/** A saved database connection (see `DbConnection` in db.rs). */
export interface DbConnection {
  id: string;
  name: string;
  engine: Engine;
  host: string;
  port: number;
  username: string;
  database: string;
  /** SQLite: the database file. */
  path: string;
  /** A saved SSH host the connection goes through. */
  sshHostId: string | null;
  tls: DbTls;
}

export interface DbConnectionInput extends Omit<DbConnection, 'id'> {
  id: string | null;
  /** The password; null keeps the saved one, '' removes it. */
  secret: string | null;
}

export interface TableRef {
  schema: string;
  name: string;
}

export interface TableInfo extends TableRef {
  isView: boolean;
}

export interface ColumnInfo {
  name: string;
  dataType: string;
  nullable: boolean;
  default: string | null;
  primaryKey: boolean;
  extra: string;
}

export interface Structure {
  columns: ColumnInfo[];
  indexes: { name: string; definition: string }[];
}

/** A value as the database window shows it: text, NULL, or binary (size and the first bytes). */
export type CellJson = string | null | { binary: number; hex: string };

export interface ResultSet {
  columns: string[];
  rows: CellJson[][];
  truncated: boolean;
  rowsAffected: number | null;
}

export interface TxState {
  safeMode: boolean;
  open: boolean;
  pending: number;
}

export interface QueryOutcome {
  results: ResultSet[];
  elapsedMs: number;
  implicitCommit: boolean;
  tx: TxState;
}

export interface DbOpened {
  sessionId: string;
  engine: Engine;
  serverVersion: string;
  databases: string[];
  current: string | null;
  tx: TxState;
}

/** A table as the designer edits it (see design.rs). `original` is an item's name on the server; null for a new one. */
export interface ColumnDesign {
  original: string | null;
  name: string;
  dataType: string;
  nullable: boolean;
  /** An SQL expression. */
  default: string | null;
  autoIncrement: boolean;
  comment: string;
  generated: boolean;
}

export interface IndexDesign {
  original: string | null;
  name: string;
  columns: string[];
  unique: boolean;
  /** More than columns: can be dropped here, not changed. `definition` describes it. */
  custom: boolean;
  definition: string;
  constraint: boolean;
}

export interface ForeignKeyDesign {
  original: string | null;
  name: string;
  columns: string[];
  refSchema: string;
  refTable: string;
  refColumns: string[];
  onDelete: string;
  onUpdate: string;
  custom: boolean;
}

export interface CheckDesign {
  original: string | null;
  name: string;
  expression: string;
}

export interface TableDesign {
  schema: string;
  name: string;
  comment: string;
  columns: ColumnDesign[];
  primaryKey: string[];
  indexes: IndexDesign[];
  foreignKeys: ForeignKeyDesign[];
  checks: CheckDesign[];
}

/** A change to databases, schemas or tables (`SchemaChange` in schema.rs). */
export type SchemaChange =
  | { kind: 'createDatabase'; name: string; charset?: string; collation?: string; owner?: string; encoding?: string }
  | { kind: 'alterDatabase'; name: string; newName?: string; charset?: string; collation?: string; owner?: string }
  | { kind: 'dropDatabase'; name: string }
  | { kind: 'createSchema'; name: string }
  | { kind: 'renameSchema'; name: string; newName: string }
  | { kind: 'dropSchema'; name: string; cascade: boolean }
  | { kind: 'createTable'; design: TableDesign }
  | { kind: 'alterTable'; table: TableRef; design: TableDesign }
  | { kind: 'renameTable'; table: TableRef; newName: string }
  | { kind: 'copyTable'; table: TableRef; newName: string; withRows: boolean }
  | { kind: 'emptyTables'; tables: TableRef[] }
  | { kind: 'dropTables'; tables: TableInfo[] }
  | { kind: 'saveObject'; object: ObjectInfo | null; sql: string }
  | { kind: 'renameObject'; object: ObjectInfo; newName: string }
  | { kind: 'dropObjects'; objects: ObjectInfo[] }
  | { kind: 'refreshView'; object: ObjectInfo }
  | { kind: 'createUser'; user: UserRef; password: boolean; flags?: UserFlags }
  | { kind: 'alterUser'; user: UserRef; password: boolean; flags?: UserFlags | null }
  | { kind: 'dropUser'; user: UserRef }
  | { kind: 'grant' | 'revoke'; user: UserRef; scope: GrantScope; privileges: string[]; grantable: boolean };

export type ObjectKind = 'view' | 'materializedView' | 'function' | 'procedure' | 'trigger' | 'event' | 'sequence';

/** Something in a database beside its tables (objects.rs). */
export interface ObjectInfo {
  kind: ObjectKind;
  schema: string;
  name: string;
  /** Functions and procedures: the parameters. Triggers: the table. */
  detail: string;
}

export interface TableColumns extends TableRef {
  columns: string[];
  /** Those of the primary key. */
  keys: string[];
}

/** What to export (export.rs): a table's rows as the tab shows them, or those of one query. */
export type ExportSource =
  | { kind: 'table'; table: TableRef; filter: string | null; orderBy: string | null; descending: boolean }
  | { kind: 'query'; sql: string };

export type ExportFormat = { kind: 'csv'; delimiter: string; header: boolean } | { kind: 'json' } | { kind: 'sql'; table: string };

export interface CsvPreview {
  delimiter: string;
  rows: string[][];
}

export interface CsvImport {
  delimiter: string;
  /** The first line holds names, not values. */
  header: boolean;
  /** For each cell of a line, the column it goes to. */
  columns: (string | null)[];
  emptyAsNull: string[];
}

export interface DumpDone {
  tables: number;
  rows: number;
  /** Kinds of things the file does not hold. */
  skipped: string[];
}

export interface JobProgress {
  rows: number;
  bytes: number;
  /** Bytes to read; 0 when not known. */
  total: number;
}

/** A foreign key: `columns` of `table` hold the `refColumns` of `refTable`. */
export interface Relation {
  table: TableRef;
  columns: string[];
  refTable: TableRef;
  refColumns: string[];
}

export interface Process {
  id: string;
  user: string;
  from: string;
  database: string;
  state: string;
  seconds: string;
  sql: string;
  /** This window's connection. */
  own: boolean;
}

export interface SavedQuery {
  id: string;
  name: string;
  sql: string;
}

/** What is kept of a connection's queries (queries.rs); the history has the newest first. */
export interface Queries {
  saved: SavedQuery[];
  history: { at: number; sql: string; ok: boolean; elapsedMs: number }[];
  historyOff: boolean;
}

export interface UserRef {
  name: string;
  /** MariaDB and MySQL: where the user connects from. */
  host: string;
}

/** PostgreSQL role attributes. */
export interface UserFlags {
  login: boolean;
  superuser: boolean;
  createDb: boolean;
  createRole: boolean;
}

export interface UserInfo extends UserRef {
  flags: UserFlags;
}

export type GrantScope =
  | { on: 'server' }
  | { on: 'database'; name: string; pattern?: boolean }
  | { on: 'schema'; name: string }
  | { on: 'table'; schema: string; name: string }
  | { on: 'allTables'; schema: string };

export interface Grant {
  scope: GrantScope;
  privileges: string[];
  grantable: boolean;
}

export interface SchemaPlan {
  statements: string[];
  /** transaction: joins safe mode. immediate, rebuild: saved at once. */
  mode: 'transaction' | 'immediate' | 'rebuild';
  leave: string | null;
  enter: string | null;
  restore: string | null;
  /** MariaDB and MySQL: session settings while the statements run. */
  settings?: { sqlMode: string; timeZone: string | null } | null;
}

export interface SchemaDone {
  tx: TxState;
  current: string | null;
}

export interface DatabaseOptions {
  charsets: { name: string; collations: string[] }[];
  owners: string[];
  charset: string;
  collation: string;
  owner: string;
}

/** One cell of a row change; null is NULL. */
export interface CellValue {
  column: string;
  value: string | null;
}

/** How the app logs in to an SSH host. Only the key file's path is kept, never the key. */
export type SshAuth = { method: 'password' } | { method: 'key'; keyPath: string };

/** sshConfig: a block in ~/.ssh/config (id `c:<alias>`). app: kept by the app only. */
export type HostSource = 'sshConfig' | 'app';

/** ssh: terminals, and files over SFTP. ftp / ftps: files only (FTP hosts are kept by the app). */
/** `s3` is a bucket opened in the app (Android), never a saved host. */
export type Protocol = 'ssh' | 'ftp' | 'ftps' | 's3';

export const DEFAULT_PORTS: Record<Protocol, number> = { ssh: 22, ftp: 21, ftps: 21, s3: 443 };

export interface SshHost {
  id: string;
  /** For ~/.ssh/config hosts, the alias after `Host`. */
  name: string;
  host: string;
  port: number;
  username: string;
  auth: SshAuth;
  protocol: Protocol;
  source: HostSource;
  /** In an included file, or its block names more than one host: the app cannot change it. */
  readOnly: boolean;
}

/** What an import added to ~/.ssh/config, and what it left out because the name exists. */
export interface ImportSummary {
  added: string[];
  skipped: string[];
}

/** A computer this device is paired with; `r:<id>` is its id as a host. */
export interface Computer {
  id: string;
  name: string;
  connected: boolean;
}

export interface PairedDevice {
  key: string;
  name: string;
  connected: boolean;
  /** Connections shared with it wait to be taken. */
  sharing: boolean;
}

/** What was shared or saved, and what was left out. */
export interface Shared {
  count: number;
  skipped: { name: string; error: AppError }[];
}

/** This computer, for the devices paired with it. */
export interface RemoteHost {
  enabled: boolean;
  name: string;
  server: string;
  webPorts: number[];
  devices: PairedDevice[];
  /** Why devices cannot find this computer right now. */
  problem: AppError | null;
}

export interface RemoteHostInput extends Pick<RemoteHost, 'name' | 'server' | 'webPorts'> {
  /** null keeps the saved one. */
  serverKey: string | null;
}

export interface SshHostInput extends Omit<SshHost, 'id' | 'readOnly'> {
  id: string | null;
  /** Password or key passphrase. null keeps the saved one; '' removes a saved passphrase. */
  secret: string | null;
}

/** One file or folder in a listing (see `Entry` in files.rs). */
export interface FileEntry {
  name: string;
  /** Full path, as the side it is on spells it. */
  path: string;
  isDir: boolean;
  isLink: boolean;
  size: number;
  /** Unix seconds. */
  modified: number | null;
  /** Unix permission bits. */
  permissions: number | null;
}

export interface Listing {
  path: string;
  /** null at the top. */
  parent: string | null;
  entries: FileEntry[];
}

export interface FilesOpened {
  sessionId: string;
  home: string;
  protocol: Protocol;
}

export type TransferDirection = 'upload' | 'download';

/** Copy `source` (a file, or a folder with all it holds) to the full path `target`. */
export interface TransferItem {
  source: string;
  target: string;
}

/** What a transfer reports; it ends with exactly one of done, failed or cancelled. */
export type TransferEvent =
  | { kind: 'progress'; bytesDone: number; bytesTotal: number; filesDone: number; filesTotal: number; current: string }
  | { kind: 'done' }
  | { kind: 'failed'; error: AppError }
  | { kind: 'cancelled' };

/** What a terminal session sends (see `TermEvent` in terminal.rs). */
export type TermEvent = { kind: 'data'; data: number[] } | { kind: 'closed'; exitStatus: number | null };

export function asAppError(value: unknown): AppError {
  if (value && typeof value === 'object' && 'code' in value) return value as AppError;
  return { code: 'internal', detail: String(value) };
}

/** The author's site, linked from the footer. The app opens it in the system browser. */
const WEBSITE = 'https://frendi.web.id';

const inApp = '__TAURI_INTERNALS__' in window;

function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return inApp ? tauriInvoke<T>(command, args) : preview<T>(command, args ?? {});
}

const desktopApi = {
  startupError: () => invoke<AppError | null>('startup_error'),
  platformInfo: () => invoke<PlatformInfo>('platform_info'),
  listDrives: () => invoke<DriveView[]>('list_drives'),
  listBuckets: (connection: Connection, secret: string | null, driveId: string | null) =>
    invoke<string[]>('list_buckets', { connection, secret, driveId }),
  checkBucket: (connection: Connection, secret: string | null, driveId: string | null, bucket: string, prefix: string) =>
    invoke<void>('check_bucket', { connection, secret, driveId, bucket, prefix }),
  mirrorSpace: (
    connection: Connection,
    secret: string | null,
    driveId: string | null,
    bucket: string,
    prefix: string,
    folder: string,
  ) => invoke<MirrorSpace>('mirror_space', { connection, secret, driveId, bucket, prefix, folder }),
  saveDrive: (input: DriveInput) => invoke<Drive>('save_drive', { input }),
  deleteDrive: (id: string) => invoke<void>('delete_drive', { id }),
  mountDrive: (id: string) => invoke<void>('mount_drive', { id }),
  unmountDrive: (id: string, force: boolean) => invoke<void>('unmount_drive', { id, force }),
  syncDrive: (id: string) => invoke<void>('sync_drive', { id }),
  openDrive: (id: string) => invoke<void>('open_drive', { id }),
  getAutostart: () => invoke<boolean>('get_autostart'),
  setAutostart: (enabled: boolean) => invoke<void>('set_autostart', { enabled }),
  openWebsite: () => (inApp ? tauriInvoke<void>('open_website') : Promise.resolve(void window.open(WEBSITE, '_blank'))),
  quitApp: (force: boolean) => invoke<void>('quit_app', { force }),
  remoteHost: () => invoke<RemoteHost>('remote_host'),
  remoteEnable: (input: RemoteHostInput) => invoke<void>('remote_enable', { input }),
  remoteDisable: () => invoke<void>('remote_disable'),
  /** A pairing code that counts for ten minutes, also as a QR code (SVG). */
  remoteInvite: () => invoke<{ code: string; svg: string }>('remote_invite'),
  remoteCancelInvite: () => invoke<void>('remote_cancel_invite'),
  remoteRevoke: (key: string) => invoke<void>('remote_revoke', { key }),
  remoteComputers: () => invoke<Computer[]>('remote_computers'),
  remotePair: (code: string) => invoke<Computer>('remote_pair', { code }),
  remoteForget: (id: string) => invoke<void>('remote_forget', { id }),
  remoteWebPorts: (id: string) => invoke<number[]>('remote_web_ports', { id }),
  remoteOpenWeb: (id: string, port: number) => invoke<void>('remote_open_web', { id, port }),
  /** Let a paired device take copies of these, with their passwords and keys. */
  remoteShare: (key: string, selection: { hosts: string[]; databases: string[]; buckets: string[] }) => invoke<Shared>('remote_share', { key, selection }),
  /** What a computer wants to share with this device. */
  remoteShared: (id: string) => invoke<{ names: string[] } | null>('remote_shared', { id }),
  remoteSaveShared: (id: string) => invoke<Shared>('remote_save_shared', { id }),
  openServerSetup: () => invoke<void>('open_server_setup'),

  /** Paired computers first (their ids start with `r:`), then the saved hosts. */
  listHosts: () => invoke<SshHost[]>('list_hosts'),
  saveHost: (input: SshHostInput) => invoke<SshHost>('save_host', { input }),
  deleteHost: (id: string) => invoke<void>('delete_host', { id }),
  forgetHostKey: (id: string) => invoke<void>('forget_host_key', { id }),
  importSshConfig: (path: string) => invoke<ImportSummary>('import_ssh_config', { path }),
  exportSshConfig: (path: string) => invoke<number>('export_ssh_config', { path }),
  /** Open a tab in the terminal window: an SSH session to `hostId`, or (null) a local shell. */
  openTerminal: (hostId: string | null) =>
    inApp
      ? tauriInvoke<void>('open_terminal', { hostId })
      : Promise.resolve(void window.open(`/terminal.html?${hostId ? `host=${encodeURIComponent(hostId)}` : 'local=1'}`, '_blank')),
  /** Log in and start a shell; returns the session id. Output and the end arrive at `onEvent`. */
  sshOpen: (hostId: string, cols: number, rows: number, trustNew: boolean, onEvent: (event: TermEvent) => void) =>
    inApp
      ? tauriInvoke<string>('ssh_open', { hostId, cols, rows, trustNew, events: channel(onEvent) })
      : previewTerm(onEvent),
  /** Start a shell on this computer; returns the session id. */
  localOpen: (cols: number, rows: number, onEvent: (event: TermEvent) => void) =>
    inApp ? tauriInvoke<string>('local_open', { cols, rows, events: channel(onEvent) }) : previewTerm(onEvent),
  termWrite: (sessionId: string, data: string) =>
    inApp ? tauriInvoke<void>('term_write', { sessionId, data }) : Promise.resolve(previewInputs.get(sessionId)?.(data)),
  termResize: (sessionId: string, cols: number, rows: number) => invoke<void>('term_resize', { sessionId, cols, rows }),
  termClose: (sessionId: string) =>
    inApp ? tauriInvoke<void>('term_close', { sessionId }) : Promise.resolve(void previewInputs.get(sessionId)?.('\x04')),
  termCloseAll: () => invoke<void>('term_close_all'),
  /** Open a file window for a host. */
  openFiles: (hostId: string) =>
    inApp
      ? tauriInvoke<void>('open_files', { hostId })
      : Promise.resolve(void window.open(`/files.html?host=${encodeURIComponent(hostId)}`, '_blank')),
  filesOpen: (hostId: string, trustNew: boolean) => invoke<FilesOpened>('files_open', { hostId, trustNew }),
  filesList: (sessionId: string, path: string) => invoke<Listing>('files_list', { sessionId, path }),
  filesMkdir: (sessionId: string, path: string) => invoke<void>('files_mkdir', { sessionId, path }),
  filesRename: (sessionId: string, from: string, to: string) => invoke<void>('files_rename', { sessionId, from, to }),
  filesRemove: (sessionId: string, paths: string[]) => invoke<void>('files_remove', { sessionId, paths }),
  filesChmod: (sessionId: string, path: string, mode: number) => invoke<void>('files_chmod', { sessionId, path, mode }),
  /** Start a transfer; returns its id. Progress and the outcome arrive at `onEvent`. */
  filesTransfer: (
    sessionId: string,
    direction: TransferDirection,
    items: TransferItem[],
    onEvent: (event: TransferEvent) => void,
  ) =>
    inApp
      ? tauriInvoke<string>('files_transfer', { sessionId, direction, items, events: transferChannel(onEvent) })
      : previewTransfer(items, onEvent),
  filesCancel: (transferId: string) => invoke<void>('files_cancel', { transferId }),
  filesClose: (sessionId: string) => invoke<void>('files_close', { sessionId }),
  localHome: () => invoke<string>('local_home'),
  localList: (path: string) => invoke<Listing>('local_list', { path }),
  localMkdir: (dir: string, name: string) => invoke<void>('local_mkdir', { dir, name }),
  localRename: (path: string, name: string) => invoke<void>('local_rename', { path, name }),
  localRemove: (paths: string[]) => invoke<void>('local_remove', { paths }),
  /** The language of what the backend draws itself (the tray menu). */
  setLanguage: (lang: string) => invoke<void>('set_language', { lang }),

  dbList: () => invoke<DbConnection[]>('db_list'),
  dbSave: (input: DbConnectionInput) => invoke<DbConnection>('db_save', { input }),
  dbDelete: (id: string) => invoke<void>('db_delete', { id }),
  dbTest: (input: DbConnectionInput, trustNew: boolean) => invoke<string>('db_test', { input, trustNew }),
  openDb: (id: string) => invoke<void>('open_db', { id }),
  dbOpen: (id: string, trustNew: boolean) => invoke<DbOpened>('db_open', { id, trustNew }),
  dbDatabases: (sessionId: string) => invoke<string[]>('db_databases', { sessionId }),
  dbUse: (sessionId: string, name: string) => invoke<void>('db_use', { sessionId, name }),
  dbTables: (sessionId: string, database: string) => invoke<TableInfo[]>('db_tables', { sessionId, database }),
  dbStructure: (sessionId: string, table: TableRef) => invoke<Structure>('db_structure', { sessionId, table }),
  dbRows: (
    sessionId: string,
    table: TableRef,
    offset: number,
    limit: number,
    orderBy: string | null,
    descending: boolean,
    filter: string | null,
  ) => invoke<ResultSet>('db_rows', { sessionId, table, offset, limit, orderBy, descending, filter }),
  dbInsert: (sessionId: string, table: TableRef, values: CellValue[]) => invoke<TxState>('db_insert', { sessionId, table, values }),
  dbUpdate: (sessionId: string, table: TableRef, key: CellValue[], values: CellValue[]) =>
    invoke<TxState>('db_update', { sessionId, table, key, values }),
  dbDeleteRows: (sessionId: string, table: TableRef, keys: CellValue[][]) =>
    invoke<TxState>('db_delete_rows', { sessionId, table, keys }),
  dbQuery: (sessionId: string, sql: string) => invoke<QueryOutcome>('db_query', { sessionId, sql }),
  /** Stop the query in progress; false when there is none. */
  dbStop: (sessionId: string) => invoke<boolean>('db_stop', { sessionId }),
  dbTx: (sessionId: string) => invoke<TxState>('db_tx', { sessionId }),
  dbColumns: (sessionId: string, database: string) => invoke<TableColumns[]>('db_columns', { sessionId, database }),
  /** Saved queries and history; `id` is the connection's. */
  dbQueries: (id: string) => invoke<Queries>('db_queries', { id }),
  dbQuerySave: (id: string, queryId: string | null, name: string, sql: string) => invoke<SavedQuery>('db_query_save', { id, queryId, name, sql }),
  dbQueryDelete: (id: string, queryId: string) => invoke<void>('db_query_delete', { id, queryId }),
  dbHistoryClear: (id: string) => invoke<void>('db_history_clear', { id }),
  dbHistorySet: (id: string, on: boolean) => invoke<void>('db_history_set', { id, on }),
  dbSchemas: (sessionId: string) => invoke<string[]>('db_schemas', { sessionId }),
  dbDatabaseOptions: (sessionId: string, name: string | null) => invoke<DatabaseOptions>('db_database_options', { sessionId, name }),
  dbDesign: (sessionId: string, table: TableRef) => invoke<TableDesign>('db_design', { sessionId, table }),
  dbSource: (sessionId: string, table: TableInfo) => invoke<string>('db_source', { sessionId, table }),
  dbPlan: (sessionId: string, change: SchemaChange) => invoke<SchemaPlan>('db_plan', { sessionId, change }),
  /** `password` fills in for the mark that stands for it in the statements. */
  dbRunPlan: (sessionId: string, plan: SchemaPlan, password: string | null = null) => invoke<SchemaDone>('db_run_plan', { sessionId, plan, password }),
  dbObjects: (sessionId: string, database: string) => invoke<ObjectInfo[]>('db_objects', { sessionId, database }),
  dbObjectSource: (sessionId: string, object: ObjectInfo) => invoke<string>('db_object_source', { sessionId, object }),
  dbUsers: (sessionId: string) => invoke<UserInfo[]>('db_users', { sessionId }),
  dbGrants: (sessionId: string, user: UserRef) => invoke<Grant[]>('db_grants', { sessionId, user }),
  dbInsertMany: (sessionId: string, table: TableRef, columns: string[], rows: (string | null)[][]) =>
    invoke<TxState>('db_insert_many', { sessionId, table, columns, rows }),
  dbUpdateMany: (sessionId: string, table: TableRef, keys: CellValue[][], values: CellValue[]) =>
    invoke<TxState>('db_update_many', { sessionId, table, keys, values }),
  dbLoadCell: (sessionId: string, table: TableRef, key: CellValue[], column: string, path: string) =>
    invoke<TxState>('db_load_cell', { sessionId, table, key, column, path }),
  dbSaveCell: (sessionId: string, table: TableRef, key: CellValue[], column: string, path: string) =>
    invoke<number>('db_save_cell', { sessionId, table, key, column, path }),
  dbExport: (sessionId: string, source: ExportSource, format: ExportFormat, path: string) => invoke<number>('db_export', { sessionId, source, format, path }),
  dbCsvPreview: (path: string, delimiter: string | null) => invoke<CsvPreview>('db_csv_preview', { path, delimiter }),
  dbImportCsv: (sessionId: string, table: TableRef, csv: CsvImport, path: string) => invoke<[number, TxState]>('db_import_csv', { sessionId, table, import: csv, path }),
  dbRunFile: (sessionId: string, path: string, whole: boolean) => invoke<number>('db_run_file', { sessionId, path, whole }),
  dbDump: (sessionId: string, path: string, data: boolean) => invoke<DumpDone>('db_dump', { sessionId, path, data }),
  dbJob: (sessionId: string) => invoke<JobProgress | null>('db_job', { sessionId }),
  dbJobStop: (sessionId: string) => invoke<boolean>('db_job_stop', { sessionId }),
  dbRelations: (sessionId: string, database: string) => invoke<Relation[]>('db_relations', { sessionId, database }),
  dbProcesses: (sessionId: string) => invoke<Process[]>('db_processes', { sessionId }),
  dbEndProcess: (sessionId: string, id: string, connection: boolean) => invoke<void>('db_end_process', { sessionId, id, connection }),
  dbCreateFile: (path: string) => invoke<void>('db_create_file', { path }),
  dbCommit: (sessionId: string) => invoke<TxState>('db_commit', { sessionId }),
  dbRollback: (sessionId: string) => invoke<TxState>('db_rollback', { sessionId }),
  dbSafeMode: (sessionId: string, on: boolean) => invoke<TxState>('db_safe_mode', { sessionId, on }),
  dbClose: (sessionId: string) => invoke<void>('db_close', { sessionId }),
};

/**
 * The Android app has buckets instead of drives (nothing is mounted), and pages instead of
 * windows. The rest of the interface keeps calling the same names.
 */
const phoneApi: Partial<typeof desktopApi> = {
  startupError: () => Promise.resolve(null),
  platformInfo: () => Promise.resolve({ os: 'android', mountBase: '', mirrorBase: '', freeLetters: [], mountSupport: true }),
  listDrives: async () => {
    const buckets = await invoke<(Connection & { id: string; name: string; bucket: string; prefix: string })[]>(inApp ? 'list_buckets_saved' : 'list_drives');
    return buckets.map((bucket) => ({ ...bucket, mode: 'direct', mountPoint: '', cacheGb: 0, autoMount: false, status: { state: 'stopped' } }));
  },
  saveDrive: (input) => invoke<Drive>(inApp ? 'save_bucket' : 'save_drive', { input }),
  deleteDrive: (id) => invoke<void>(inApp ? 'delete_bucket' : 'delete_drive', { id }),
  mountDrive: () => Promise.resolve(),
  openDrive: async (id) => goTo(`/files.html?bucket=${encodeURIComponent(id)}`),
  getAutostart: () => Promise.resolve(false),
  setLanguage: () => Promise.resolve(),
  openTerminal: async (hostId) => goTo(`/terminal.html?host=${encodeURIComponent(hostId ?? '')}`),
  openFiles: async (hostId) => goTo(`/files.html?host=${encodeURIComponent(hostId)}`),
  openDb: async (id) => goTo(`/db.html?id=${encodeURIComponent(id)}`),
};

export const api: typeof desktopApi & { bucketOpen: (id: string) => Promise<FilesOpened> } = {
  ...desktopApi,
  ...(mobile ? phoneApi : {}),
  /** Browse a saved bucket (Android); the session works like one of `filesOpen`. */
  bucketOpen: (id) => invoke<FilesOpened>(inApp ? 'bucket_open' : 'files_open', { id }),
};

export function onDrivesChanged(handler: () => void): void {
  if (inApp) void listen('drives-changed', handler);
}

function channel(onEvent: (event: TermEvent) => void): Channel<TermEvent> {
  const events = new Channel<TermEvent>();
  events.onmessage = onEvent;
  return events;
}

function transferChannel(onEvent: (event: TransferEvent) => void): Channel<TransferEvent> {
  const events = new Channel<TransferEvent>();
  events.onmessage = onEvent;
  return events;
}

/** The main window asked the terminal window for another tab (see `open_terminal`). */
export function onTerminalOpen(handler: (hostId: string | null) => void): void {
  if (inApp) void listen<{ hostId: string | null }>('terminal-open', (event) => handler(event.payload.hostId));
}

export function onQuitBlocked(handler: (info: QuitBlocked) => void): void {
  if (inApp) void listen<QuitBlocked>('quit-blocked', (event) => handler(event.payload));
}

// ---------- Browser preview stand-in ----------

const previewDrives: DriveView[] = [];
const previewHosts: SshHost[] = [];
const previewInputs = new Map<string, (data: string) => void>();

/** A pretend shell that echoes what is typed, so the terminal can be worked on in a browser. */
async function previewTerm(onEvent: (event: TermEvent) => void): Promise<string> {
  await new Promise((resolve) => setTimeout(resolve, 350));
  const id = `p${Math.random().toString(16).slice(2)}`;
  const send = (text: string) => onEvent({ kind: 'data', data: [...new TextEncoder().encode(text)] });
  send(`${t('term.preview')}\r\n$ `);
  previewInputs.set(id, (data) => {
    if (data === '\x04') {
      previewInputs.delete(id);
      return onEvent({ kind: 'closed', exitStatus: 0 });
    }
    send(data.replace(/\r/g, '\r\n$ '));
  });
  return id;
}
const previewRemote: RemoteHost = {
  enabled: true,
  name: 'Laptop',
  server: '',
  webPorts: [3000, 8080],
  devices: [{ key: 'k1', name: 'V2352', connected: true, sharing: false }],
  problem: null,
};
let previewAutostart = false;
const previewDbs: DbConnection[] = [
  {
    id: 'd1',
    name: 'Toko (produksi)',
    engine: 'mysql',
    host: '127.0.0.1',
    port: 3306,
    username: 'toko',
    database: 'toko',
    path: '',
    sshHostId: null,
    tls: 'prefer',
  },
];
let previewTx: TxState = { safeMode: true, open: false, pending: 0 };

/** A pretend folder tree for the file window: `/home/anda` with a few files on each side. */
function previewListing(path: string): Listing {
  const now = Date.now() / 1000;
  const file = (name: string, size: number): FileEntry => ({
    name,
    path: `${path.replace(/\/$/, '')}/${name}`,
    isDir: false,
    isLink: false,
    size,
    modified: now - size,
    permissions: 0o644,
  });
  const dir = (name: string): FileEntry => ({ ...file(name, 0), isDir: true, permissions: 0o755 });
  const parent = path === '/' ? null : path.replace(/\/[^/]*$/, '') || '/';
  return {
    path,
    parent,
    entries: [dir('Dokumen'), dir('Foto'), file('catatan.txt', 1_240), file('laporan-2026.pdf', 2_400_000), file('.bashrc', 3_771)],
  };
}

async function previewTransfer(items: TransferItem[], onEvent: (event: TransferEvent) => void): Promise<string> {
  const total = items.length * 5_000_000;
  let done = 0;
  const timer = setInterval(() => {
    done += 500_000;
    if (done >= total) {
      clearInterval(timer);
      onEvent({ kind: 'done' });
    } else {
      const current = items[Math.floor(done / 5_000_000)]!.source;
      onEvent({ kind: 'progress', bytesDone: done, bytesTotal: total, filesDone: Math.floor(done / 5_000_000), filesTotal: items.length, current });
    }
  }, 120);
  return `t${Date.now()}`;
}

async function preview<T>(command: string, args: Record<string, unknown>): Promise<T> {
  await new Promise((resolve) => setTimeout(resolve, 350));
  const find = (id: unknown) => previewDrives.find((drive) => drive.id === id);
  const answer = (): unknown => {
    switch (command) {
      case 'startup_error':
        return null;
      case 'platform_info':
        return {
          os: 'linux',
          mountBase: '/home/anda/AwanDrive',
          mirrorBase: '/home/anda/AwanDrive',
          freeLetters: [],
          mountSupport: true,
        };
      case 'list_drives':
        return structuredClone(previewDrives);
      case 'list_buckets': {
        const connection = args.connection as Connection;
        if (connection.accessKeyId === 'salah') throw { code: 'auth_failed', detail: 'SignatureDoesNotMatch' };
        if (connection.accessKeyId === 'terbatas') throw { code: 'access_denied', detail: 'AccessDenied' };
        return ['arsip-kantor', 'foto-keluarga', 'backup-laptop'];
      }
      case 'check_bucket':
        if (args.bucket === 'tidak-ada') throw { code: 'bucket_not_found', detail: 'directory not found' };
        return null;
      case 'mirror_space': {
        // "backup-laptop" stands in for a bucket too big for the disk.
        const big = args.bucket === 'backup-laptop';
        const bucketBytes = big ? 100e9 : 3.4e9;
        const freeBytes = 40e9;
        return { bucketBytes, localBytes: 0, freeBytes, neededBytes: bucketBytes, enough: !big };
      }
      case 'save_drive': {
        const { secretAccessKey: _secret, id, ...rest } = args.input as DriveInput;
        const existing = find(id);
        if (existing) return Object.assign(existing, rest);
        const drive: DriveView = { ...rest, id: `d${Date.now()}`, status: { state: 'stopped' } };
        previewDrives.push(drive);
        return drive;
      }
      case 'delete_drive':
        previewDrives.splice(previewDrives.findIndex((drive) => drive.id === args.id), 1);
        return null;
      case 'mount_drive': {
        const drive = find(args.id)!;
        drive.status =
          drive.mode === 'mirror'
            ? { state: 'mirroring', syncing: false, changesWaiting: false, lastSynced: Date.now() / 1000, problem: null }
            : { state: 'mounted', uploadsInProgress: 0, uploadsQueued: 0 };
        return null;
      }
      case 'sync_drive': {
        const status = find(args.id)!.status;
        if (status.state === 'mirroring') Object.assign(status, { lastSynced: Date.now() / 1000, problem: null });
        return null;
      }
      case 'unmount_drive':
        find(args.id)!.status = { state: 'stopped' };
        return null;
      case 'remote_host':
        return structuredClone(previewRemote);
      case 'remote_enable':
        Object.assign(previewRemote, args.input, { enabled: true });
        return null;
      case 'remote_disable':
        previewRemote.enabled = false;
        return null;
      case 'remote_invite':
        return { code: 'awandrive://pair/contoh', svg: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M1 1h3v3H1zM5 1h3v3H5zM1 5h3v3H1zM6 6h1v1H6z"/></svg>' };
      case 'remote_revoke':
        previewRemote.devices = previewRemote.devices.filter((device) => device.key !== args.key);
        return null;
      case 'remote_computers':
        return [{ id: 'a1', name: 'PC kantor', connected: true }, { id: 'a2', name: 'Laptop rumah', connected: false }];
      case 'remote_pair':
        return { id: 'a3', name: 'Laptop baru', connected: true };
      case 'remote_share':
        for (const device of previewRemote.devices) device.sharing = device.key === args.key;
        return { count: Object.values(args.selection as Record<string, string[]>).flat().length, skipped: [] };
      case 'remote_shared':
        return args.id === 'a1' ? { names: ['Server web', 'Produksi', 'Foto'] } : null;
      case 'remote_save_shared':
        return { count: 3, skipped: [] };
      case 'remote_web_ports':
        return [3000, 8080];
      case 'list_hosts':
        return structuredClone(previewHosts);
      case 'save_host': {
        const { secret: _secret, id, ...rest } = args.input as SshHostInput;
        const newId = rest.source === 'sshConfig' ? `c:${rest.name}` : `h${Date.now()}`;
        const existing = previewHosts.find((host) => host.id === id);
        if (existing) return Object.assign(existing, rest, { id: rest.source === existing.source ? existing.id : newId });
        const host: SshHost = { ...rest, id: newId, readOnly: false };
        previewHosts.push(host);
        return host;
      }
      case 'import_ssh_config':
        return { added: ['contoh-impor'], skipped: [] };
      case 'export_ssh_config':
        return previewHosts.length;
      case 'delete_host':
        previewHosts.splice(previewHosts.findIndex((host) => host.id === args.id), 1);
        return null;
      case 'files_open':
        return { sessionId: 'f1', home: '/home/anda', protocol: 'ssh' };
      case 'files_list':
      case 'local_list':
        return previewListing(String(args.path) || '/home/anda');
      case 'local_home':
        return '/home/anda';
      case 'db_list':
        return structuredClone(previewDbs);
      case 'db_save': {
        const { secret: _secret, id, ...rest } = args.input as DbConnectionInput;
        const existing = previewDbs.find((db) => db.id === id);
        if (existing) return Object.assign(existing, rest);
        const db: DbConnection = { ...rest, id: `d${Date.now()}` };
        previewDbs.push(db);
        return db;
      }
      case 'db_delete':
        previewDbs.splice(previewDbs.findIndex((db) => db.id === args.id), 1);
        return null;
      case 'db_test':
        return '10.11.6-MariaDB';
      case 'db_open':
        return {
          sessionId: 'q1',
          engine: 'mysql',
          serverVersion: '10.11.6-MariaDB',
          databases: ['information_schema', 'toko'],
          current: 'toko',
          tx: previewTx,
        };
      case 'db_databases':
        return ['information_schema', 'toko'];
      case 'db_tables':
        return [
          { schema: 'toko', name: 'barang', isView: false },
          { schema: 'toko', name: 'pelanggan', isView: false },
          { schema: 'toko', name: 'pemasok', isView: false },
          { schema: 'toko', name: 'pembelian', isView: false },
          { schema: 'toko', name: 'barang_murah', isView: true },
        ];
      case 'db_structure':
        return {
          columns: [
            { name: 'id', dataType: 'int(11)', nullable: false, default: null, primaryKey: true, extra: 'auto_increment' },
            { name: 'nama', dataType: 'varchar(80)', nullable: false, default: null, primaryKey: false, extra: '' },
            { name: 'harga', dataType: 'decimal(12,2)', nullable: true, default: '0.00', primaryKey: false, extra: '' },
            { name: 'foto', dataType: 'blob', nullable: true, default: null, primaryKey: false, extra: '' },
          ],
          indexes: [{ name: 'PRIMARY', definition: 'PRIMARY KEY (id)' }],
        };
      case 'db_rows':
        return {
          columns: ['id', 'nama', 'harga', 'foto'],
          rows: Array.from({ length: 24 }, (_, i) => [
            String(i + 1),
            ['Apel', 'Pir', 'Mangga', 'Jeruk'][i % 4] + ` ${i + 1}`,
            i % 5 === 0 ? null : (i * 1250.5).toFixed(2),
            i % 3 === 0 ? { binary: 2048, hex: 'ffd8ffe000104a46' } : null,
          ]),
          truncated: false,
          rowsAffected: null,
        };
      case 'db_query':
        if (/error/i.test(String(args.sql))) throw { code: 'db_error', detail: "Unknown column 'error' in 'field list' [1054]" };
        return {
          results: [{ columns: ['jumlah'], rows: [['24']], truncated: false, rowsAffected: null }],
          elapsedMs: 3,
          implicitCommit: false,
          tx: previewTx,
        };
      case 'db_insert':
      case 'db_update':
      case 'db_delete_rows':
      case 'db_insert_many':
      case 'db_update_many':
      case 'db_load_cell':
        previewTx = { ...previewTx, open: true, pending: previewTx.pending + 1 };
        return previewTx;
      case 'db_schemas':
        return [];
      case 'db_database_options':
        return {
          charsets: [
            { name: 'latin1', collations: ['latin1_swedish_ci', 'latin1_bin'] },
            { name: 'utf8mb4', collations: ['utf8mb4_general_ci', 'utf8mb4_unicode_ci', 'utf8mb4_bin'] },
          ],
          owners: [],
          charset: 'utf8mb4',
          collation: 'utf8mb4_general_ci',
          owner: '',
        };
      case 'db_design': {
        const column = (name: string, dataType: string, rest: Partial<ColumnDesign> = {}): ColumnDesign => ({
          original: name, name, dataType, nullable: true, default: null, autoIncrement: false, comment: '', generated: false, ...rest,
        });
        return {
          schema: 'toko',
          name: (args.table as TableRef).name,
          comment: 'Daftar barang',
          columns: [
            column('id', 'int(11)', { nullable: false, autoIncrement: true }),
            column('nama', 'varchar(80)', { nullable: false }),
            column('harga', 'decimal(12,2)', { default: '0.00', comment: 'Rupiah' }),
            column('pemasok_id', 'int(11)'),
            column('foto', 'blob'),
          ],
          primaryKey: ['id'],
          indexes: [
            { original: 'nama', name: 'nama', columns: ['nama'], unique: true, custom: false, definition: '', constraint: false },
            { original: 'cari', name: 'cari', columns: ['nama'], unique: false, custom: true, definition: 'FULLTEXT (nama)', constraint: false },
          ],
          foreignKeys: [
            { original: 'fk_pemasok', name: 'fk_pemasok', columns: ['pemasok_id'], refSchema: 'toko', refTable: 'pemasok', refColumns: ['id'], onDelete: 'CASCADE', onUpdate: 'NO ACTION', custom: false },
          ],
          checks: [{ original: 'harga_ok', name: 'harga_ok', expression: '`harga` >= 0' }],
        };
      }
      case 'db_source':
        return 'CREATE TABLE `barang` (\n  `id` int(11) NOT NULL AUTO_INCREMENT,\n  PRIMARY KEY (`id`)\n);';
      case 'db_plan':
        return { statements: [`-- ${JSON.stringify(args.change)}`], mode: 'immediate', leave: null, enter: null, restore: null };
      case 'db_tx':
        return previewTx;
      case 'db_columns':
        return [
          { schema: 'toko', name: 'barang', columns: ['id', 'nama', 'harga', 'pemasok_id', 'foto'], keys: ['id'] },
          { schema: 'toko', name: 'pelanggan', columns: ['id', 'nama', 'telepon', 'alamat'], keys: ['id'] },
          { schema: 'toko', name: 'pemasok', columns: ['id', 'nama', 'kota'], keys: ['id'] },
          { schema: 'toko', name: 'pembelian', columns: ['id', 'barang_id', 'pelanggan_id', 'jumlah', 'tanggal'], keys: ['id'] },
        ];
      case 'db_relations': {
        const relation = (from: string, column: string, to: string): Relation => ({
          table: { schema: 'toko', name: from }, columns: [column], refTable: { schema: 'toko', name: to }, refColumns: ['id'],
        });
        return [relation('barang', 'pemasok_id', 'pemasok'), relation('pembelian', 'barang_id', 'barang'), relation('pembelian', 'pelanggan_id', 'pelanggan')];
      }
      case 'db_queries':
        return {
          saved: [{ id: 'a1', name: 'Stok menipis', sql: 'SELECT nama FROM barang WHERE stok < 5;' }],
          history: [{ at: Date.now(), sql: 'SELECT COUNT(*) AS jumlah FROM barang', ok: true, elapsedMs: 3 }],
          historyOff: false,
        };
      case 'db_query_save':
        return { id: args.queryId ?? 'a2', name: args.name, sql: args.sql };
      case 'db_objects':
        return [
          { kind: 'function', schema: 'toko', name: 'diskon', detail: 'harga decimal(12,2)' },
          { kind: 'trigger', schema: 'toko', name: 'catat_harga', detail: 'barang' },
        ];
      case 'db_object_source':
        return `CREATE ${(args.object as ObjectInfo).kind.toUpperCase()} \`${(args.object as ObjectInfo).name}\` …;`;
      case 'db_users':
        return [{ name: 'kasir', host: '%', flags: { login: true, superuser: false, createDb: false, createRole: false } }];
      case 'db_grants':
        return [{ scope: { on: 'database', name: 'toko' }, privileges: ['SELECT', 'INSERT'], grantable: false }];
      case 'db_run_plan':
        return { tx: previewTx, current: 'toko' };
      case 'db_commit':
      case 'db_rollback':
        previewTx = { ...previewTx, open: false, pending: 0 };
        return previewTx;
      case 'db_safe_mode':
        previewTx = { ...previewTx, safeMode: Boolean(args.on) };
        return previewTx;
      case 'get_autostart':
        return previewAutostart;
      case 'set_autostart':
        previewAutostart = Boolean(args.enabled);
        return null;
      default:
        return null;
    }
  };
  return answer() as T;
}
