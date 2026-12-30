/**
 * The terminal window: tabs, each holding one or more panes split like Terminator. A pane runs
 * one session, a shell on this computer or an SSH session to a saved host.
 *
 * A tab's layout is a binary tree: a leaf is a pane, an inner node splits its area in two, side
 * by side (`row`) or one above the other (`column`), at a ratio the divider between them sets.
 *
 * Shortcuts follow Terminator: Ctrl+Shift+O / E split the active pane top-bottom / left-right,
 * Ctrl+Shift+W closes it, Ctrl+Shift+T opens a local tab, Ctrl+Shift+C / V copy and paste,
 * Alt+arrows move between panes, Ctrl+PageUp / PageDown move between tabs, Ctrl + "+" / "-" / 0
 * (or Ctrl + mouse wheel) zoom the text of every pane.
 */
import { getCurrentWindow } from '@tauri-apps/api/window';
import { readText, writeText } from '@tauri-apps/plugin-clipboard-manager';
import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { api, asAppError, onTerminalOpen, type AppError, type SshHost, type TermEvent } from './api.ts';
import { applyI18n, onLangChange, t } from './i18n.ts';
import { messageOf } from './messages.ts';
import { leavePage, mobile, onBack } from './mobile.ts';

const inApp = '__TAURI_INTERNALS__' in window;

type Target = { kind: 'local' } | { kind: 'ssh'; hostId: string };
type Direction = 'row' | 'column';

interface Split {
  dir: Direction;
  first: LayoutNode;
  second: LayoutNode;
  /** Share of the first child, 0..1. */
  ratio: number;
}

type LayoutNode = Pane | Split;

interface Tab {
  root: LayoutNode;
  active: Pane;
  tabEl: HTMLElement;
  labelEl: HTMLElement;
  countEl: HTMLElement;
  kindEl: HTMLElement;
  viewEl: HTMLElement;
}

const tabsEl = document.querySelector<HTMLElement>('#tabs')!;
const viewsEl = document.querySelector<HTMLElement>('#views')!;
const menuEl = document.querySelector<HTMLElement>('#menu')!;

let hosts: SshHost[] = [];
const tabs: Tab[] = [];
let current: Tab | null = null;

// ---------- Text size ----------
// One size for every pane in the window (like Terminator's zoom), remembered across sessions.

const FONT_KEY = 'awan-drive.terminalFontSize';
const FONT_DEFAULT = mobile ? 12 : 14;
const FONT_MIN = 8;
const FONT_MAX = 36;
let fontSize = savedFontSize();

function savedFontSize(): number {
  try {
    const size = Number(localStorage.getItem(FONT_KEY));
    return Number.isInteger(size) && size >= FONT_MIN && size <= FONT_MAX ? size : FONT_DEFAULT;
  } catch {
    return FONT_DEFAULT; // storage can be unavailable; the default still works
  }
}

/** Zoom in (+1), out (-1), or back to the default (0). */
function zoom(step: 1 | -1 | 0): void {
  const next = step === 0 ? FONT_DEFAULT : Math.min(FONT_MAX, Math.max(FONT_MIN, fontSize + step));
  if (next !== fontSize) {
    fontSize = next;
    try {
      localStorage.setItem(FONT_KEY, String(fontSize));
    } catch {
      // not remembered, but applied
    }
    for (const tab of tabs) {
      for (const pane of leaves(tab.root)) {
        pane.term.options.fontSize = fontSize;
        pane.refit();
      }
    }
  }
  showZoomLevel();
}

const zoomEl = document.createElement('div');
zoomEl.className = 'zoom-level';
zoomEl.setAttribute('role', 'status');
zoomEl.hidden = true;
document.body.append(zoomEl);
let zoomTimer = 0;

function showZoomLevel(): void {
  zoomEl.textContent = t('term.zoomLevel', { percent: Math.round((fontSize / FONT_DEFAULT) * 100) });
  zoomEl.hidden = false;
  clearTimeout(zoomTimer);
  zoomTimer = window.setTimeout(() => (zoomEl.hidden = true), 900);
}

/** Ctrl + "+"/"=", Ctrl + "-", Ctrl + 0 (also on the number pad). */
function zoomStepOf(event: KeyboardEvent): 1 | -1 | 0 | null {
  if (!event.ctrlKey || event.altKey || event.metaKey) return null;
  if (event.key === '+' || event.key === '=' || event.code === 'NumpadAdd') return 1;
  if (event.key === '-' || event.key === '_' || event.code === 'NumpadSubtract') return -1;
  if (!event.shiftKey && (event.key === '0' || event.code === 'Numpad0')) return 0;
  return null;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = '', text = ''): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text; // textContent everywhere: names come from the user
  return node;
}

/** FTP hosts have no terminal. */
function sshHosts(): SshHost[] {
  return hosts.filter((host) => host.protocol === 'ssh');
}

