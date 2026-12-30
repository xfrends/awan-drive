/** Paired devices: this computer for others to reach, and the computers this device can reach. */
import { api, asAppError, type Computer, type PairedDevice, type RemoteHost, type Shared } from './api.ts';
import { ask } from './confirm.ts';
import { refreshDbs } from './dbs.ts';
import { refresh, showBanner, showError } from './drives.ts';
import { refreshHosts } from './hosts.ts';
import { t } from './i18n.ts';
import { messageOf } from './messages.ts';
import { mobile } from './mobile.ts';

const $ = <T extends HTMLElement>(id: string) => document.querySelector<T>(`#${id}`)!;

const hostState = $('rh-state');
const hostBadge = $('rh-badge');
const setupButton = $<HTMLButtonElement>('rh-setup');
const pairButton = $<HTMLButtonElement>('rh-pair');
const offButton = $<HTMLButtonElement>('rh-off');
const deviceList = $<HTMLUListElement>('rh-devices');
const computerList = $<HTMLUListElement>('computer-list');
const empty = $('computers-empty');

const setup = $<HTMLDialogElement>('remote-dialog');
const serverInput = $<HTMLInputElement>('rd-server');
const keyInput = $<HTMLInputElement>('rd-key');
const nameInput = $<HTMLInputElement>('rd-name');
const portsInput = $<HTMLInputElement>('rd-ports');
const setupStatus = $('rd-status');
const setupSave = $<HTMLButtonElement>('rd-save');

const codeDialog = $<HTMLDialogElement>('code-dialog');
const codeImage = $<HTMLImageElement>('cd-qr');
const codeText = $<HTMLTextAreaElement>('cd-code');

const pairDialog = $<HTMLDialogElement>('pair-dialog');
const pairInput = $<HTMLTextAreaElement>('pd-code');
const pairStatus = $('pd-status');
const pairSave = $<HTMLButtonElement>('pd-save');

const shareDialog = $<HTMLDialogElement>('share-dialog');
const shareTitle = $('sd-title');
const shareList = $('sd-list');
const shareStatus = $('sd-status');
const shareSave = $<HTMLButtonElement>('sd-save');

const webDialog = $<HTMLDialogElement>('web-dialog');
const webPorts = $('wd-ports');
const webStatus = $('wd-status');
const webComputer = $('wd-computer');

/** A monitor. Fixed markup, so innerHTML is safe here. */
const COMPUTER_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
  '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M12 16v4M8 20h8"/></svg>';
const DEVICE_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
  '<rect x="7" y="3" width="10" height="18" rx="2"/><path d="M11 18h2"/></svg>';

const SVG = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">';
const WEB_ICON = `${SVG}<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3z"/></svg>`;
const OPEN_ICON = `${SVG}<path d="M14 5h5v5M19 5l-8 8M17 14v4a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1h4"/></svg>`;

/** What only the Android app has (MainActivity.kt). */
const android = (window as { AwanRemote?: { takeCode(): string | null; scan(): void; keepRunning(): void } }).AwanRemote;

let host: RemoteHost | null = null;
/** The keys that were paired when the code was shown: another one means the code was used. */
let pairedBefore: string[] | null = null;
/** The device the share dialog is about. */
let sharingWith: PairedDevice | null = null;
/** What each computer wants to share with this device, and when to ask it again. */
const offered = new Map<string, { names: string[]; next: number }>();

function show(status: HTMLElement, text: string): void {
  status.textContent = text;
  status.hidden = !text;
}

function explain(err: unknown): string {
  const error = asAppError(err);
  return error.detail ? `${messageOf(error)} (${error.detail})` : messageOf(error);
}

function button(label: string, className: string, action: () => void): HTMLButtonElement {
  const el = document.createElement('button');
  el.type = 'button';
  el.className = className;
  el.textContent = label;
  el.addEventListener('click', action);
  return el;
}

