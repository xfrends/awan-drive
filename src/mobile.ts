/**
 * What is different on a phone (the Android app). There is one window: the terminal, file and
 * database pages replace the main page in it and go back to it, instead of opening windows of
 * their own. `<html class="mobile">` switches the styles in `mobile.css`.
 */
import { open, save, type OpenDialogOptions, type SaveDialogOptions } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';

/** Also true in a desktop browser that pretends to be a phone, to work on the interface. */
export const mobile = /Android/i.test(navigator.userAgent);
const inApp = '__TAURI_INTERNALS__' in window;

if (mobile) document.documentElement.classList.add('mobile');

if (mobile) {
  // The bars of the system get the colour of the page (see MainActivity.kt).
  const paint = () => {
    const [red = 0, green = 0, blue = 0] = (getComputedStyle(document.querySelector('.topbar, .tabbar') ?? document.documentElement).backgroundColor.match(/\d+/g) ?? []).map(Number);
    (window as { AwanBars?: { paint(red: number, green: number, blue: number): void } }).AwanBars?.paint(red, green, blue);
  };
  addEventListener('load', paint);
  matchMedia('(prefers-color-scheme: dark)').addEventListener('change', paint);
}

/** Show another page of the app in this window. */
export function goTo(page: string): void {
  location.href = page;
}

/** Leave a terminal, file or database page: its window closes, or the main page comes back. */
export function leavePage(): void {
  // Past the extra step of `onBack` and the page itself.
  if (mobile) history.go(-2);
  else if (inApp) void getCurrentWindow().destroy();
  else window.close();
}

/**
 * Call `leave` for the back button (or gesture) and for `.back` buttons. It decides whether the
 * page is left, so there is always one more step back in the history to catch the next press.
 */
export function onBack(leave: () => void): void {
  if (!mobile) return;
  history.pushState(null, '');
  addEventListener('popstate', () => {
    history.pushState(null, '');
    leave();
  });
  for (const button of document.querySelectorAll<HTMLElement>('.back')) button.addEventListener('click', leave);
}

/** On the main page, let the back button close the dialog on top instead of the app. */
export function closeDialogsOnBack(): void {
  if (!mobile) return;
  const showModal = HTMLDialogElement.prototype.showModal;
  const shown: HTMLDialogElement[] = [];
  /** Whether the history has the extra step that a press of the button takes back. */
  let guarded = false;
  const guard = () => {
    if (!guarded) history.pushState(null, '');
    guarded = true;
  };
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
    showModal.call(this);
    shown.push(this);
    this.addEventListener('close', () => shown.splice(shown.indexOf(this), 1), { once: true });
    guard();
  };
  addEventListener('popstate', () => {
    guarded = false;
    const top = shown.at(-1);
    if (!top) return;
    // The same as Escape: a dialog that is busy refuses.
    if (top.dispatchEvent(new Event('cancel', { cancelable: true })) && top.open) top.close();
    if (shown.length > 1 || top.open) guard();
  });
}

/** Read a small file for a look at it: one in the app's Download folder, or from `previewPath`. */
export function readPreview(path: string): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>('read_preview', { path });
}

/** Where to download a file that is only looked at; give it back with `dropPicked`. */
export function previewPath(name: string): Promise<string> {
  return invoke<string>('preview_path', { name });
}

/**
 * Pick a file to read. A phone hands over an address only the system can open, so the file is
 * copied first: for good to the app's folder in Download (`keep`), or for now to its cache.
 */
export async function pickFile(options: OpenDialogOptions & { keep?: boolean }): Promise<string | null> {
  const { keep = false, filters, ...rest } = options;
  // Android filters by MIME type, which it does not know for .sql, .db and the like.
  const picked = await open({ ...rest, ...(mobile ? {} : { filters }), multiple: false, directory: false });
  if (typeof picked !== 'string' || !mobile) return picked as string | null;
  return (await invoke<string[]>('import_files', { uris: [picked], keep }))[0] ?? null;
}

/** Pick files of this phone to upload; returns copies to give back with `dropPicked`. */
export async function pickUploads(): Promise<string[]> {
  const picked = (await open({ multiple: true, directory: false })) as string[] | string | null;
  const uris = Array.isArray(picked) ? picked : picked ? [picked] : [];
  return uris.length ? invoke<string[]>('import_files', { uris, keep: false }) : [];
}

export function dropPicked(paths: string[]): void {
  void invoke('drop_imported', { paths }).catch(() => {});
}

/** Pick a private key; a phone keeps the key itself, since the file cannot be read again later. */
export async function pickKeyFile(title: string): Promise<string | null> {
  const picked = await open({ title, multiple: false, directory: false });
  if (typeof picked !== 'string') return null;
  return mobile ? invoke<string>('import_key', { uri: picked }) : picked;
}

/** Choose where to write a new file; on a phone, always the app's folder in Download. */
export function pickSaveFile(options: SaveDialogOptions): Promise<string | null> {
  return mobile ? invoke<string>('download_path', { name: options.defaultPath ?? 'file' }) : save(options);
}
