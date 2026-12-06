/**
 * The window's side of the app's commands (see src-tauri/src/commands.rs).
 *
 * Outside the app (plain `npm run dev` in a browser) there is no backend, so a small
 * in-memory stand-in answers instead; it exists only to work on the interface.
 */
import { Channel, invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { t } from './i18n.ts';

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
  os: 'linux' | 'windows';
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
}

/** How the app logs in to an SSH host. Only the key file's path is kept, never the key. */
export type SshAuth = { method: 'password' } | { method: 'key'; keyPath: string };

/** sshConfig: a block in ~/.ssh/config (id `c:<alias>`). app: kept by the app only. */
export type HostSource = 'sshConfig' | 'app';

export interface SshHost {
  id: string;
  /** For ~/.ssh/config hosts, the alias after `Host`. */
  name: string;
  host: string;
  port: number;
  username: string;
  auth: SshAuth;
  source: HostSource;
  /** In an included file, or its block names more than one host: the app cannot change it. */
  readOnly: boolean;
}

/** What an import added to ~/.ssh/config, and what it left out because the name exists. */
export interface ImportSummary {
  added: string[];
  skipped: string[];
}

export interface SshHostInput extends Omit<SshHost, 'id' | 'readOnly'> {
  id: string | null;
  /** Password or key passphrase. null keeps the saved one; '' removes a saved passphrase. */
  secret: string | null;
}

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

export const api = {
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
  /** The language of what the backend draws itself (the tray menu). */
  setLanguage: (lang: string) => invoke<void>('set_language', { lang }),
};

export function onDrivesChanged(handler: () => void): void {
  if (inApp) void listen('drives-changed', handler);
}

function channel(onEvent: (event: TermEvent) => void): Channel<TermEvent> {
  const events = new Channel<TermEvent>();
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
let previewAutostart = false;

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
