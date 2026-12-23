/** The database connection list and the dialog that adds or changes a connection. */
import { open as pickFile, save as pickSaveFile } from '@tauri-apps/plugin-dialog';
import {
  api,
  asAppError,
  DB_PORTS,
  ENGINE_NAMES,
  type DbConnection,
  type DbConnectionInput,
  type DbTls,
  type Engine,
  type SshHost,
} from './api.ts';
import { ask } from './confirm.ts';
import { showBanner, showError } from './drives.ts';
import { t } from './i18n.ts';
import { messageOf } from './messages.ts';

const list = document.querySelector<HTMLUListElement>('#db-list')!;
const empty = document.querySelector<HTMLElement>('#dbs-empty')!;
const noMatch = document.querySelector<HTMLElement>('#dbs-nomatch')!;
const search = document.querySelector<HTMLInputElement>('#db-search')!;

const dialog = document.querySelector<HTMLDialogElement>('#db-dialog')!;
const title = document.querySelector<HTMLElement>('#dd-title')!;
const engineInputs = [...document.querySelectorAll<HTMLInputElement>('input[name="dd-engine"]')];
const nameInput = document.querySelector<HTMLInputElement>('#dd-name')!;
const fileField = document.querySelector<HTMLElement>('#dd-file-field')!;
const pathInput = document.querySelector<HTMLInputElement>('#dd-path')!;
const serverFields = document.querySelector<HTMLElement>('#dd-server-fields')!;
const hostInput = document.querySelector<HTMLInputElement>('#dd-host')!;
const portInput = document.querySelector<HTMLInputElement>('#dd-port')!;
const userInput = document.querySelector<HTMLInputElement>('#dd-user')!;
const secretInput = document.querySelector<HTMLInputElement>('#dd-secret')!;
const databaseInput = document.querySelector<HTMLInputElement>('#dd-database')!;
const sshSelect = document.querySelector<HTMLSelectElement>('#dd-ssh')!;
const tlsSelect = document.querySelector<HTMLSelectElement>('#dd-tls')!;
const status = document.querySelector<HTMLElement>('#dd-status')!;
const testButton = document.querySelector<HTMLButtonElement>('#dd-test')!;
const saveButton = document.querySelector<HTMLButtonElement>('#dd-save')!;

/** A cylinder: the usual sign for a database. Fixed markup, so innerHTML is safe here. */
const DB_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
  '<ellipse cx="12" cy="5.5" rx="7" ry="2.5"/><path d="M5 5.5v13c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5v-13"/><path d="M5 12c0 1.4 3.1 2.5 7 2.5s7-1.1 7-2.5"/></svg>';

let connections: DbConnection[] = [];
let sshHosts: SshHost[] = [];
/** The connection being changed, or null while adding one. */
let editing: DbConnection | null = null;
let shownEngine: Engine = 'mysql';

function engine(): Engine {
  return (engineInputs.find((input) => input.checked)?.value as Engine | undefined) ?? 'mysql';
}

/** SQLite takes a file; the servers take an address. The port follows the engine unless typed. */
function syncEngine(previous?: Engine): void {
  const sqlite = engine() === 'sqlite';
  fileField.hidden = !sqlite;
  serverFields.hidden = sqlite;
  if (previous && previous !== 'sqlite' && Number(portInput.value) === DB_PORTS[previous]) portInput.value = String(DB_PORTS[engine()]);
  if (previous === 'sqlite' && !sqlite) portInput.value = String(DB_PORTS[engine()]);
  shownEngine = engine();
}

function showStatus(text: string, kind: 'error' | 'ok' | '' = 'error'): void {
  status.textContent = text;
  status.className = `status ${kind}`;
  status.hidden = !text;
}

function fillSshHosts(selected: string | null): void {
  const options = [new Option(t('dd.sshNone'), '')];
  for (const host of sshHosts.filter((host) => host.protocol === 'ssh')) {
    options.push(new Option(`${host.name} (${host.username}@${host.host})`, host.id));
  }
  sshSelect.replaceChildren(...options);
  sshSelect.value = selected && sshHosts.some((host) => host.id === selected) ? selected : '';
}

