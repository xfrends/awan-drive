/**
 * The window's side of the app's commands (see src-tauri/src/commands.rs).
 *
 * Outside the app (plain `npm run dev` in a browser) there is no backend, so a small
 * in-memory stand-in answers instead; it exists only to work on the interface.
 */
import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export interface Connection {
  provider: string;
  endpoint: string;
  region: string;
  accessKeyId: string;
  forcePathStyle: boolean;
}

export interface Drive extends Connection {
  id: string;
  name: string;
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
  | { state: 'failed'; detail: string };

export interface DriveView extends Drive {
  status: DriveStatus;
}

export interface DriveInput extends Connection {
  id: string | null;
  name: string;
  /** null keeps the saved secret key (only when changing a drive). */
  secretAccessKey: string | null;
  bucket: string;
  prefix: string;
  mountPoint: string;
  cacheGb: number;
  autoMount: boolean;
}

export interface PlatformInfo {
  os: 'linux' | 'windows';
  mountBase: string;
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
}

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
  saveDrive: (input: DriveInput) => invoke<Drive>('save_drive', { input }),
  deleteDrive: (id: string) => invoke<void>('delete_drive', { id }),
  mountDrive: (id: string) => invoke<void>('mount_drive', { id }),
  unmountDrive: (id: string, force: boolean) => invoke<void>('unmount_drive', { id, force }),
  openDrive: (id: string) => invoke<void>('open_drive', { id }),
  getAutostart: () => invoke<boolean>('get_autostart'),
  setAutostart: (enabled: boolean) => invoke<void>('set_autostart', { enabled }),
  openWebsite: () => (inApp ? tauriInvoke<void>('open_website') : Promise.resolve(void window.open(WEBSITE, '_blank'))),
  quitApp: (force: boolean) => invoke<void>('quit_app', { force }),
};

export function onDrivesChanged(handler: () => void): void {
  if (inApp) void listen('drives-changed', handler);
}

export function onQuitBlocked(handler: (info: QuitBlocked) => void): void {
  if (inApp) void listen<QuitBlocked>('quit-blocked', (event) => handler(event.payload));
}

// ---------- Browser preview stand-in ----------

const previewDrives: DriveView[] = [];
let previewAutostart = false;

async function preview<T>(command: string, args: Record<string, unknown>): Promise<T> {
  await new Promise((resolve) => setTimeout(resolve, 350));
  const find = (id: unknown) => previewDrives.find((drive) => drive.id === id);
  const answer = (): unknown => {
    switch (command) {
      case 'startup_error':
        return null;
      case 'platform_info':
        return { os: 'linux', mountBase: '/home/anda/AwanDrive', freeLetters: [], mountSupport: true };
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
      case 'mount_drive':
        find(args.id)!.status = { state: 'mounted', uploadsInProgress: 0, uploadsQueued: 0 };
        return null;
      case 'unmount_drive':
        find(args.id)!.status = { state: 'stopped' };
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