function hostOf(target: Target): SshHost | undefined {
  return target.kind === 'ssh' ? hosts.find((host) => host.id === target.hostId) : undefined;
}

function addressOf(host: SshHost): string {
  return `${host.username}@${host.host}${host.port === 22 ? '' : `:${host.port}`}`;
}

// ---------- Clipboard ----------

async function copyText(text: string): Promise<void> {
  if (!text) return;
  await (inApp ? writeText(text) : navigator.clipboard.writeText(text)).catch(() => {});
}

async function pasteText(): Promise<string> {
  return (await (inApp ? readText() : navigator.clipboard.readText()).catch(() => '')) ?? '';
}

// ---------- Panes ----------

class Pane {
  readonly el = el('div', 'pane');
  readonly term: Terminal;
  private readonly fit = new FitAddon();
  private readonly overlay = el('div', 'overlay');
  private readonly card = el('div', 'card');
  private readonly titleEl = el('h2');
  private readonly textEl = el('p');
  private readonly codeEl = el('code');
  private readonly actionButton = el('button', 'btn primary');
  private readonly closeButton = el('button', 'btn', t('term.closePaneShort'));
  /** The open session, or null while connecting or after it ended. */
  private session: string | null = null;
  /** Set once a session ended: Enter then starts it again. */
  private ended = false;
  private connecting = false;
  private disposed = false;
  private readonly termEl = el('div', 'term');
  private mounted = false;
  /** Title the shell set (e.g. "user@host: ~"), shown on the tab. */
  shellTitle = '';

  constructor(
    readonly target: Target,
    readonly tab: Tab | null,
  ) {
    this.term = new Terminal({
      cursorBlink: true,
      fontFamily: "ui-monospace, 'Cascadia Mono', 'Ubuntu Mono', 'DejaVu Sans Mono', monospace",
      fontSize,
      scrollback: 10000,
      allowProposedApi: false,
      theme: { background: '#11151b', foreground: '#e6ebf2', cursor: '#4c8dff', selectionBackground: '#2c4a7a' },
    });
    this.term.loadAddon(this.fit);
    this.closeButton.type = 'button';
    this.actionButton.type = 'button';
    const actions = el('div', 'actions');
    actions.append(this.closeButton, this.actionButton);
    this.card.append(this.titleEl, this.textEl, this.codeEl, actions);
    this.overlay.append(this.card);
    this.overlay.hidden = true;
    this.el.append(this.termEl, this.overlay);

    this.closeButton.addEventListener('click', () => closePane(this));
    // 229 is a key of an on-screen keyboard: its text arrives as input (see `readTouchKeyboard`).
    this.term.attachCustomKeyEventHandler((event) => !(mobile && event.keyCode === 229) && !handleShortcut(event, this));
    this.term.onData((data) => this.input(withModifiers(data)));
    this.term.onResize(({ cols, rows }) => {
      if (this.session) void api.termResize(this.session, cols, rows).catch(() => {});
    });
    this.term.onTitleChange((title) => {
      this.shellTitle = title;
      updateTab(this.owner());
    });
    this.el.addEventListener('mousedown', () => activate(this));
    this.el.addEventListener('contextmenu', (event) => {
      event.preventDefault();
      activate(this);
      showPaneMenu(this, event.clientX, event.clientY);
    });
    new ResizeObserver(() => this.refit()).observe(this.termEl);
  }

  /** Start the terminal once it is in the page (it measures its font there). */
  mount(): void {
    if (this.mounted || !this.el.isConnected) return;
    this.mounted = true;
    this.term.open(this.termEl);
    if (mobile) this.readTouchKeyboard();
    this.term.textarea?.addEventListener('focus', () => activate(this));
  }

  /**
   * On-screen keyboards edit text instead of sending keys: they compose words, correct and replace
   * them. xterm compares the text a moment later and sends letters twice when typing is fast. So
   * each edit is taken as it happens, and sent as the backspaces and letters that amount to it.
   */
  private readTouchKeyboard(): void {
    const area = this.term.textarea!;
    // There is always something to delete; otherwise the keyboard's backspace says nothing.
    const reset = () => {
      area.value = ' ';
      area.setSelectionRange(1, 1);
    };
    let before = '';
    const on = (type: string, handle: (event: InputEvent) => void) =>
      this.termEl.addEventListener(
        type,
        (event) => {
          if (event.target !== area) return;
          event.stopPropagation(); // xterm must not read it as well
          handle(event as InputEvent);
        },
        { capture: true },
      );
    on('beforeinput', () => (before = area.value));
    on('input', (event) => {
      const [old, now] = [[...before], [...area.value]];
      before = area.value;
      let same = 0;
      while (same < old.length && same < now.length && old[same] === now[same]) same++;
      const data = '\x7f'.repeat(old.length - same) + now.slice(same).join('').replace(/\n/g, '\r');
      const modified = held.ctrl || held.alt;
      if (data) this.term.input(data);
      // A word still being composed is left alone, or the keyboard would lose track of it.
      if (!event.isComposing || modified) reset();
    });
    on('compositionstart', () => {});
    on('compositionupdate', () => {});
    on('compositionend', () => {});
    area.addEventListener('focus', reset);
    // xterm empties the box after Enter, for one; a microtask runs once it is done with the key.
    area.addEventListener('keydown', (event) => event.keyCode !== 229 && queueMicrotask(reset));
  }