async function openDialog(connection?: DbConnection): Promise<void> {
  editing = connection ?? null;
  title.textContent = connection ? t('dd.edit', { name: connection.name }) : t('dd.add');
  const kind = connection?.engine ?? 'mysql';
  for (const input of engineInputs) input.checked = input.value === kind;
  nameInput.value = connection?.name ?? '';
  pathInput.value = connection?.path ?? '';
  hostInput.value = connection?.host || '127.0.0.1';
  portInput.value = String(connection?.port || DB_PORTS[kind === 'sqlite' ? 'mysql' : kind]);
  userInput.value = connection?.username ?? '';
  databaseInput.value = connection?.database ?? '';
  secretInput.value = '';
  secretInput.placeholder = connection ? t('hd.keepSecret') : '';
  tlsSelect.value = connection?.tls ?? 'prefer';
  sshHosts = await api.listHosts().catch(() => []);
  fillSshHosts(connection?.sshHostId ?? null);
  showStatus('');
  syncEngine();
  dialog.showModal();
  nameInput.focus();
}

/** Check what can be checked here; the core checks everything again. */
function formProblem(): string | null {
  if (!nameInput.value.trim()) return t('dd.needName');
  if (engine() === 'sqlite') return pathInput.value.trim() ? null : t('dd.needFile');
  const port = Number(portInput.value);
  if (!hostInput.value.trim() || /\s/.test(hostInput.value.trim())) return t('hd.badHost');
  if (!Number.isInteger(port) || port < 1 || port > 65535) return t('hd.badPort');
  if (!userInput.value.trim()) return t('hd.needUser');
  return null;
}

function input(): DbConnectionInput {
  return {
    id: editing?.id ?? null,
    name: nameInput.value.trim(),
    engine: engine(),
    host: hostInput.value.trim(),
    port: Number(portInput.value),
    username: userInput.value.trim(),
    database: databaseInput.value.trim(),
    path: pathInput.value.trim(),
    sshHostId: engine() === 'sqlite' ? null : sshSelect.value || null,
    tls: tlsSelect.value as DbTls,
    // Left empty while editing: keep the saved password. A new connection without one has none.
    secret: secretInput.value ? secretInput.value : editing ? null : '',
  };
}

async function save(): Promise<void> {
  const problem = formProblem();
  if (problem) return showStatus(problem);
  saveButton.disabled = true;
  try {
    await api.dbSave(input());
    dialog.close();
    await refreshDbs();
  } catch (err) {
    const error = asAppError(err);
    showStatus(`${messageOf(error)} (${error.detail})`);
  } finally {
    saveButton.disabled = false;
  }
}

/** Connect once with what is typed. An SSH host seen for the first time is asked about first. */
async function test(trustNew = false): Promise<void> {
  const problem = formProblem();
  if (problem) return showStatus(problem);
  testButton.disabled = true;
  showStatus(t('dd.testing'), '');
  try {
    const version = await api.dbTest(input(), trustNew);
    showStatus(t('dd.testOk', { version }), 'ok');
  } catch (err) {
    const error = asAppError(err);
    if (error.code === 'hostkey_unknown' && !trustNew) {
      testButton.disabled = false;
      // The dialog stays open beneath the question.
      const sure = await ask({ title: t('dd.trustTitle'), text: t('dd.trustText', { fingerprint: error.detail }), confirm: t('dd.trust') });
      if (sure) return test(true);
      return showStatus('');
    }
    showStatus(`${messageOf(error)} (${error.detail})`);
  } finally {
    testButton.disabled = false;
  }
}

async function pickDatabaseFile(): Promise<void> {
  try {
    const path = await pickFile({ title: t('dd.pickTitle'), multiple: false, directory: false });
    if (typeof path === 'string') {
      pathInput.value = path;
      if (!nameInput.value.trim()) nameInput.value = path.split(/[\\/]/).pop()!.slice(0, 40);
    }
  } catch (err) {
    showStatus(t('hd.pickFailed', { detail: asAppError(err).detail }));
  }
}

/** Make a new, empty SQLite file and point the connection at it. */
async function createDatabaseFile(): Promise<void> {
  try {
    const path = await pickSaveFile({ title: t('dd.newTitle'), defaultPath: 'data.db' });
    if (!path) return;
    await api.dbCreateFile(path);
    pathInput.value = path;
    if (!nameInput.value.trim()) nameInput.value = path.split(/[\\/]/).pop()!.slice(0, 40);
    showStatus(t('dd.created'), 'ok');
  } catch (err) {
    const error = asAppError(err);
    showStatus(`${messageOf(error)} (${error.detail})`);
  }
}

function button(label: string, className: string, action: () => void): HTMLButtonElement {
  const el = document.createElement('button');
  el.type = 'button';
  el.className = className;
  el.textContent = label;
  el.addEventListener('click', action);
  return el;
}