function row(icon: string, name: string, connected: boolean, buttons: HTMLButtonElement[]): HTMLLIElement {
  const item = document.createElement('li');
  item.className = 'drive';
  const image = document.createElement('span');
  image.className = 'drive-icon';
  image.innerHTML = icon;
  const body = document.createElement('div');
  body.className = 'drive-body';
  const head = document.createElement('div');
  head.className = 'drive-head';
  const title = document.createElement('strong');
  title.textContent = name; // textContent: other devices choose their names
  head.append(title);
  if (connected) {
    const badge = document.createElement('span');
    badge.className = 'badge ok';
    badge.textContent = t('dev.connected');
    head.append(badge);
  }
  body.append(head);
  const actions = document.createElement('div');
  actions.className = 'drive-actions';
  actions.append(...buttons);
  item.append(image, body, actions);
  return item;
}

function renderHost(): void {
  if (!host) return;
  const { enabled, problem, devices } = host;
  hostBadge.className = `badge ${enabled ? (problem ? 'working' : 'ok') : 'source'}`;
  hostBadge.textContent = t(enabled ? (problem ? 'dev.waiting' : 'dev.on') : 'dev.off');
  const connecting = problem?.code === 'net_connecting';
  hostState.textContent = !enabled ? t('dev.hostOff') : problem && !connecting ? explain(problem) : t('dev.hostOn', { name: host.name });
  setupButton.textContent = t(enabled ? 'dev.settings' : 'dev.turnOn');
  pairButton.hidden = offButton.hidden = !enabled;
  pairButton.disabled = Boolean(problem);
  deviceList.replaceChildren(
    ...devices.map((device) => {
      const item = row(DEVICE_ICON, device.name, device.connected, [
        button(t('dev.share'), 'btn outline', () => void openShare(device)),
        button(t('dev.revoke'), 'btn', () => void revoke(device.key, device.name)),
      ]);
      if (device.sharing) {
        const badge = document.createElement('span');
        badge.className = 'badge working';
        badge.textContent = t('dev.sharing');
        item.querySelector('.drive-head')!.append(badge);
      }
      return item;
    }),
  );
}

function renderComputers(computers: Computer[]): void {
  empty.hidden = computers.length > 0;
  computerList.replaceChildren(
    ...computers.map((computer) =>
      row(COMPUTER_ICON, computer.name, computer.connected, [
        ...(offered.get(computer.id)?.names.length
          ? [button(t('dev.saveShared', { count: offered.get(computer.id)!.names.length }), 'btn primary', () => void saveShared(computer))]
          : []),
        button(t('hosts.connect'), 'btn outline', () => void attempt(api.openTerminal(`r:${computer.id}`))),
        button(t('hosts.files'), 'btn', () => void attempt(api.openFiles(`r:${computer.id}`))),
        button(t('dev.web'), 'btn', () => void chooseWeb(computer)),
        button(t('hosts.remove'), 'btn', () => void forget(computer)),
      ]),
    ),
  );
}

async function attempt(work: Promise<unknown>): Promise<void> {
  try {
    await work;
    showBanner('');
  } catch (err) {
    showError(asAppError(err));
  }
}

export async function refreshDevices(): Promise<void> {
  try {
    if (!mobile) {
      host = await api.remoteHost();
      renderHost();
      const before = pairedBefore;
      if (before && codeDialog.open && host.devices.some((device) => !before.includes(device.key))) {
        codeDialog.close();
        showBanner(t('dev.paired', { name: host.devices.at(-1)!.name }));
      }
    }
    const computers = await api.remoteComputers();
    renderComputers(computers);
    for (const computer of computers) void lookForShared(computer.id);
  } catch (err) {
    showError(asAppError(err));
  }
}

// ---------- This computer ----------

function openSetup(): void {
  if (!host) return;
  serverInput.value = host.server;
  keyInput.value = '';
  keyInput.placeholder = host.server ? t('hd.keepSecret') : '';
  nameInput.value = host.name;
  portsInput.value = host.webPorts.join(', ');
  $<HTMLDetailsElement>('rd-own').open = host.server !== '';
  show(setupStatus, '');
  setup.showModal();
  nameInput.focus();
}