  /** The tab this pane is in (set right after the tab is made, for the first pane). */
  owner(): Tab {
    return this.tab ?? tabs.find((tab) => leaves(tab.root).includes(this))!;
  }

  label(): string {
    const host = hostOf(this.target);
    if (this.target.kind === 'local') return this.shellTitle || t('term.local');
    return host?.name ?? 'SSH';
  }

  isOpen(): boolean {
    return this.session !== null;
  }

  /** Fit the terminal to its box, unless the box is hidden (an inactive tab). */
  refit(): void {
    if (this.mounted && this.el.offsetWidth > 0 && this.el.offsetHeight > 0) this.fit.fit();
  }

  focus(): void {
    if (this.overlay.hidden) this.term.focus();
    else (this.actionButton.hidden ? this.closeButton : this.actionButton).focus();
  }

  private input(data: string): void {
    if (this.session) {
      // A session that just ended says so through its channel; nothing to add here.
      void api.termWrite(this.session, data).catch(() => {});
    } else if (this.ended && !this.connecting && this.overlay.hidden && data === '\r') {
      void this.start();
    }
  }

  private onEvent(event: TermEvent): void {
    if (this.disposed) return;
    if (event.kind === 'data') {
      this.term.write(new Uint8Array(event.data));
      return;
    }
    this.session = null;
    this.ended = true;
    // A shell that exits cleanly takes its pane along, like a desktop terminal.
    if (event.exitStatus === 0) return closePane(this);
    const why =
      event.exitStatus === null
        ? t(this.target.kind === 'ssh' ? 'term.disconnected' : 'term.ended')
        : t('term.exited', { code: event.exitStatus });
    this.term.write(`\r\n\x1b[2m${t('term.reopen', { why })}\x1b[0m\r\n`);
  }

  async start(trustNew = false): Promise<void> {
    if (this.connecting || this.disposed) return;
    this.connecting = true;
    this.ended = false;
    this.refit();
    const onEvent = (event: TermEvent) => this.onEvent(event);
    try {
      if (this.target.kind === 'local') {
        this.session = await api.localOpen(this.term.cols, this.term.rows, onEvent);
      } else {
        const host = hostOf(this.target);
        this.showOverlay({ title: t('term.connecting'), text: t('term.loggingIn', { address: host ? addressOf(host) : t('term.server') }) });
        this.session = await api.sshOpen(this.target.hostId, this.term.cols, this.term.rows, trustNew, onEvent);
        this.hideOverlay();
      }
      // Closed while connecting: the session is not wanted any more.
      if (this.disposed && this.session) void api.termClose(this.session);
    } catch (err) {
      this.showProblem(asAppError(err));
    } finally {
      this.connecting = false;
    }
  }

  private showOverlay(options: {
    title: string;
    text: string;
    fingerprint?: string;
    error?: boolean;
    action?: { label: string; danger?: boolean; run: () => void };
  }): void {
    this.titleEl.textContent = options.title;
    this.textEl.textContent = options.text;
    this.codeEl.textContent = options.fingerprint ?? '';
    this.codeEl.hidden = !options.fingerprint;
    this.card.classList.toggle('error', Boolean(options.error));
    const action = options.action;
    this.actionButton.hidden = !action;
    this.actionButton.disabled = false;
    if (action) {
      this.actionButton.textContent = action.label;
      this.actionButton.classList.toggle('danger', Boolean(action.danger));
      this.actionButton.onclick = () => {
        this.actionButton.disabled = true;
        action.run();
      };
    }
    this.overlay.hidden = false;
    if (current?.active === this) this.focus();
  }

  private hideOverlay(): void {
    this.overlay.hidden = true;
    if (current?.active === this) this.term.focus();
  }

