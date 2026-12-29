/** The drive list: one row per drive with its status and actions. */
import { api, asAppError, type AppError, type DriveView } from './api.ts';
import { ask } from './confirm.ts';
import { formatBytes, spaceShortfall } from './format.ts';
import { locale, t } from './i18n.ts';
import { messageOf } from './messages.ts';
import { mobile } from './mobile.ts';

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

/** The bisync safety stops: the user decides, through "Sinkronkan", whether to go past them. */
const SAFETY_STOPS = ['mirror_local_empty', 'mirror_bucket_empty', 'mirror_too_many_changes'];

function clock(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleTimeString(locale(), { hour: '2-digit', minute: '2-digit' });
}

function statusOf(drive: DriveView): { text: string; kind: string; detail?: string; note?: string } {
  const status = drive.status;
  if (busy.has(drive.id)) return { text: t('drive.working'), kind: 'working' };
  switch (status.state) {
    case 'mirroring': {
      const note = status.lastSynced ? t('drive.lastSynced', { time: clock(status.lastSynced) }) : undefined;
      const problem = status.problem;
      if (problem?.code === 'endpoint_unreachable') {
        return { text: t('drive.offline'), kind: 'idle', note: t('drive.offlineNote') };
      }
      if (problem?.code === 'disk_space_low') {
        const short = spaceShortfall(problem.detail);
        const sizes = short ? t('drive.diskShortSizes', { needed: formatBytes(short.needed), free: formatBytes(short.free) }) : '';
        return {
          text: t('drive.diskShort'),
          kind: 'error',
          detail: t('drive.diskShortDetail', { message: messageOf(problem), sizes }),
          note,
        };
      }
      if (problem?.code === 'disk_full') {
        return { text: t('drive.diskFull'), kind: 'error', detail: t('drive.diskFullDetail', { message: messageOf(problem) }), note };
      }
      if (problem && SAFETY_STOPS.includes(problem.code)) {
        return { text: t('drive.syncHeld'), kind: 'working', detail: t('drive.syncHeldDetail', { message: messageOf(problem) }) };
      }
      if (problem) return { text: t('drive.syncFailed'), kind: 'error', detail: `${messageOf(problem)} (${problem.detail})`, note };
      if (status.syncing) return { text: t('drive.syncing'), kind: 'working', note };
      if (status.changesWaiting || !status.lastSynced) return { text: t('drive.syncWaiting'), kind: 'working', note };
      return { text: t('drive.synced'), kind: 'ok', note };
    }
    case 'starting':
      return { text: t('drive.mounting'), kind: 'working' };
    case 'mounted': {
      const uploads = status.uploadsInProgress + status.uploadsQueued;
      return uploads > 0
        ? { text: t('drive.uploading', { count: uploads }), kind: 'working' }
        : { text: t('drive.mounted'), kind: 'ok' };
    }
    case 'failed':
      return { text: t('drive.mountFailed'), kind: 'error', detail: status.detail };
    default:
      return { text: drive.mode === 'mirror' ? t('drive.syncStopped') : t('drive.notMounted'), kind: 'idle' };
  }
}

