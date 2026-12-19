/** The SSH host list and the dialog that adds or changes a host. */
import { open as pickFile, save as pickSaveFile } from '@tauri-apps/plugin-dialog';
import { api, asAppError, type SshAuth, type SshHost } from './api.ts';
import { ask } from './confirm.ts';
import { showBanner, showError } from './drives.ts';
import { t } from './i18n.ts';
import { messageOf } from './messages.ts';

const list = document.querySelector<HTMLUListElement>('#host-list')!;
const empty = document.querySelector<HTMLElement>('#hosts-empty')!;
const noMatch = document.querySelector<HTMLElement>('#hosts-nomatch')!;
const search = document.querySelector<HTMLInputElement>('#host-search')!;

const dialog = document.querySelector<HTMLDialogElement>('#host-dialog')!;
const title = document.querySelector<HTMLElement>('#hd-title')!;
const nameInput = document.querySelector<HTMLInputElement>('#hd-name')!;
const hostInput = document.querySelector<HTMLInputElement>('#hd-host')!;
const portInput = document.querySelector<HTMLInputElement>('#hd-port')!;
const userInput = document.querySelector<HTMLInputElement>('#hd-user')!;
const methodInputs = [...document.querySelectorAll<HTMLInputElement>('input[name="hd-method"]')];
const keyField = document.querySelector<HTMLElement>('#hd-key-field')!;
const keyInput = document.querySelector<HTMLInputElement>('#hd-key')!;
const secretLabel = document.querySelector<HTMLElement>('#hd-secret-label')!;
const secretInput = document.querySelector<HTMLInputElement>('#hd-secret')!;
const secretHint = document.querySelector<HTMLElement>('#hd-secret-hint')!;
const status = document.querySelector<HTMLElement>('#hd-status')!;
const nameLabel = document.querySelector<HTMLElement>('#hd-name-label')!;
const nameHint = document.querySelector<HTMLElement>('#hd-name-hint')!;
const sshConfigInput = document.querySelector<HTMLInputElement>('#hd-sshconfig')!;
const saveButton = document.querySelector<HTMLButtonElement>('#hd-save')!;

/** A screen with a prompt. Fixed markup, so innerHTML is safe here. */
const HOST_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
  '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m7 10 3 2-3 2"/><path d="M12 15h5"/></svg>';

let hosts: SshHost[] = [];
/** The host being changed, or null while adding one. */
let editing: SshHost | null = null;

function method(): SshAuth['method'] {
  return methodInputs.find((input) => input.checked)?.value === 'key' ? 'key' : 'password';
}

/** Labels of the secret field follow the login method, and say what leaving it empty does. */
function syncMethod(): void {
  const key = method() === 'key';
  keyField.hidden = !key;
  const sameMethod = editing !== null && editing.auth.method === method();
  secretLabel.textContent = key ? t('hd.passphrase') : t('hd.password');
  secretInput.placeholder = sameMethod ? t('hd.keepSecret') : '';
  secretHint.textContent = key ? t('hd.passphraseHint') : t('hd.passwordHint');
}

/** In ~/.ssh/config the name is the alias after `Host`; in the app it is any label. */
function syncSource(): void {
  const inConfig = sshConfigInput.checked;
  nameLabel.textContent = inConfig ? t('hd.alias') : t('hd.name');
  nameInput.placeholder = inConfig ? t('hd.aliasPlaceholder') : t('hd.namePlaceholder');
  nameHint.hidden = !inConfig;
}

function showStatus(text: string): void {
  status.textContent = text;
  status.hidden = !text;
}

function openDialog(host?: SshHost): void {
  editing = host ?? null;
  title.textContent = host ? t('hd.edit', { name: host.name }) : t('hd.add');
  nameInput.value = host?.name ?? '';
  hostInput.value = host?.host ?? '';
  portInput.value = String(host?.port ?? 22);
  userInput.value = host?.username ?? '';
  const auth = host?.auth ?? { method: 'password' };
  for (const input of methodInputs) input.checked = input.value === auth.method;
  keyInput.value = auth.method === 'key' ? auth.keyPath : '';
  secretInput.value = '';
  sshConfigInput.checked = (host?.source ?? 'sshConfig') === 'sshConfig';
  showStatus('');
  syncMethod();
  syncSource();
  dialog.showModal();
  nameInput.focus();
}