  private showProblem(error: AppError): void {
    this.ended = true;
    const host = hostOf(this.target);
    const address = host ? addressOf(host) : t('term.server');
    if (error.code === 'hostkey_unknown') {
      return this.showOverlay({
        title: t('term.trustTitle'),
        text: t('term.trustText', { address }),
        fingerprint: error.detail,
        action: { label: t('term.trust'), run: () => void this.start(true) },
      });
    }
    if (error.code === 'hostkey_changed' && this.target.kind === 'ssh') {
      const hostId = this.target.hostId;
      return this.showOverlay({
        title: t('term.changedTitle'),
        text: t('term.changedText', { message: messageOf(error), address }),
        fingerprint: error.detail,
        error: true,
        action: {
          label: t('term.forget'),
          danger: true,
          run: () =>
            void api
              .forgetHostKey(hostId)
              .then(() => this.start(true))
              .catch((err) => this.showProblem(asAppError(err))),
        },
      });
    }
    this.showOverlay({
      title: t(this.target.kind === 'ssh' ? 'term.cannotConnect' : 'term.cannotOpen'),
      text: `${messageOf(error)} (${error.detail})`,
      error: true,
      action: { label: t('term.retry'), run: () => void this.start() },
    });
  }

  /** Copy the selection; nothing selected copies nothing. */
  copy(): void {
    void copyText(this.term.getSelection());
  }

  /** What is on the screen now: a phone has no mouse to select with. */
  copyScreen(): void {
    const buffer = this.term.buffer.active;
    const lines = Array.from({ length: this.term.rows }, (_, row) => buffer.getLine(buffer.viewportY + row)?.translateToString(true) ?? '');
    void copyText(lines.join('\n').trimEnd());
  }

  /** Send a key of the bar under the terminal. */
  press(data: string): void {
    this.input(withModifiers(data));
  }

  async paste(): Promise<void> {
    const text = await pasteText();
    if (text) this.term.paste(text);
  }

  dispose(): void {
    this.disposed = true;
    if (this.session) void api.termClose(this.session);
    this.session = null;
    this.term.dispose();
  }
}

// ---------- Layout tree ----------

function leaves(node: LayoutNode): Pane[] {
  return node instanceof Pane ? [node] : [...leaves(node.first), ...leaves(node.second)];
}

/** Put `replacement` where `old` is in the tree under `root`; returns the new root. */
function replaceNode(root: LayoutNode, old: LayoutNode, replacement: LayoutNode): LayoutNode {
  if (root === old) return replacement;
  if (root instanceof Pane) return root;
  root.first = replaceNode(root.first, old, replacement);
  root.second = replaceNode(root.second, old, replacement);
  return root;
}

function parentOf(root: LayoutNode, node: LayoutNode): Split | null {
  if (root instanceof Pane) return null;
  if (root.first === node || root.second === node) return root;
  return parentOf(root.first, node) ?? parentOf(root.second, node);
}

function build(node: LayoutNode): HTMLElement {
  if (node instanceof Pane) return node.el;
  const box = el('div', 'split');
  box.dataset.dir = node.dir;
  const first = build(node.first);
  const second = build(node.second);
  const divider = el('div', 'divider');
  const apply = () => {
    first.style.flex = `${node.ratio} 1 0`;
    second.style.flex = `${1 - node.ratio} 1 0`;
  };
  apply();
  divider.addEventListener('pointerdown', (event) => {
    event.preventDefault();
    divider.setPointerCapture(event.pointerId);
    divider.classList.add('dragging');
    const move = (moved: PointerEvent) => {
      const rect = box.getBoundingClientRect();
      const offset = node.dir === 'row' ? (moved.clientX - rect.left) / rect.width : (moved.clientY - rect.top) / rect.height;
      node.ratio = Math.min(0.9, Math.max(0.1, offset));
      apply();
    };
    const stop = () => {
      divider.classList.remove('dragging');
      divider.removeEventListener('pointermove', move);
      divider.removeEventListener('pointerup', stop);
      current?.active.focus();
    };
    divider.addEventListener('pointermove', move);
    divider.addEventListener('pointerup', stop);
  });
  // Double-click evens the two sides out again.
  divider.addEventListener('dblclick', () => {
    node.ratio = 0.5;
    apply();
  });
  box.append(first, divider, second);
  return box;
}

function renderTab(tab: Tab): void {
  const panes = leaves(tab.root);
  for (const pane of panes) pane.el.style.flex = '';
  tab.viewEl.replaceChildren(build(tab.root));
  for (const pane of panes) pane.mount();
  tab.viewEl.classList.toggle('multi', panes.length > 1);
  for (const pane of panes) pane.el.classList.toggle('active', pane === tab.active);
  updateTab(tab);
  requestAnimationFrame(() => panes.forEach((pane) => pane.refit()));
}

function updateTab(tab: Tab): void {
  const panes = leaves(tab.root);
  tab.labelEl.textContent = tab.active.label();
  tab.tabEl.title = tab.active.label();
  tab.countEl.textContent = panes.length > 1 ? `${panes.length}` : '';
  tab.kindEl.classList.toggle('ssh', tab.active.target.kind === 'ssh');
  if (tab === current) document.title = `${tab.active.label()} — ${t('term.windowTitle')}`;
}

// ---------- Tabs ----------