async function saveSetup(): Promise<void> {
  const ports = portsInput.value.split(/[\s,;]+/).filter(Boolean).map(Number);
  // 1, 2 and 22 are taken inside the tunnel.
  if (ports.some((port) => !Number.isInteger(port) || port < 3 || port > 65535 || port === 22)) return show(setupStatus, t('dev.badPorts'));
  const moved = host!.devices.length > 0 && (keyInput.value !== '' || serverInput.value.trim().replace(/\/+$/, '') !== host!.server);
  if (moved && !(await ask({ title: t('dev.movedTitle'), text: t('dev.movedText'), confirm: t('dev.movedConfirm'), danger: true }))) return;
  setupSave.disabled = true;
  try {
    await api.remoteEnable({ name: nameInput.value.trim(), server: serverInput.value.trim(), serverKey: keyInput.value || null, webPorts: ports });
    setup.close();
    await refreshDevices();
    if (host!.devices.length === 0) await showFirstCode();
  } catch (err) {
    show(setupStatus, explain(err));
  } finally {
    setupSave.disabled = false;
  }
}

/** Turned on for the first time: the code is what comes next, as soon as the relays are connected. */
async function showFirstCode(): Promise<void> {
  for (let tries = 0; tries < 30 && host?.enabled && host.problem?.code === 'net_connecting'; tries++) {
    await new Promise((done) => setTimeout(done, 500));
    await refreshDevices();
  }
  if (host?.enabled && !host.problem && !document.querySelector('dialog[open]')) await showCode();
}

async function showCode(): Promise<void> {
  try {
    const { code, svg } = await api.remoteInvite();
    codeImage.src = `data:image/svg+xml,${encodeURIComponent(svg)}`;
    codeText.value = code;
    pairedBefore = host!.devices.map((device) => device.key);
    codeDialog.showModal();
  } catch (err) {
    showError(asAppError(err));
  }
}

async function turnOff(): Promise<void> {
  if (!(await ask({ title: t('dev.offTitle'), text: t('dev.offText'), confirm: t('dev.turnOff'), danger: true }))) return;
  await attempt(api.remoteDisable());
  await refreshDevices();
}

async function revoke(key: string, name: string): Promise<void> {
  if (!(await ask({ title: t('dev.revokeTitle', { name }), text: t('dev.revokeText'), confirm: t('dev.revoke'), danger: true }))) return;
  await attempt(api.remoteRevoke(key));
  await refreshDevices();
}

async function openShare(device: PairedDevice): Promise<void> {
  try {
    const [hosts, databases, drives] = await Promise.all([api.listHosts(), api.dbList(), api.listDrives().catch(() => [])]);
    const groups: [string, string, { id: string; name: string; at: string }[]][] = [
      // Paired computers are paired with by each device itself.
      ['hosts', t('nav.ssh'), hosts.filter((host) => !host.id.startsWith('r:')).map((host) => ({ id: host.id, name: host.name, at: `${host.username}@${host.host}` }))],
      // A SQLite file stays on this computer.
      ['databases', t('nav.db'), databases.filter((db) => db.engine !== 'sqlite').map((db) => ({ id: db.id, name: db.name, at: `${db.username}@${db.host}` }))],
      ['buckets', t('nav.drives'), drives.map((drive) => ({ id: drive.id, name: drive.name, at: drive.bucket }))],
    ];
    sharingWith = device;
    shareTitle.textContent = t('sd.title', { name: device.name });
    shareList.replaceChildren(
      ...groups.flatMap(([kind, title, items]) => {
        if (items.length === 0) return [];
        const heading = document.createElement('h3');
        heading.textContent = title;
        return [
          heading,
          ...items.map((item) => {
            const label = document.createElement('label');
            label.className = 'check';
            const box = document.createElement('input');
            box.type = 'checkbox';
            box.name = kind;
            box.value = item.id;
            const text = document.createElement('span');
            const at = document.createElement('small');
            at.textContent = ` ${item.at}`;
            text.append(item.name, at);
            label.append(box, text);
            return label;
          }),
        ];
      }),
    );
    const none = shareList.childElementCount === 0;
    shareSave.disabled = none;
    show(shareStatus, none ? t('sd.none') : '');
    shareDialog.showModal();
  } catch (err) {
    showError(asAppError(err));
  }
}