/** Check what can be checked here; the core checks everything again. */
function formProblem(): string | null {
  const port = Number(portInput.value);
  if (!nameInput.value.trim()) return sshConfigInput.checked ? t('hd.needAlias') : t('hd.needName');
  if (sshConfigInput.checked && /[\s*?!#"=]/.test(nameInput.value.trim())) return t('hd.badAlias');
  if (!hostInput.value.trim() || /\s/.test(hostInput.value.trim())) return t('hd.badHost');
  if (!Number.isInteger(port) || port < 1 || port > 65535) return t('hd.badPort');
  if (!userInput.value.trim()) return t('hd.needUser');
  if (method() === 'key' && !keyInput.value.trim()) return t('hd.needKey');
  const needsPassword = method() === 'password' && (editing === null || editing.auth.method !== 'password');
  if (needsPassword && !secretInput.value) return t('hd.needPassword');
  return null;
}

async function save(): Promise<void> {
  const problem = formProblem();
  if (problem) return showStatus(problem);
  const key = method() === 'key';
  const sameMethod = editing !== null && editing.auth.method === method();
  // Left empty while editing with the same method: keep the saved secret. A new key host
  // without a passphrase sends '' so nothing stale stays behind.
  const secret = secretInput.value ? secretInput.value : sameMethod ? null : key ? '' : null;
  saveButton.disabled = true;
  try {
    await api.saveHost({
      id: editing?.id ?? null,
      name: nameInput.value.trim(),
      host: hostInput.value.trim(),
      port: Number(portInput.value),
      username: userInput.value.trim(),
      auth: key ? { method: 'key', keyPath: keyInput.value.trim() } : { method: 'password' },
      source: sshConfigInput.checked ? 'sshConfig' : 'app',
      secret,
    });
    dialog.close();
    await refreshHosts();
  } catch (err) {
    const error = asAppError(err);
    showStatus(`${messageOf(error)} (${error.detail})`);
  } finally {
    saveButton.disabled = false;
  }
}

async function pickKey(): Promise<void> {
  try {
    const path = await pickFile({ title: t('hd.pickKeyTitle'), multiple: false, directory: false });
    if (typeof path === 'string') keyInput.value = path;
  } catch (err) {
    showStatus(t('hd.pickFailed', { detail: asAppError(err).detail }));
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

/** Every word of the query must appear in the host's name, address, user or port. */
function matches(host: SshHost, words: string[]): boolean {
  const text = `${host.name} ${host.username}@${host.host}:${host.port}`.toLowerCase();
  return words.every((word) => text.includes(word));
}

function render(): void {
  const query = search.value.trim();
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const shown = words.length ? hosts.filter((host) => matches(host, words)) : hosts;
  empty.hidden = hosts.length > 0;
  search.hidden = hosts.length === 0 && !query;
  noMatch.hidden = hosts.length === 0 || shown.length > 0;
  if (!noMatch.hidden) noMatch.textContent = t('ssh.noMatch', { query });
  list.replaceChildren(
    ...shown.map((host) => {
      const item = document.createElement('li');
      item.className = 'drive';

      const icon = document.createElement('span');
      icon.className = 'drive-icon';
      icon.innerHTML = HOST_ICON;

      const body = document.createElement('div');
      body.className = 'drive-body';
      const head = document.createElement('div');
      head.className = 'drive-head';
      const name = document.createElement('strong');
      name.textContent = host.name; // textContent everywhere: names come from the user
      const source = document.createElement('span');
      source.className = 'badge source';
      source.textContent =
        host.source === 'sshConfig' ? t(host.readOnly ? 'hosts.sourceReadOnly' : 'hosts.sourceConfig') : t('hosts.sourceApp');
      head.append(name, source);
      const meta = document.createElement('div');
      meta.className = 'drive-meta';
      const target = document.createElement('span');
      target.className = 'path';
      target.textContent = `${host.username}@${host.host}${host.port === 22 ? '' : `:${host.port}`}`;
      const login = document.createElement('span');
      login.textContent = host.auth.method === 'key' ? t('hosts.loginKey') : t('hosts.loginPassword');
      meta.append(target, login);
      body.append(head, meta);

      const actions = document.createElement('div');
      actions.className = 'drive-actions';
      actions.append(button(t('hosts.connect'), 'btn outline', () => void connect(host)));
      if (!host.readOnly) {
        actions.append(button(t('hosts.edit'), 'btn', () => openDialog(host)), button(t('hosts.remove'), 'btn', () => void remove(host)));
      }
      item.append(icon, body, actions);
      return item;
    }),
  );
}

export async function refreshHosts(): Promise<void> {
  try {
    hosts = await api.listHosts();
    render();
  } catch (err) {
    showError(asAppError(err));
  }
}

async function connect(host: SshHost): Promise<void> {
  try {
    await api.openTerminal(host.id);
    showBanner('');
  } catch (err) {
    showError(asAppError(err));
  }
}

async function remove(host: SshHost): Promise<void> {
  const where = host.source === 'sshConfig' ? t('hosts.whereConfig', { name: host.name }) : t('hosts.whereApp');
  const sure = await ask({
    title: t('hosts.removeTitle', { name: host.name }),
    text: t(host.auth.method === 'key' ? 'hosts.removeKey' : 'hosts.removePassword', { where }),
    confirm: t('hosts.removeConfirm'),
    danger: true,
  });
  if (!sure) return;
  try {
    await api.deleteHost(host.id);
  } catch (err) {
    showError(asAppError(err));
  }
  await refreshHosts();
}

async function importHosts(): Promise<void> {
  let path: string | null;
  try {
    const picked = await pickFile({ title: t('hosts.importTitle'), multiple: false, directory: false });
    path = typeof picked === 'string' ? picked : null;
  } catch (err) {
    return showError(asAppError(err));
  }
  if (!path) return;
  try {
    const summary = await api.importSshConfig(path);
    const added = summary.added.length
      ? t('hosts.imported', { count: summary.added.length, names: summary.added.join(', ') })
      : t('hosts.importedNone');
    const skipped = summary.skipped.length ? t('hosts.skipped', { names: summary.skipped.join(', ') }) : '';
    showBanner(added + skipped);
  } catch (err) {
    showError(asAppError(err));
  }
  await refreshHosts();
}

async function exportHosts(): Promise<void> {
  let path: string | null;
  try {
    path = await pickSaveFile({ title: t('hosts.exportTitle'), defaultPath: 'ssh_config' });
  } catch (err) {
    return showError(asAppError(err));
  }
  if (!path) return;
  try {
    const count = await api.exportSshConfig(path);
    showBanner(t('hosts.exported', { count, path }));
  } catch (err) {
    showError(asAppError(err));
  }
}

export function initHosts(): void {
  search.addEventListener('input', render);
  search.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || !search.value) return;
    search.value = '';
    render();
  });
  // Ctrl/Cmd+F jumps to the search while the SSH panel is open.
  addEventListener('keydown', (event) => {
    if (event.key.toLowerCase() !== 'f' || !(event.ctrlKey || event.metaKey) || dialog.open) return;
    if (search.hidden || search.closest<HTMLElement>('.panel')!.hidden) return;
    event.preventDefault();
    search.focus();
    search.select();
  });
  sshConfigInput.addEventListener('change', syncSource);
  document.querySelector<HTMLButtonElement>('#import-hosts')!.addEventListener('click', () => void importHosts());
  document.querySelector<HTMLButtonElement>('#export-hosts')!.addEventListener('click', () => void exportHosts());
  document.querySelector<HTMLButtonElement>('#open-local')!.addEventListener('click', () => {
    api.openTerminal(null).catch((err) => showError(asAppError(err)));
  });
  document.querySelector<HTMLButtonElement>('#add-host')!.addEventListener('click', () => openDialog());
  for (const input of methodInputs) input.addEventListener('change', syncMethod);
  document.querySelector<HTMLButtonElement>('#hd-key-pick')!.addEventListener('click', () => void pickKey());
  document.querySelector<HTMLButtonElement>('#hd-cancel')!.addEventListener('click', () => dialog.close());
  // "Simpan" and Enter in a field save; the dialog closes only once the host is saved.
  dialog.querySelector('form')!.addEventListener('submit', (event) => {
    event.preventDefault();
    void save();
  });
}