function selectTab(tab: Tab): void {
  current = tab;
  for (const other of tabs) {
    other.viewEl.hidden = other !== tab;
    other.tabEl.setAttribute('aria-selected', String(other === tab));
  }
  tab.tabEl.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  updateTab(tab);
  requestAnimationFrame(() => {
    leaves(tab.root).forEach((pane) => pane.refit());
    tab.active.focus();
  });
}

function addTab(target: Target): void {
  const tabEl = el('div', 'tab');
  tabEl.setAttribute('role', 'tab');
  const kindEl = el('span', 'kind');
  const labelEl = el('span', 'label');
  const countEl = el('span', 'count');
  const closeButton = el('button', 'icon-btn');
  closeButton.type = 'button';
  closeButton.title = t('term.closeTab');
  closeButton.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 7l10 10M17 7 7 17"/></svg>';
  tabEl.append(kindEl, labelEl, countEl, closeButton);
  const viewEl = el('div', 'view');
  viewsEl.append(viewEl);
  tabsEl.append(tabEl);

  const pane = new Pane(target, null);
  const tab: Tab = { root: pane, active: pane, tabEl, labelEl, countEl, kindEl, viewEl };
  tabs.push(tab);
  tabEl.addEventListener('click', () => selectTab(tab));
  tabEl.addEventListener('auxclick', (event) => {
    if (event.button === 1) closeTab(tab);
  });
  closeButton.addEventListener('click', (event) => {
    event.stopPropagation();
    closeTab(tab);
  });
  renderTab(tab);
  selectTab(tab);
  requestAnimationFrame(() => void pane.start());
}

function closeTab(tab: Tab): void {
  for (const pane of leaves(tab.root)) pane.dispose();
  const index = tabs.indexOf(tab);
  tabs.splice(index, 1);
  tab.tabEl.remove();
  tab.viewEl.remove();
  if (tabs.length === 0) {
    current = null;
    return closeWindow(true);
  }
  if (current === tab) selectTab(tabs[Math.min(index, tabs.length - 1)]!);
}

function activate(pane: Pane): void {
  const tab = pane.owner();
  if (tab.active === pane) return;
  tab.active = pane;
  for (const other of leaves(tab.root)) other.el.classList.toggle('active', other === pane);
  updateTab(tab);
}

/** Split a pane; the new pane opens `target` (a local shell or an SSH host). */
function splitPane(pane: Pane, dir: Direction, target: Target): void {
  const tab = pane.owner();
  const fresh = new Pane(target, tab);
  tab.root = replaceNode(tab.root, pane, { dir, first: pane, second: fresh, ratio: 0.5 });
  tab.active = fresh;
  renderTab(tab);
  requestAnimationFrame(() => {
    fresh.focus();
    void fresh.start();
  });
}

function closePane(pane: Pane): void {
  const tab = tabs.find((candidate) => leaves(candidate.root).includes(pane));
  if (!tab) return;
  const parent = parentOf(tab.root, pane);
  if (!parent) return closeTab(tab);
  pane.dispose();
  const sibling = parent.first === pane ? parent.second : parent.first;
  tab.root = replaceNode(tab.root, parent, sibling);
  tab.active = leaves(sibling)[0]!;
  renderTab(tab);
  requestAnimationFrame(() => tab.active.focus());
}

/** The pane next to `pane` in a direction, by where the panes are on screen. */
function neighbour(pane: Pane, key: string): Pane | undefined {
  const from = pane.el.getBoundingClientRect();
  const [fx, fy] = [from.left + from.width / 2, from.top + from.height / 2];
  let best: Pane | undefined;
  let bestDistance = Infinity;
  for (const other of leaves(pane.owner().root)) {
    if (other === pane) continue;
    const rect = other.el.getBoundingClientRect();
    const [x, y] = [rect.left + rect.width / 2, rect.top + rect.height / 2];
    const ahead =
      (key === 'ArrowLeft' && rect.right <= from.left + 1) ||
      (key === 'ArrowRight' && rect.left >= from.right - 1) ||
      (key === 'ArrowUp' && rect.bottom <= from.top + 1) ||
      (key === 'ArrowDown' && rect.top >= from.bottom - 1);
    const distance = Math.hypot(x - fx, y - fy);
    if (ahead && distance < bestDistance) [best, bestDistance] = [other, distance];
  }
  return best;
}

function cycleTab(step: number): void {
  if (!current || tabs.length < 2) return;
  selectTab(tabs[(tabs.indexOf(current) + step + tabs.length) % tabs.length]!);
}

