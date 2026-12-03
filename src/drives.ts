/** The drive list: one row per drive with its status and actions. */
import { api, asAppError, type AppError, type DriveView } from './api.ts';
import { ask } from './confirm.ts';
import { messageOf } from './messages.ts';

const list = document.querySelector<HTMLUListElement>('#drive-list')!;
const empty = document.querySelector<HTMLElement>('#empty')!;
const banner = document.querySelector<HTMLElement>('#banner')!;

/** A disk with a cloud on it. Fixed markup, so innerHTML is safe here. */
const DRIVE_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
  '<rect x="3" y="15" width="18" height="6" rx="2"/><path d="M17 18h.01"/>' +
  '<path d="M8.5 11.5a3 3 0 0 1-.3-5.98 4 4 0 0 1 7.7.98 2.5 2.5 0 0 1-.4 5H8.5z"/></svg>';

let drives: DriveView[] = [];
/** Drives with an action in flight (their buttons are disabled meanwhile). */
const busy = new Set<string>();
let onEdit: (drive: DriveView) => void = () => {};

export function showError(error: AppError): void {
  banner.textContent = `${messageOf(error)} (${error.detail})`;
  banner.hidden = false;
}

export function showBanner(text: string): void {
  banner.textContent = text;
  banner.hidden = !text;
}

export function currentDrives(): DriveView[] {
  return drives;
}

function button(label: string, className: string, action: () => void, disabled = false): HTMLButtonElement {
  const el = document.createElement('button');
  el.type = 'button';
  el.className = className;
  el.textContent = label;
  el.disabled = disabled;
  el.addEventListener('click', action);
  return el;
}

function statusOf(drive: DriveView): { text: string; kind: string; detail?: string } {
  const status = drive.status;
  if (busy.has(drive.id)) return { text: 'Memproses…', kind: 'working' };
  switch (status.state) {
    case 'starting':
      return { text: 'Memasang…', kind: 'working' };
    case 'mounted': {
      const uploads = status.uploadsInProgress + status.uploadsQueued;
      return uploads > 0
        ? { text: `Mengunggah ${uploads} file`, kind: 'working' }
        : { text: 'Terpasang', kind: 'ok' };
    }
    case 'failed':
      return { text: 'Gagal dipasang', kind: 'error', detail: status.detail };
    default:
      return { text: 'Tidak terpasang', kind: 'idle' };
  }
}

function render(): void {
  empty.hidden = drives.length > 0;
  list.replaceChildren(
    ...drives.map((drive) => {
      const item = document.createElement('li');
      item.className = 'drive';
      const status = statusOf(drive);
      const mounted = drive.status.state === 'mounted';
      const locked = busy.has(drive.id) || drive.status.state === 'starting';

      const icon = document.createElement('span');
      icon.className = 'drive-icon';
      icon.innerHTML = DRIVE_ICON;

      const body = document.createElement('div');
      body.className = 'drive-body';
      const head = document.createElement('div');
      head.className = 'drive-head';
      const name = document.createElement('strong');
      name.textContent = drive.name; // textContent everywhere: names come from the user
      const badge = document.createElement('span');
      badge.className = `badge ${status.kind}`;
      badge.textContent = status.text;
      head.append(name, badge);

      const meta = document.createElement('div');
      meta.className = 'drive-meta';
      const source = document.createElement('span');
      source.textContent = drive.prefix ? `${drive.bucket}/${drive.prefix}` : drive.bucket;
      const location = document.createElement('span');
      location.className = 'path';
      location.textContent = drive.mountPoint;
      meta.append(source, location);

      const actions = document.createElement('div');
      actions.className = 'drive-actions';
      if (mounted) {
        actions.append(
          button('Buka', 'btn outline', () => void open(drive), locked),
          button('Lepas', 'btn', () => void unmount(drive), locked),
        );
      } else {
        actions.append(
          button('Pasang', 'btn outline', () => void mount(drive), locked),
          button('Ubah', 'btn', () => onEdit(drive), locked),
          button('Hapus', 'btn', () => void remove(drive), locked),
        );
      }

      body.append(head, meta);
      if (status.detail) {
        const detail = document.createElement('p');
        detail.className = 'drive-error';
        detail.textContent = status.detail;
        body.append(detail);
      }
      item.append(icon, body, actions);
      return item;
    }),
  );
}

export async function refresh(): Promise<void> {
  try {
    drives = await api.listDrives();
    render();
  } catch (err) {
    showError(asAppError(err));
  }
}

/** Run an action on a drive with its buttons disabled, then reload the list. */
async function act(drive: DriveView, action: () => Promise<void>): Promise<AppError | null> {
  busy.add(drive.id);
  render();
  let failure: AppError | null = null;
  try {
    await action();
    showBanner('');
  } catch (err) {
    failure = asAppError(err);
  }
  busy.delete(drive.id);
  await refresh();
  return failure;
}

async function mount(drive: DriveView): Promise<void> {
  const failure = await act(drive, () => api.mountDrive(drive.id));
  if (failure) showError(failure);
}

async function open(drive: DriveView): Promise<void> {
  try {
    await api.openDrive(drive.id);
  } catch (err) {
    showError(asAppError(err));
  }
}

async function unmount(drive: DriveView): Promise<void> {
  const failure = await act(drive, () => api.unmountDrive(drive.id, false));
  if (!failure) return;
  const question =
    failure.code === 'uploads_pending'
      ? {
          title: 'Masih ada file yang diunggah',
          text: `Ada ${failure.detail} file di "${drive.name}" yang belum selesai diunggah. Kalau dilepas sekarang, unggahannya dilanjutkan saat drive dipasang lagi.`,
        }
      : failure.code === 'drive_in_use'
        ? {
            title: 'Drive sedang dipakai',
            text: `Ada program yang masih membuka file di "${drive.name}". Tutup file itu dulu, atau lepas paksa (perubahan yang belum disimpan di program itu bisa hilang).`,
          }
        : null;
  if (!question) return showError(failure);
  if (!(await ask({ ...question, confirm: 'Lepas sekarang', danger: true }))) return;
  const forced = await act(drive, () => api.unmountDrive(drive.id, true));
  if (forced) showError(forced);
}

async function remove(drive: DriveView): Promise<void> {
  const sure = await ask({
    title: `Hapus drive "${drive.name}"?`,
    text: 'Pengaturan, secret key tersimpan, dan cache drive ini dihapus dari komputer. Isi bucket tidak disentuh.',
    confirm: 'Hapus drive',
    danger: true,
  });
  if (!sure) return;
  const failure = await act(drive, () => api.deleteDrive(drive.id));
  if (failure) showError(failure);
}

export function initDrives(options: { onEdit: (drive: DriveView) => void }): void {
  onEdit = options.onEdit;
}
