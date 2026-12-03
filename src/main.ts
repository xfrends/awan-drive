/** Entry point of the window: wires the sections, the drive list, and the setup dialog. */
import { api, asAppError, onDrivesChanged, onQuitBlocked } from './api.ts';
import { ask } from './confirm.ts';
import { initDrives, refresh, showBanner, showError } from './drives.ts';
import { messageOf } from './messages.ts';
import { initWizard, openWizard } from './stepper.ts';

const autostart = document.querySelector<HTMLInputElement>('#autostart')!;
const addButton = document.querySelector<HTMLButtonElement>('#add-drive')!;
const navItems = [...document.querySelectorAll<HTMLButtonElement>('.nav')];
const panels = [...document.querySelectorAll<HTMLElement>('[data-panel]')];

/** How often the list is reloaded while the window is visible (upload counts, dead mounts). */
const REFRESH_MS = 3000;

/** Show one section's panel and mark its entry on the left. */
function showView(view: string): void {
  for (const item of navItems) {
    if (item.dataset.view === view) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
  for (const panel of panels) panel.hidden = panel.dataset.panel !== view;
}

async function init(): Promise<void> {
  initDrives({ onEdit: (drive) => void openWizard(drive) });
  initWizard({ onChanged: () => void refresh() });
  addButton.addEventListener('click', () => void openWizard());
  for (const item of navItems) item.addEventListener('click', () => showView(item.dataset.view!));

  document.querySelector<HTMLAnchorElement>('#credit')!.addEventListener('click', (event) => {
    event.preventDefault();
    api.openWebsite().catch((err) => showError(asAppError(err)));
  });

  const startupError = await api.startupError();
  if (startupError) {
    showBanner(`${messageOf(startupError)} (${startupError.detail})`);
    addButton.disabled = true;
    return;
  }

  const platform = await api.platformInfo();
  if (!platform.mountSupport) {
    showBanner(
      platform.os === 'windows'
        ? 'WinFsp belum terpasang, jadi drive belum bisa dimunculkan di Explorer. Pasang dari winfsp.dev lalu buka ulang Awan Drive.'
        : 'FUSE 3 belum terpasang, jadi drive belum bisa dipasang. Jalankan "sudo apt install fuse3" lalu buka ulang Awan Drive.',
    );
  }

  autostart.checked = await api.getAutostart().catch(() => false);
  autostart.addEventListener('change', () => {
    api.setAutostart(autostart.checked).catch((err) => {
      autostart.checked = !autostart.checked;
      showError(asAppError(err));
    });
  });

  document.querySelector<HTMLButtonElement>('#quit')!.addEventListener('click', () => void api.quitApp(false));
  onQuitBlocked(async (info) => {
    const text =
      info.pendingUploads > 0
        ? `Masih ada ${info.pendingUploads} file yang belum selesai diunggah. Kalau keluar sekarang, unggahannya dilanjutkan saat drive dipasang lagi.`
        : 'Ada program yang masih membuka file di salah satu drive. Kalau keluar sekarang, perubahan yang belum disimpan di program itu bisa hilang.';
    if (await ask({ title: 'Keluar dari Awan Drive?', text, confirm: 'Keluar sekarang', danger: true })) {
      await api.quitApp(true);
    }
  });

  onDrivesChanged(() => void refresh());
  await refresh();
  setInterval(() => {
    // Nothing to update while hidden in the tray or while a dialog is being filled in.
    if (document.visibilityState === 'visible' && !document.querySelector('dialog[open]')) void refresh();
  }, REFRESH_MS);
}

void init();