/** Handle a window shortcut. True when it was one (the terminal must not see the key then). */
function handleShortcut(event: KeyboardEvent, pane: Pane | null = current?.active ?? null): boolean {
  if (event.type !== 'keydown') return false;
  const zoomStep = zoomStepOf(event);
  if (zoomStep !== null) {
    event.preventDefault();
    zoom(zoomStep);
    return true;
  }
  const key = event.key.length === 1 ? event.key.toUpperCase() : event.key;
  if (event.ctrlKey && event.shiftKey && !event.altKey) {
    const actions: Record<string, () => void> = {
      O: () => pane && showSplitMenu(pane, 'column', ...paneCenter(pane)),
      E: () => pane && showSplitMenu(pane, 'row', ...paneCenter(pane)),
      W: () => pane && closePane(pane),
      T: () => addTab({ kind: 'local' }),
      C: () => pane?.copy(),
      V: () => void pane?.paste(),
      Q: () => closeWindow(),
    };
    const action = actions[key];
    if (action) {
      event.preventDefault();
      action();
      return true;
    }
  }
  if (event.ctrlKey && !event.shiftKey && !event.altKey && (key === 'PageUp' || key === 'PageDown')) {
    event.preventDefault();
    cycleTab(key === 'PageUp' ? -1 : 1);
    return true;
  }
  if (event.altKey && !event.ctrlKey && !event.shiftKey && key.startsWith('Arrow') && pane) {
    const next = neighbour(pane, key);
    if (next) {
      event.preventDefault();
      activate(next);
      next.focus();
      return true;
    }
  }
  return false;
}

// ---------- Menus ----------

type MenuItem = { label: string; hint?: string; sub?: string; disabled?: boolean; run: () => void } | 'separator' | { heading: string };

function showMenu(items: MenuItem[], x: number, y: number): void {
  menuToken++;
  menuEl.replaceChildren(
    ...items.map((item) => {
      if (item === 'separator') return el('hr');
      if ('heading' in item) return el('div', 'heading', item.heading);
      const row = el('button');
      row.type = 'button';
      row.setAttribute('role', 'menuitem');
      row.disabled = Boolean(item.disabled);
      const text = el('span');
      text.append(el('span', '', item.label));
      if (item.sub) text.append(el('div', 'sub', item.sub));
      row.append(text);
      if (item.hint) row.append(el('span', 'hint', item.hint));
      row.addEventListener('click', () => {
        hideMenu();
        item.run();
      });
      return row;
    }),
  );
  menuEl.hidden = false;
  const { width, height } = menuEl.getBoundingClientRect();
  menuEl.style.left = `${Math.max(8, Math.min(x, innerWidth - width - 8))}px`;
  menuEl.style.top = `${Math.max(8, Math.min(y, innerHeight - height - 8))}px`;
  menuEl.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
}

function hideMenu(): void {
  if (menuEl.hidden) return;
  menuEl.hidden = true;
  current?.active.focus();
}

/** Menu rows for "what to open": a local shell, then every SSH host. */
function targetItems(open: (target: Target) => void, localHint?: string): MenuItem[] {
  return [
    ...(mobile ? [] : ([{ label: t('term.localTerminal'), hint: localHint, run: () => open({ kind: 'local' }) }] as MenuItem[])),
    ...(sshHosts().length ? ([...(mobile ? [] : ['separator']), { heading: t('term.sshHosts') }] as MenuItem[]) : []),
    ...sshHosts().map((host) => ({ label: host.name, sub: addressOf(host), run: () => open({ kind: 'ssh', hostId: host.id }) })),
  ];
}

let menuToken = 0;

/** Show a menu built from the hosts known now (so it opens at once, and a shortcut followed by
 * Enter never types into the terminal), then re-read the hosts and redraw it if they changed. */
function showHostMenu(build: () => MenuItem[], x: number, y: number): void {
  const before = JSON.stringify(hosts);
  showMenu(build(), x, y);
  const token = menuToken; // any other menu shown meanwhile changes it
  void api
    .listHosts()
    .then((list) => {
      hosts = list;
      if (token === menuToken && !menuEl.hidden && JSON.stringify(list) !== before) showMenu(build(), x, y);
    })
    .catch(() => {});
}

function showNewTabMenu(anchor: HTMLElement): void {
  const rect = anchor.getBoundingClientRect();
  showHostMenu(() => targetItems(addTab, 'Ctrl+Shift+T'), rect.left, rect.bottom + 4);
}

/** Ask what the new pane of a split opens. The first row repeats this pane's session, so a
 * shortcut followed by Enter splits like before. */
function showSplitMenu(pane: Pane, dir: Direction, x: number, y: number): void {
  const open = (target: Target) => splitPane(pane, dir, target);
  showHostMenu(
    () => [
      { heading: t(dir === 'column' ? 'term.splitHShort' : 'term.splitVShort') },
      { label: t('term.samePane'), sub: pane.label(), hint: 'Enter', run: () => open(pane.target) },
      'separator',
      ...targetItems(open),
    ],
    x,
    y,
  );
}