/** "2 left out: A (why), B (why)", or nothing. */
function leftOut({ skipped }: Shared): string {
  return skipped.length ? ` ${t('sd.skipped')} ${skipped.map(({ name, error }) => `${name} (${messageOf(error)})`).join(', ')}` : '';
}

async function share(): Promise<void> {
  const picked = (kind: string) => [...shareList.querySelectorAll<HTMLInputElement>(`input[name="${kind}"]:checked`)].map((box) => box.value);
  const selection = { hosts: picked('hosts'), databases: picked('databases'), buckets: picked('buckets') };
  if (!Object.values(selection).some((ids) => ids.length)) return show(shareStatus, t('sd.pick'));
  shareSave.disabled = true;
  try {
    const result = await api.remoteShare(sharingWith!.key, selection);
    if (result.count === 0) return show(shareStatus, leftOut(result).trim());
    shareDialog.close();
    showBanner(t('sd.ready', { count: result.count, name: sharingWith!.name }) + leftOut(result));
    await refreshDevices();
  } catch (err) {
    show(shareStatus, explain(err));
  } finally {
    shareSave.disabled = false;
  }
}

// ---------- Other computers ----------

/** Ask a computer, which connects to it. One that is off is not asked again right away. */
async function lookForShared(id: string): Promise<void> {
  if (Date.now() < (offered.get(id)?.next ?? 0)) return;
  if (document.querySelector<HTMLElement>('[data-panel="devices"]')!.hidden || document.visibilityState !== 'visible') return;
  offered.set(id, { names: offered.get(id)?.names ?? [], next: Infinity });
  try {
    const waiting = await api.remoteShared(id);
    offered.set(id, { names: waiting?.names ?? [], next: Date.now() + 5_000 });
  } catch {
    offered.set(id, { names: [], next: Date.now() + 60_000 });
  }
}

async function saveShared(computer: Computer): Promise<void> {
  const names = offered.get(computer.id)?.names ?? [];
  const text = t('dev.saveSharedText', { names: names.join(', ') });
  if (!(await ask({ title: t('dev.saveSharedTitle', { name: computer.name }), text, confirm: t('dev.saveSharedConfirm') }))) return;
  try {
    const result = await api.remoteSaveShared(computer.id);
    showBanner(t('dev.savedShared', { count: result.count }) + leftOut(result));
  } catch (err) {
    showError(asAppError(err));
  }
  offered.delete(computer.id);
  await Promise.all([refreshHosts(), refreshDbs(), refresh(), refreshDevices()]);
}

function openPair(code = ''): void {
  pairInput.value = code;
  show(pairStatus, '');
  if (!pairDialog.open) pairDialog.showModal();
  pairInput.focus();
}

async function pair(): Promise<void> {
  if (!pairInput.value.trim()) return show(pairStatus, t('dev.needCode'));
  pairSave.disabled = true;
  show(pairStatus, t('dev.pairing'));
  pairStatus.classList.remove('error');
  try {
    const computer = await api.remotePair(pairInput.value);
    pairDialog.close();
    showBanner(t('dev.paired', { name: computer.name }));
    await refreshDevices();
  } catch (err) {
    pairStatus.classList.add('error');
    show(pairStatus, explain(err));
  } finally {
    pairSave.disabled = false;
  }
}