function where(connection: DbConnection): string {
  if (connection.engine === 'sqlite') return connection.path;
  const port = connection.port === DB_PORTS[connection.engine] ? '' : `:${connection.port}`;
  const database = connection.database ? `/${connection.database}` : '';
  return `${connection.username}@${connection.host}${port}${database}`;
}

function render(): void {
  const query = search.value.trim();
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const text = (c: DbConnection) => `${c.name} ${where(c)} ${ENGINE_NAMES[c.engine]}`.toLowerCase();
  const shown = words.length ? connections.filter((c) => words.every((word) => text(c).includes(word))) : connections;
  empty.hidden = connections.length > 0;
  search.hidden = connections.length === 0 && !query;
  noMatch.hidden = connections.length === 0 || shown.length > 0;
  if (!noMatch.hidden) noMatch.textContent = t('ssh.noMatch', { query });
  list.replaceChildren(
    ...shown.map((connection) => {
      const item = document.createElement('li');
      item.className = 'drive';

      const icon = document.createElement('span');
      icon.className = 'drive-icon';
      icon.innerHTML = DB_ICON;

      const body = document.createElement('div');
      body.className = 'drive-body';
      const head = document.createElement('div');
      head.className = 'drive-head';
      const name = document.createElement('strong');
      name.textContent = connection.name; // textContent everywhere: names come from the user
      const kind = document.createElement('span');
      kind.className = 'badge source';
      kind.textContent = ENGINE_NAMES[connection.engine];
      head.append(name, kind);
      const meta = document.createElement('div');
      meta.className = 'drive-meta';
      const target = document.createElement('span');
      target.className = 'path';
      target.textContent = where(connection);
      meta.append(target);
      if (connection.sshHostId) {
        const via = document.createElement('span');
        const host = sshHosts.find((host) => host.id === connection.sshHostId);
        via.textContent = t('db.via', { host: host?.name ?? connection.sshHostId });
        meta.append(via);
      }
      body.append(head, meta);

      const actions = document.createElement('div');
      actions.className = 'drive-actions';
      actions.append(
        button(t('db.open'), 'btn outline', () => void openWindow(connection)),
        button(t('hosts.edit'), 'btn', () => void openDialog(connection)),
        button(t('hosts.remove'), 'btn', () => void remove(connection)),
      );
      item.append(icon, body, actions);
      item.addEventListener('dblclick', (event) => {
        if (!(event.target as HTMLElement).closest('button')) void openWindow(connection);
      });
      return item;
    }),
  );
}

export async function refreshDbs(): Promise<void> {
  try {
    [connections, sshHosts] = await Promise.all([api.dbList(), api.listHosts().catch(() => sshHosts)]);
    render();
  } catch (err) {
    showError(asAppError(err));
  }
}

async function openWindow(connection: DbConnection): Promise<void> {
  try {
    await api.openDb(connection.id);
    showBanner('');
  } catch (err) {
    showError(asAppError(err));
  }
}

async function remove(connection: DbConnection): Promise<void> {
  const sure = await ask({
    title: t('db.removeTitle', { name: connection.name }),
    text: t('db.removeText'),
    confirm: t('hosts.removeConfirm'),
    danger: true,
  });
  if (!sure) return;
  try {
    await api.dbDelete(connection.id);
  } catch (err) {
    showError(asAppError(err));
  }
  await refreshDbs();
}

export function initDbs(): void {
  search.addEventListener('input', render);
  search.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || !search.value) return;
    search.value = '';
    render();
  });
  addEventListener('keydown', (event) => {
    if (event.key.toLowerCase() !== 'f' || !(event.ctrlKey || event.metaKey) || dialog.open) return;
    if (search.hidden || search.closest<HTMLElement>('.panel')!.hidden) return;
    event.preventDefault();
    search.focus();
    search.select();
  });
  document.querySelector<HTMLButtonElement>('#add-db')!.addEventListener('click', () => void openDialog());
  for (const input of engineInputs) input.addEventListener('change', () => syncEngine(shownEngine));
  document.querySelector<HTMLButtonElement>('#dd-pick')!.addEventListener('click', () => void pickDatabaseFile());
  document.querySelector<HTMLButtonElement>('#dd-new')!.addEventListener('click', () => void createDatabaseFile());
  document.querySelector<HTMLButtonElement>('#dd-cancel')!.addEventListener('click', () => dialog.close());
  testButton.addEventListener('click', () => void test());
  dialog.querySelector('form')!.addEventListener('submit', (event) => {
    event.preventDefault();
    void save();
  });
}