function paneCenter(pane: Pane): [number, number] {
  const rect = pane.el.getBoundingClientRect();
  return [rect.left + rect.width / 2 - 120, rect.top + rect.height / 2 - 60];
}

/** Up/Down move between menu rows (the rows are buttons, so Enter and Space pick one). */
function moveInMenu(step: number): void {
  const rows = [...menuEl.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];
  if (!rows.length) return;
  const at = rows.indexOf(document.activeElement as HTMLButtonElement);
  rows[(at + step + rows.length) % rows.length]!.focus();
}

function showPaneMenu(pane: Pane, x: number, y: number): void {
  if (mobile) {
    const items: MenuItem[] = [
      { label: t('term.copy'), disabled: !pane.term.hasSelection(), run: () => pane.copy() },
      { label: t('term.copyScreen'), run: () => pane.copyScreen() },
      { label: t('term.paste'), run: () => void pane.paste() },
      { label: t('term.clear'), run: () => pane.term.clear() },
      'separator',
      { label: t('term.zoomIn'), disabled: fontSize >= FONT_MAX, run: () => zoom(1) },
      { label: t('term.zoomOut'), disabled: fontSize <= FONT_MIN, run: () => zoom(-1) },
      'separator',
      { label: t('term.closeTab'), run: () => closePane(pane) },
    ];
    return showMenu(items, x, y);
  }
  showMenu(
    [
      { label: t('term.copy'), hint: 'Ctrl+Shift+C', disabled: !pane.term.hasSelection(), run: () => pane.copy() },
      { label: t('term.paste'), hint: 'Ctrl+Shift+V', run: () => void pane.paste() },
      'separator',
      { label: `${t('term.splitHShort')}…`, hint: 'Ctrl+Shift+O', run: () => showSplitMenu(pane, 'column', x, y) },
      { label: `${t('term.splitVShort')}…`, hint: 'Ctrl+Shift+E', run: () => showSplitMenu(pane, 'row', x, y) },
      'separator',
      { label: t('term.newLocalTab'), hint: 'Ctrl+Shift+T', run: () => addTab({ kind: 'local' }) },
      { label: t('term.clear'), run: () => pane.term.clear() },
      'separator',
      { label: t('term.zoomIn'), hint: 'Ctrl++', disabled: fontSize >= FONT_MAX, run: () => zoom(1) },
      { label: t('term.zoomOut'), hint: 'Ctrl+-', disabled: fontSize <= FONT_MIN, run: () => zoom(-1) },
      { label: t('term.zoomReset'), hint: 'Ctrl+0', disabled: fontSize === FONT_DEFAULT, run: () => zoom(0) },
      'separator',
      { label: t('term.closePaneShort'), hint: 'Ctrl+Shift+W', run: () => closePane(pane) },
    ],
    x,
    y,
  );
}

// ---------- Window ----------

const quitDialog = document.querySelector<HTMLElement>('#quit')!;
const quitText = document.querySelector<HTMLElement>('#quit-text')!;

function openSessions(): number {
  return tabs.flatMap((tab) => leaves(tab.root)).filter((pane) => pane.isOpen()).length;
}

/** Close the window; with sessions still open, ask first (unless `sure`). */
function closeWindow(sure = false): void {
  const open = openSessions();
  if (!sure && open > 0) {
    quitText.textContent = t('term.closeWindowText', { count: open });
    quitDialog.hidden = false;
    document.querySelector<HTMLButtonElement>('#quit-no')!.focus();
    return;
  }
  for (const tab of [...tabs]) for (const pane of leaves(tab.root)) pane.dispose();
  leavePage();
}

// ---------- Keys a phone lacks ----------

/** Ctrl and Alt of the key bar: they apply to the next key, typed or from the bar. */
const held = { ctrl: false, alt: false };
const keysEl = document.querySelector<HTMLElement>('#keys')!;

function showHeld(): void {
  for (const button of keysEl.querySelectorAll<HTMLElement>('[data-hold]')) {
    button.setAttribute('aria-pressed', String(held[button.dataset.hold as 'ctrl' | 'alt']));
  }
}

