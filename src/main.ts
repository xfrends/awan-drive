/** Entry point of the window: wires the sections, the drive list, and the setup dialog. */
import { api, asAppError, onDrivesChanged, onQuitBlocked } from './api.ts';
import { ask } from './confirm.ts';
import { initDrives, refresh, showBanner, showError } from './drives.ts';
import { initDbs, refreshDbs } from './dbs.ts';
import { initDevices, refreshDevices } from './devices.ts';
import { initHosts, refreshHosts } from './hosts.ts';
import { applyI18n, lang, LANGS, setLang, t, type Lang } from './i18n.ts';
import { messageOf } from './messages.ts';
import { closeDialogsOnBack, mobile } from './mobile.ts';
import { initWizard, openWizard } from './stepper.ts';

const autostart = document.querySelector<HTMLInputElement>('#autostart')!;
const languageSelect = document.querySelector<HTMLSelectElement>('#language')!;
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
  // Coming back from another page shows the same section.
  if (mobile) history.replaceState(null, '', `#${view}`);
}

/** The language picker. Switching reloads this window, which redraws every text. */
function initLanguage(): void {
  languageSelect.replaceChildren(...LANGS.map((item) => new Option(item.label, item.id, false, item.id === lang())));
  languageSelect.addEventListener('change', () => {
    setLang(languageSelect.value as Lang);
    void api.setLanguage(lang()).finally(() => location.reload());
  });
  // The tray menu is drawn by the backend; tell it which language to use.
  void api.setLanguage(lang()).catch(() => {});
}

async function init(): Promise<void> {
  applyI18n();
  initLanguage();
  initDrives({ onEdit: (drive) => void openWizard(drive) });
  initWizard({ onChanged: () => void refresh() });
  addButton.addEventListener('click', () => void openWizard());
  for (const item of navItems) {
    item.addEventListener('click', () => {
      showView(item.dataset.view!);
      // ~/.ssh/config may have been edited outside the app meanwhile.
      if (item.dataset.view === 'ssh') void refreshHosts();
      if (item.dataset.view === 'db') void refreshDbs();
      if (item.dataset.view === 'devices') void refreshDevices();
    });
  }
  addEventListener('focus', () => void refreshHosts());
  // SSH does not need rclone, so it is set up before the startup check below.
  initHosts();
  void refreshHosts();
  initDbs();
  void refreshDbs();
  // Neither do paired devices. Who is connected changes by itself, also while a code is shown.
  initDevices(() => showView('devices'));
  void refreshDevices();
  setInterval(() => {
    const shown = !document.querySelector<HTMLElement>('[data-panel="devices"]')!.hidden;
    if (shown && document.visibilityState === 'visible') void refreshDevices();
  }, REFRESH_MS);

  document.querySelector<HTMLAnchorElement>('#credit')!.addEventListener('click', (event) => {
    event.preventDefault();
    api.openWebsite().catch((err) => showError(asAppError(err)));
  });

  // Back from a terminal, file or database page: whatever it left open ends here.
  if (mobile) {
    void api.termCloseAll().catch(() => {});
    if (location.hash) showView(location.hash.slice(1));
    closeDialogsOnBack();
  }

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
        ? t('startup.winfsp')
        : t('startup.fuse'),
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
    const terminals = info.sshSessions > 0 || info.transfers > 0 || info.dbChanges > 0 || info.dbBusy > 0;
    const text = terminals
        ? [
            info.sshSessions > 0 ? t('quit.sessions', { count: info.sshSessions }) : '',
            info.transfers > 0 ? t('quit.transfers', { count: info.transfers }) : '',
            info.dbChanges > 0 ? t('quit.dbChanges', { count: info.dbChanges }) : '',
            info.dbBusy > 0 ? t('quit.dbBusy', { count: info.dbBusy }) : '',
          ]
            .filter(Boolean)
            .join(' ')
        : info.pendingUploads > 0
          ? t('quit.uploads', { count: info.pendingUploads })
          : t('quit.inUse');
    if (!(await ask({ title: t('quit.title'), text, confirm: t('quit.confirm'), danger: true }))) return;
    // Past the terminals and transfers (closed together), the drives still get their own checks.
    if (terminals) {
      await api.termCloseAll();
      await api.quitApp(false);
    } else {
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