function render(): void {
  empty.hidden = drives.length > 0;
  list.replaceChildren(
    ...drives.map((drive) => {
      const item = document.createElement('li');
      item.className = 'drive';
      const status = statusOf(drive);
      const mounted = drive.status.state === 'mounted' || drive.status.state === 'mirroring';
      const mirror = drive.mode === 'mirror';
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
      head.append(name);
      if (!mobile) head.append(badge);

      const meta = document.createElement('div');
      meta.className = 'drive-meta';
      const source = document.createElement('span');
      const modeLabel = mobile ? '' : mirror ? t('drive.modeMirror') : drive.mode === 'direct' ? t('drive.modeDirect') : '';
      source.textContent = (drive.prefix ? `${drive.bucket}/${drive.prefix}` : drive.bucket) + modeLabel;
      const location = document.createElement('span');
      location.className = 'path';
      location.textContent = drive.mountPoint;
      meta.append(source, location);

      const actions = document.createElement('div');
      actions.className = 'drive-actions';
      if (mobile) {
        actions.append(
          button(t('drive.open'), 'btn outline', () => void open(drive), locked),
          button(t('drive.edit'), 'btn', () => onEdit(drive), locked),
          button(t('drive.remove'), 'btn', () => void remove(drive), locked),
        );
      } else if (mirror && mounted) {
        actions.append(
          button(t('drive.open'), 'btn outline', () => void open(drive), locked),
          button(t('drive.sync'), 'btn', () => void syncNow(drive), locked),
          button(t('drive.stop'), 'btn', () => void unmount(drive), locked),
        );
      } else if (mirror) {
        // The folder is usable while syncing is stopped; changes go out at the next start.
        actions.append(
          button(t('drive.open'), 'btn', () => void open(drive), locked),
          button(t('drive.start'), 'btn outline', () => void mount(drive), locked),
          button(t('drive.edit'), 'btn', () => onEdit(drive), locked),
          button(t('drive.remove'), 'btn', () => void remove(drive), locked),
        );
      } else if (mounted) {
        actions.append(
          button(t('drive.open'), 'btn outline', () => void open(drive), locked),
          button(t('drive.unmount'), 'btn', () => void unmount(drive), locked),
        );
      } else {
        actions.append(
          button(t('drive.mount'), 'btn outline', () => void mount(drive), locked),
          button(t('drive.edit'), 'btn', () => onEdit(drive), locked),
          button(t('drive.remove'), 'btn', () => void remove(drive), locked),
        );
      }

      body.append(head, meta);
      if (status.note) {
        const note = document.createElement('p');
        note.className = 'drive-note';
        note.textContent = status.note;
        body.append(note);
      }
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
      ? { title: t('drive.uploadsTitle'), text: t('drive.uploadsText', { count: failure.detail, name: drive.name }) }
      : failure.code === 'drive_in_use'
        ? { title: t('drive.inUseTitle'), text: t('drive.inUseText', { name: drive.name }) }
        : null;
  if (!question) return showError(failure);
  if (!(await ask({ ...question, confirm: t('drive.unmountNow'), danger: true }))) return;
  const forced = await act(drive, () => api.unmountDrive(drive.id, true));
  if (forced) showError(forced);
}

/** Sync a mirror drive now. Going past a safety stop is the user's call, so ask first. */
async function syncNow(drive: DriveView): Promise<void> {
  const code = drive.status.state === 'mirroring' ? drive.status.problem?.code : undefined;
  const question =
    code === 'mirror_local_empty'
      ? { title: t('drive.redownloadTitle'), text: t('drive.redownloadText', { name: drive.name }), confirm: t('drive.redownload') }
      : code === 'mirror_bucket_empty'
        ? {
            title: t('drive.reuploadTitle'),
            text: t('drive.reuploadText', { bucket: drive.bucket, name: drive.name }),
            confirm: t('drive.reupload'),
          }
        : code === 'mirror_too_many_changes'
          ? {
              title: t('drive.bigChangeTitle'),
              text: t('drive.bigChangeText', { name: drive.name }),
              confirm: t('drive.continue'),
              danger: true,
            }
          : null;
  if (question && !(await ask(question))) return;
  const failure = await act(drive, () => api.syncDrive(drive.id));
  if (failure) showError(failure);
}

async function remove(drive: DriveView): Promise<void> {
  const sure = await ask({
    title: t('drive.removeTitle', { name: drive.name }),
    text: drive.mode === 'mirror' ? t('drive.removeMirror', { path: drive.mountPoint }) : t('drive.removeStream'),
    confirm: t('drive.removeConfirm'),
    danger: true,
  });
  if (!sure) return;
  const failure = await act(drive, () => api.deleteDrive(drive.id));
  if (failure) showError(failure);
}

export function initDrives(options: { onEdit: (drive: DriveView) => void }): void {
  onEdit = options.onEdit;
}