async function chooseWeb(computer: Computer): Promise<void> {
  webPorts.replaceChildren();
  webComputer.textContent = computer.name;
  webStatus.classList.remove('error');
  show(webStatus, t('dev.asking', { name: computer.name }));
  webDialog.showModal();
  const failed = (err: unknown) => {
    webStatus.classList.add('error');
    show(webStatus, explain(err));
  };
  try {
    const ports = await api.remoteWebPorts(computer.id);
    show(webStatus, ports.length ? '' : t('dev.noPorts', { name: computer.name }));
    const open = async (port: number) => {
      const rows = [...webPorts.querySelectorAll('button')];
      rows.forEach((row) => (row.disabled = true));
      webStatus.classList.remove('error');
      show(webStatus, t('dev.opening', { port }));
      try {
        android?.keepRunning();
        await api.remoteOpenWeb(computer.id, port);
        webDialog.close();
      } catch (err) {
        failed(err);
      } finally {
        rows.forEach((row) => (row.disabled = false));
      }
    };
    webPorts.replaceChildren(
      ...ports.map((port) => {
        const row = button('', 'port', () => void open(port));
        row.innerHTML = `${WEB_ICON}<span><strong></strong><small></small></span>${OPEN_ICON}`;
        row.querySelector('strong')!.textContent = t('dev.port', { port });
        row.querySelector('small')!.textContent = t('dev.inBrowser');
        return row;
      }),
    );
  } catch (err) {
    failed(err);
  }
}

async function forget(computer: Computer): Promise<void> {
  if (!(await ask({ title: t('dev.forgetTitle', { name: computer.name }), text: t('dev.forgetText'), confirm: t('hosts.removeConfirm'), danger: true }))) return;
  await attempt(api.remoteForget(computer.id));
  await refreshDevices();
}

/** `showView` brings the section to the front, for a code that came from the camera. */
export function initDevices(showView: () => void): void {
  setupButton.addEventListener('click', openSetup);
  pairButton.addEventListener('click', () => void showCode());
  offButton.addEventListener('click', () => void turnOff());
  $('rd-deploy').addEventListener('click', () => void api.openServerSetup().catch((err) => show(setupStatus, explain(err))));
  $('rd-cancel').addEventListener('click', () => setup.close());
  setup.querySelector('form')!.addEventListener('submit', (event) => {
    event.preventDefault();
    void saveSetup();
  });

  codeText.addEventListener('focus', () => codeText.select());
  $('cd-close').addEventListener('click', () => codeDialog.close());
  codeDialog.addEventListener('close', () => {
    pairedBefore = null;
    codeImage.removeAttribute('src');
    codeText.value = '';
    // Closed without being used: nobody can use it later either.
    void api.remoteCancelInvite().catch(() => {});
  });

  const scan = $('scan-code');
  scan.hidden = !android;
  scan.addEventListener('click', () => android?.scan());
  // Scanned from this page: that was the decision to pair.
  window.addEventListener('awan-scanned', (event) => {
    if (pairSave.disabled) return;
    openPair((event as CustomEvent<string>).detail);
    pairInput.blur();
    void pair();
  });
  $('add-computer').addEventListener('click', () => openPair());
  $('pd-cancel').addEventListener('click', () => pairDialog.close());
  pairDialog.querySelector('form')!.addEventListener('submit', (event) => {
    event.preventDefault();
    void pair();
  });
  $('sd-cancel').addEventListener('click', () => shareDialog.close());
  shareDialog.querySelector('form')!.addEventListener('submit', (event) => {
    event.preventDefault();
    void share();
  });
  $('wd-close').addEventListener('click', () => webDialog.close());
  // Beside the sheet: the form fills the dialog, so only the backdrop is the dialog itself.
  webDialog.addEventListener('click', (event) => {
    if (event.target === webDialog) webDialog.close();
  });

  const fromCamera = () => {
    const code = document.visibilityState === 'visible' ? android?.takeCode() : null;
    if (!code) return;
    showView();
    openPair(code);
  };
  fromCamera();
  document.addEventListener('visibilitychange', fromCamera);
}