function withModifiers(data: string): string {
  if (!held.ctrl && !held.alt) return data;
  let out = data;
  const arrow = /^\x1b(?:\[|O)([A-DHF])$/.exec(data);
  if (arrow) {
    out = `\x1b[1;${1 + (held.alt ? 2 : 0) + (held.ctrl ? 4 : 0)}${arrow[1]}`;
  } else {
    // Ctrl+letter is the letter's code without its upper bits, as on any terminal.
    if (held.ctrl && /^[a-z@[\\\]^_ ]$/i.test(data)) out = String.fromCharCode(data.toUpperCase().charCodeAt(0) & 0x1f);
    if (held.alt) out = `\x1b${out}`;
  }
  held.ctrl = held.alt = false;
  showHeld();
  return out;
}

function initKeys(): void {
  const arrow = (letter: string) => () => {
    const pane = current?.active;
    pane?.press(pane.term.modes.applicationCursorKeysMode ? `\x1bO${letter}` : `\x1b[${letter}`);
  };
  const type = (data: string) => () => current?.active.press(data);
  const keys: [string, (() => void) | 'ctrl' | 'alt'][] = [
    ['Esc', type('\x1b')],
    ['Tab', type('\t')],
    ['Ctrl', 'ctrl'],
    ['Alt', 'alt'],
    ['←', arrow('D')],
    ['↑', arrow('A')],
    ['↓', arrow('B')],
    ['→', arrow('C')],
    ['|', type('|')],
    ['/', type('/')],
    ['~', type('~')],
    ['-', type('-')],
    ['Home', arrow('H')],
    ['End', arrow('F')],
    ['PgUp', type('\x1b[5~')],
    ['PgDn', type('\x1b[6~')],
  ];
  keysEl.replaceChildren(
    ...keys.map(([label, action]) => {
      const button = el('button', '', label);
      button.type = 'button';
      if (typeof action === 'string') {
        button.dataset.hold = action;
        button.setAttribute('aria-pressed', 'false');
      }
      // The terminal keeps the focus, so the keyboard stays up.
      button.addEventListener('mousedown', (event) => event.preventDefault());
      button.addEventListener('click', () => {
        if (typeof action !== 'string') return action();
        held[action] = !held[action];
        showHeld();
      });
      return button;
    }),
  );
}

async function init(): Promise<void> {
  applyI18n();
  // Switched in the main window: redraw what is on screen; new text follows by itself.
  onLangChange(() => {
    applyI18n();
    for (const tab of tabs) {
      tab.tabEl.querySelector<HTMLElement>('.icon-btn')!.title = t('term.closeTab');
      updateTab(tab);
    }
  });
  hosts = await api.listHosts().catch(() => []);

  const newTab = document.querySelector<HTMLButtonElement>('#new-tab')!;
  newTab.addEventListener('click', (event) => {
    event.stopPropagation();
    if (menuEl.hidden) showNewTabMenu(newTab);
    else hideMenu();
  });
  for (const [id, dir] of [['#split-h', 'column'], ['#split-v', 'row']] as const) {
    const button = document.querySelector<HTMLButtonElement>(id)!;
    button.addEventListener('click', (event) => {
      event.stopPropagation();
      if (!current) return;
      const rect = button.getBoundingClientRect();
      showSplitMenu(current.active, dir, rect.right - 260, rect.bottom + 4);
    });
  }
  document.querySelector('#close-pane')!.addEventListener('click', () => current && closePane(current.active));
  document.querySelector('#quit-no')!.addEventListener('click', () => {
    quitDialog.hidden = true;
    current?.active.focus();
  });
  document.querySelector('#quit-yes')!.addEventListener('click', () => closeWindow(true));

  // Clicks outside the menu and Escape close it; shortcuts also work outside a terminal
  // (for instance while a pane shows a question).
  document.addEventListener('mousedown', (event) => {
    if (!menuEl.contains(event.target as Node)) hideMenu();
  });
  document.addEventListener('keydown', (event) => {
    if (!menuEl.hidden && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
      event.preventDefault();
      return moveInMenu(event.key === 'ArrowDown' ? 1 : -1);
    }
    if (event.key === 'Escape' && !menuEl.hidden) return hideMenu();
    if (!(event.target instanceof HTMLTextAreaElement)) handleShortcut(event);
  });
  addEventListener('resize', hideMenu);
  // Ctrl + mouse wheel zooms too; caught before xterm, which would scroll instead.
  viewsEl.addEventListener(
    'wheel',
    (event) => {
      if (!event.ctrlKey || event.deltaY === 0) return;
      event.preventDefault();
      event.stopPropagation();
      zoom(event.deltaY < 0 ? 1 : -1);
    },
    { capture: true, passive: false },
  );

  if (mobile) initKeys();
  onBack(() => {
    if (!menuEl.hidden) hideMenu();
    else if (!quitDialog.hidden) quitDialog.hidden = true;
    else closeWindow();
  });
  if (inApp && !mobile) {
    void getCurrentWindow().onCloseRequested((event) => {
      if (openSessions() > 0) {
        event.preventDefault();
        closeWindow();
      }
    });
  }

  onTerminalOpen(async (hostId) => {
    // The host may have been added after this window opened.
    if (hostId) hosts = await api.listHosts().catch(() => hosts);
    addTab(hostId ? { kind: 'ssh', hostId } : { kind: 'local' });
  });
  const params = new URLSearchParams(location.search);
  const hostId = params.get('host');
  addTab(hostId ? { kind: 'ssh', hostId } : { kind: 'local' });
}

void init();
