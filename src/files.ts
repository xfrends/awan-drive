/**
 * A file window: this computer's files on the left, a host's on the right (SFTP for SSH hosts,
 * FTP or FTPS otherwise), and the transfers between them below.
 *
 * Files move by dragging them to the other pane, double-clicking a file, the Upload / Download
 * button, or the right-click menu; they land in the folder the other pane shows, and the user
 * is asked before an existing name is replaced.
 *
 * Keys in a pane: Enter opens, Backspace goes up, Delete deletes, F2 renames, F5 refreshes,
 * Ctrl+A selects everything, arrows move the selection (with Shift to extend it).
 */
import { getCurrentWindow } from '@tauri-apps/api/window';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import {
  api,
  asAppError,
  DEFAULT_PORTS,
  type AppError,
  type FileEntry,
  type Listing,
  type SshHost,
  type TransferDirection,
  type TransferEvent,
  type TransferItem,
} from './api.ts';
import { formatBytes } from './format.ts';
import { applyI18n, locale, onLangChange, t } from './i18n.ts';
import { messageOf } from './messages.ts';
import { dropPicked, leavePage, mobile, onBack, pickUploads, previewPath, readPreview } from './mobile.ts';

const inApp = '__TAURI_INTERNALS__' in window;

type Side = 'local' | 'remote';
type SortKey = 'name' | 'size' | 'modified';

const menuEl = document.querySelector<HTMLElement>('#menu')!;
const showHidden = document.querySelector<HTMLInputElement>('#show-hidden')!;
const transfersEl = document.querySelector<HTMLElement>('#transfers')!;
const transferList = document.querySelector<HTMLUListElement>('#transfer-list')!;

let host: SshHost | null = null;
/** The remote session, once logged in. */
let sessionId: string | null = null;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = '', text = ''): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text; // textContent everywhere: names come from servers and users
  return node;
}

/** Fixed markup only. */
function icon(paths: string): string {
  return `<svg viewBox="0 0 24 24" aria-hidden="true">${paths}</svg>`;
}

const ICONS = {
  up: icon('<path d="M12 19V5M6 11l6-6 6 6"/>'),
  refresh: icon('<path d="M20 12a8 8 0 1 1-2.34-5.66M20 4v5h-5"/>'),
  newFolder: icon('<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M12 10v6M9 13h6"/>'),
  upload: icon('<path d="M5 12h14M13 6l6 6-6 6"/>'),
  download: icon('<path d="M19 12H5M11 6l-6 6 6 6"/>'),
  folder: icon('<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>'),
  file: icon('<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/>'),
  more: icon('<path d="M12 5.5v.01M12 12v.01M12 18.5v.01" stroke-width="3"/>'),
  phone: icon('<path d="M12 16V5M7.5 9.5 12 5l4.5 4.5M5 19h14"/>'),
  link: icon('<path d="M10 14a4 4 0 0 0 5.66 0l3-3a4 4 0 0 0-5.66-5.66l-1 1"/><path d="M14 10a4 4 0 0 0-5.66 0l-3 3a4 4 0 0 0 5.66 5.66l1-1"/>'),
  close: icon('<path d="M7 7l10 10M17 7 7 17"/>'),
};

// ---------- Paths ----------

/** Local paths use the platform's separator; a path with backslashes and no slash is Windows. */
function localSep(path: string): string {
  return path.includes('\\') && !path.includes('/') ? '\\' : '/';
}

function join(side: Side, dir: string, name: string): string {
  const sep = side === 'remote' ? '/' : localSep(dir);
  return dir.endsWith(sep) ? `${dir}${name}` : `${dir}${sep}${name}`;
}

/** The last name of a path, for messages. */
function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

// ---------- Formatting ----------

function formatTime(seconds: number | null): string {
  if (seconds === null) return '';
  return new Date(seconds * 1000).toLocaleString(locale(), { dateStyle: 'medium', timeStyle: 'short' });
}

function formatMode(mode: number | null, isDir: boolean): string {
  if (mode === null) return '';
  const bits = 'rwxrwxrwx';
  let text = isDir ? 'd' : '-';
  for (let i = 0; i < 9; i++) text += mode & (1 << (8 - i)) ? bits[i] : '-';
  return text;
}

// ---------- Questions ----------

const modal = document.querySelector<HTMLElement>('#modal')!;
const modalForm = modal.querySelector('form')!;
const modalTitle = document.querySelector<HTMLElement>('#modal-title')!;
const modalText = document.querySelector<HTMLElement>('#modal-text')!;
const modalCode = document.querySelector<HTMLElement>('#modal-code')!;
const modalInput = document.querySelector<HTMLInputElement>('#modal-input')!;
const modalError = document.querySelector<HTMLElement>('#modal-error')!;
const modalYes = document.querySelector<HTMLButtonElement>('#modal-yes')!;
const modalNo = document.querySelector<HTMLButtonElement>('#modal-no')!;

interface Question {
  title: string;
  text?: string;
  code?: string;
  confirm: string;
  danger?: boolean;
  /** Only the confirming button (a message to acknowledge). */
  single?: boolean;
  /** Ask for a value; `check` returns a problem to show, or null when it is fine. */
  input?: { value: string; select?: [number, number]; check?: (value: string) => string | null };
}

/** Resolves with the typed value (or '' without an input) when confirmed, null when not. */
function ask(question: Question): Promise<string | null> {
  hideMenu();
  modalTitle.textContent = question.title;
  modalText.textContent = question.text ?? '';
  modalText.hidden = !question.text;
  modalCode.textContent = question.code ?? '';
  modalCode.hidden = !question.code;
  modalInput.hidden = !question.input;
  modalInput.value = question.input?.value ?? '';
  modalError.hidden = true;
  modalYes.textContent = question.confirm;
  modalYes.classList.toggle('danger', Boolean(question.danger));
  modalNo.hidden = Boolean(question.single);
  modal.hidden = false;
  if (question.input) {
    modalInput.focus();
    const [start, end] = question.input.select ?? [0, modalInput.value.length];
    modalInput.setSelectionRange(start, end);
  } else {
    modalYes.focus();
  }
  return new Promise((resolve) => {
    const finish = (value: string | null) => {
      modal.hidden = true;
      modalForm.onsubmit = null;
      modalNo.onclick = null;
      modal.onkeydown = null;
      resolve(value);
    };
    modalForm.onsubmit = (event) => {
      event.preventDefault();
      const value = question.input ? modalInput.value.trim() : '';
      const problem = question.input?.check?.(value) ?? null;
      if (problem) {
        modalError.textContent = problem;
        modalError.hidden = false;
        return;
      }
      finish(value);
    };
    modalNo.onclick = () => finish(null);
    modal.onkeydown = (event) => {
      if (event.key === 'Escape') finish(null);
    };
  });
}

function nameProblem(value: string): string | null {
  if (!value) return t('files.needName');
  if (value === '.' || value === '..' || /[/\\\x00-\x1f]/.test(value)) return t('err.file_name_invalid');
  return null;
}

// ---------- Menu ----------

type MenuItem = { label: string; run: () => void; disabled?: boolean; danger?: boolean } | 'separator';

function showMenu(items: MenuItem[], x: number, y: number): void {
  menuEl.replaceChildren(
    ...items.map((item) => {
      if (item === 'separator') return el('hr');
      const row = el('button', item.danger ? 'danger' : '', item.label);
      row.type = 'button';
      row.disabled = Boolean(item.disabled);
      row.addEventListener('click', () => {
        hideMenu();
        item.run();
      });
      return row;
    }),
  );
  menuEl.hidden = false;
  const rect = menuEl.getBoundingClientRect();
  menuEl.style.left = `${Math.max(4, Math.min(x, innerWidth - rect.width - 4))}px`;
  menuEl.style.top = `${Math.max(4, Math.min(y, innerHeight - rect.height - 4))}px`;
  menuEl.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
}

function hideMenu(): void {
  menuEl.hidden = true;
}

// ---------- Panes ----------

/** The current folder of one side, what is selected in it, and how it is drawn. */
class Pane {
  readonly side: Side;
  readonly el: HTMLElement;
  private readonly pathInput = el('input', 'path');
  private readonly body = el('div', 'rows');
  private readonly status = el('div', 'pane-status');
  private readonly overlay = el('div', 'overlay');
  private readonly card = el('div', 'card');
  private readonly transferButton = el('button', 'btn small');
  private readonly heads = new Map<SortKey, HTMLButtonElement>();

  listing: Listing | null = null;
  /** Paths of the selected entries. */
  selected = new Set<string>();
  /** Where Shift+click and Shift+arrow extend the selection from. */
  private anchor: string | null = null;
  private sort: { key: SortKey; descending: boolean } = { key: 'name', descending: false };
  private loading = 0;

  constructor(side: Side, container: HTMLElement) {
    this.side = side;
    this.el = container;
    this.build();
  }

  other(): Pane {
    return this.side === 'local' ? remotePane : localPane;
  }

  private build(): void {
    const title = el('h2', 'pane-title');
    title.id = `${this.side}-title`;
    const head = el('div', 'pane-head');
    head.append(title);

    const tools = el('div', 'pane-tools');
    const tool = (svg: string, tip: () => string, action: () => void) => {
      const button = el('button', 'icon-btn');
      button.type = 'button';
      button.innerHTML = svg;
      button.addEventListener('click', action);
      tips.push(() => {
        button.title = tip();
        button.setAttribute('aria-label', tip());
      });
      return button;
    };
    const tips: (() => void)[] = [
      () => {
        title.textContent = this.side === 'local' ? t('files.thisComputer') : (host?.name ?? t('files.server'));
        this.pathInput.setAttribute('aria-label', t('files.pathLabel'));
        this.transferButton.textContent = this.side === 'local' ? t('files.upload') : t('files.download');
        this.heads.get('name')!.textContent = t('files.name');
        this.heads.get('size')!.textContent = t('files.size');
        this.heads.get('modified')!.textContent = t('files.modified');
        this.renderSortMarks();
      },
    ];
    tools.append(
      tool(ICONS.up, () => t('files.up'), () => void this.up()),
      tool(ICONS.refresh, () => t('files.refresh'), () => void this.refresh()),
      tool(ICONS.newFolder, () => t('files.newFolder'), () => void this.newFolder()),
    );
    if (mobile && this.side === 'remote') tools.append(tool(ICONS.phone, () => t('files.fromPhone'), () => void uploadFromPhone()));
    this.transferButton.type = 'button';
    this.transferButton.addEventListener('click', () => void transferSelection(this));
    const bar = el('div', 'pane-bar');
    bar.append(tools, this.pathInput, this.transferButton);
    head.append(bar);

    this.pathInput.type = 'text';
    this.pathInput.spellcheck = false;
    this.pathInput.autocomplete = 'off';
    this.pathInput.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        void this.load(this.pathInput.value.trim());
        this.body.focus();
      } else if (event.key === 'Escape') {
        this.pathInput.value = this.listing?.path ?? '';
        this.body.focus();
      }
    });

    const columns = el('div', 'columns');
    for (const key of ['name', 'size', 'modified'] as SortKey[]) {
      const button = el('button', `col ${key}`);
      button.type = 'button';
      button.addEventListener('click', () => {
        this.sort = { key, descending: this.sort.key === key ? !this.sort.descending : key !== 'name' };
        this.render();
      });
      this.heads.set(key, button);
      columns.append(button);
    }
    const permsHead = el('span', 'col perms');
    tips.push(() => (permsHead.textContent = t('files.permissions')));
    columns.append(permsHead);

    this.body.tabIndex = 0;
    this.body.setAttribute('role', 'listbox');
    this.body.setAttribute('aria-multiselectable', 'true');
    this.body.addEventListener('keydown', (event) => this.onKey(event));
    this.body.addEventListener('contextmenu', (event) => {
      if (event.target === this.body) {
        event.preventDefault();
        this.select(null);
        this.showContextMenu(event.clientX, event.clientY);
      }
    });
    this.body.addEventListener('mousedown', (event) => {
      if (event.target === this.body) this.select(null);
    });
    this.body.addEventListener('focus', () => setActive(this));
    this.pathInput.addEventListener('focus', () => setActive(this));

    // Dropped from the other pane: copy into the folder shown here.
    this.el.addEventListener('dragover', (event) => {
      if (dragFrom && dragFrom !== this && this.listing && !this.busy()) {
        event.preventDefault();
        event.dataTransfer!.dropEffect = 'copy';
        this.el.classList.add('drop');
      }
    });
    this.el.addEventListener('dragleave', (event) => {
      if (!this.el.contains(event.relatedTarget as Node)) this.el.classList.remove('drop');
    });
    this.el.addEventListener('drop', (event) => {
      this.el.classList.remove('drop');
      const from = dragFrom;
      if (!from || from === this) return;
      event.preventDefault();
      void transferSelection(from);
    });

    this.overlay.append(this.card);
    this.overlay.hidden = true;
    this.el.append(head, columns, this.body, this.status, this.overlay);
    this.relabel = () => tips.forEach((apply) => apply());
    this.relabel();
  }

  /** Redraw the text of the pane's controls (the language changed). */
  relabel: () => void = () => {};

  private renderSortMarks(): void {
    for (const [key, button] of this.heads) {
      button.dataset.sort = this.sort.key === key ? (this.sort.descending ? 'desc' : 'asc') : '';
    }
  }

  /** Entries as shown: hidden files left out unless asked for, folders first, then sorted. */
  visible(): FileEntry[] {
    const entries = (this.listing?.entries ?? []).filter((entry) => showHidden.checked || !entry.name.startsWith('.'));
    const { key, descending } = this.sort;
    const order = (a: FileEntry, b: FileEntry) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      let diff = 0;
      if (key === 'size') diff = a.size - b.size;
      if (key === 'modified') diff = (a.modified ?? 0) - (b.modified ?? 0);
      if (diff === 0) diff = a.name.localeCompare(b.name, locale(), { numeric: true, sensitivity: 'base' });
      return descending ? -diff : diff;
    };
    return entries.sort(order);
  }

  selectedEntries(): FileEntry[] {
    return this.visible().filter((entry) => this.selected.has(entry.path));
  }

  async load(path: string, keepSelection = false): Promise<boolean> {
    const ticket = ++this.loading;
    this.el.classList.add('busy');
    try {
      const listing = this.side === 'local' ? await api.localList(path) : await api.filesList(sessionId!, path);
      if (ticket !== this.loading) return false;
      const sameFolder = this.listing?.path === listing.path;
      this.listing = listing;
      if (!keepSelection || !sameFolder) {
        this.selected.clear();
        this.anchor = null;
      } else {
        const paths = new Set(listing.entries.map((entry) => entry.path));
        this.selected = new Set([...this.selected].filter((selected) => paths.has(selected)));
      }
      this.render();
      return true;
    } catch (err) {
      if (ticket !== this.loading) return false;
      this.problem(asAppError(err));
      return false;
    } finally {
      if (ticket === this.loading) this.el.classList.remove('busy');
    }
  }

  refresh(): Promise<boolean> {
    return this.listing ? this.load(this.listing.path, true) : Promise.resolve(false);
  }

  async up(): Promise<void> {
    if (this.listing?.parent === null || this.listing?.parent === undefined) return;
    const from = this.listing.path;
    if (await this.load(this.listing.parent)) {
      // Keep the folder we came from selected, so going back down is one Enter away.
      const came = this.listing!.entries.find((entry) => entry.path === from || from.startsWith(entry.path));
      if (came) this.select(came.path);
    }
  }

  render(): void {
    this.renderSortMarks();
    const listing = this.listing;
    this.pathInput.value = listing?.path ?? '';
    if (listing && this.side === 'local' && listing.path === '') this.pathInput.value = t('files.drives');
    const entries = this.visible();
    this.body.replaceChildren(
      ...entries.map((entry) => {
        const row = el('div', 'row');
        row.setAttribute('role', 'option');
        row.dataset.path = entry.path;
        row.draggable = !mobile; // a long press opens the menu there
        row.setAttribute('aria-selected', String(this.selected.has(entry.path)));
        const glyph = el('span', `glyph ${entry.isDir ? 'dir' : 'file'}`);
        glyph.innerHTML = entry.isDir ? ICONS.folder : ICONS.file;
        const name = el('span', 'name', entry.name);
        if (entry.isLink) {
          const mark = el('span', 'link-mark');
          mark.innerHTML = ICONS.link;
          mark.title = t('files.link');
          name.append(mark);
        }
        const nameCell = el('span', 'cell name-cell');
        nameCell.append(glyph, name);
        row.append(
          nameCell,
          el('span', 'cell size', entry.isDir ? '' : formatBytes(entry.size)),
          el('span', 'cell modified', formatTime(entry.modified)),
          el('span', 'cell perms', formatMode(entry.permissions, entry.isDir)),
        );
        row.title = entry.name;
        if (mobile) {
          const more = el('button', 'icon-btn');
          more.type = 'button';
          more.innerHTML = ICONS.more;
          more.setAttribute('aria-label', t('files.more'));
          more.addEventListener('click', (event) => {
            event.stopPropagation();
            if (!this.selected.has(entry.path)) this.select(entry.path);
            const box = more.getBoundingClientRect();
            this.showContextMenu(box.left, box.top);
          });
          row.append(more);
          row.addEventListener('click', () => this.onTap(entry));
        } else {
          row.addEventListener('mousedown', (event) => this.onRowMouse(event, entry));
          row.addEventListener('dblclick', () => void this.open(entry));
        }
        row.addEventListener('contextmenu', (event) => {
          event.preventDefault();
          if (!this.selected.has(entry.path)) this.select(entry.path);
          this.showContextMenu(event.clientX, event.clientY);
        });
        row.addEventListener('dragstart', (event) => {
          if (!this.selected.has(entry.path)) this.select(entry.path);
          dragFrom = this;
          event.dataTransfer!.effectAllowed = 'copy';
          event.dataTransfer!.setData('text/plain', this.selectedEntries().map((selected) => selected.name).join('\n'));
        });
        row.addEventListener('dragend', () => {
          dragFrom = null;
          this.other().el.classList.remove('drop');
        });
        return row;
      }),
    );
    if (!entries.length && listing) this.body.append(el('p', 'empty', t('files.empty')));
    this.renderStatus();
  }

  private renderStatus(): void {
    const entries = this.visible();
    const selected = this.selectedEntries();
    const bytes = selected.filter((entry) => !entry.isDir).reduce((sum, entry) => sum + entry.size, 0);
    this.status.textContent = selected.length
      ? t('files.selectedCount', { count: selected.length, size: formatBytes(bytes) })
      : t('files.itemCount', { count: entries.length });
    this.transferButton.disabled = !selected.length || !this.other().listing || this.other().busy();
  }

  busy(): boolean {
    return !this.overlay.hidden;
  }

  private syncSelection(): void {
    for (const row of this.body.querySelectorAll<HTMLElement>('.row')) {
      row.setAttribute('aria-selected', String(this.selected.has(row.dataset.path!)));
    }
    this.renderStatus();
    this.other().renderStatus();
  }

  /** Select one entry (or none). */
  select(path: string | null): void {
    this.selected = new Set(path ? [path] : []);
    this.anchor = path;
    this.syncSelection();
    if (path) this.body.querySelector<HTMLElement>(`.row[data-path="${CSS.escape(path)}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  private selectRange(to: string): void {
    const paths = this.visible().map((entry) => entry.path);
    const from = paths.indexOf(this.anchor ?? to);
    const end = paths.indexOf(to);
    const [low, high] = from < end ? [from, end] : [end, from];
    this.selected = new Set(paths.slice(Math.max(0, low), high + 1));
    this.syncSelection();
    this.body.querySelector<HTMLElement>(`.row[data-path="${CSS.escape(to)}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  private onRowMouse(event: MouseEvent, entry: FileEntry): void {
    this.body.focus();
    if (event.button !== 0) return;
    if (event.shiftKey) {
      this.selectRange(entry.path);
    } else if (event.ctrlKey || event.metaKey) {
      if (this.selected.has(entry.path)) this.selected.delete(entry.path);
      else this.selected.add(entry.path);
      this.anchor = entry.path;
      this.syncSelection();
    } else if (!this.selected.has(entry.path)) {
      // A click on a selected row keeps the selection, so it can be dragged as a whole.
      this.select(entry.path);
    }
  }

  /** On a phone a tap opens a folder and picks files; once something is picked it picks folders too. */
  private onTap(entry: FileEntry): void {
    if (entry.isDir && !this.selected.size) return void this.load(entry.path);
    if (!this.selected.delete(entry.path)) this.selected.add(entry.path);
    this.anchor = entry.path;
    this.syncSelection();
  }

  /** Folders open here; files are copied to the other side. */
  async open(entry: FileEntry): Promise<void> {
    if (entry.isDir) await this.load(entry.path);
    else {
      this.select(entry.path);
      await transferSelection(this);
    }
  }

  private onKey(event: KeyboardEvent): void {
    const entries = this.visible();
    const current = entries.findIndex((entry) => entry.path === (this.anchor ?? ''));
    const move = (index: number) => {
      const target = entries[Math.max(0, Math.min(entries.length - 1, index))];
      if (!target) return;
      if (event.shiftKey) this.selectRange(target.path);
      else this.select(target.path);
      if (!event.shiftKey) this.anchor = target.path;
    };
    const ctrl = event.ctrlKey || event.metaKey;
    const handled = () => event.preventDefault();
    switch (event.key) {
      case 'ArrowDown':
        handled();
        return move(current + 1);
      case 'ArrowUp':
        handled();
        return move(current < 0 ? entries.length - 1 : current - 1);
      case 'Home':
        handled();
        return move(0);
      case 'End':
        handled();
        return move(entries.length - 1);
      case 'Enter': {
        handled();
        const chosen = this.selectedEntries();
        if (chosen.length === 1 && chosen[0]!.isDir) void this.load(chosen[0]!.path);
        else if (chosen.length) void transferSelection(this);
        return;
      }
      case 'Backspace':
        handled();
        return void this.up();
      case 'Delete':
        handled();
        return void this.removeSelected();
      case 'F2':
        handled();
        return void this.renameSelected();
      case 'F5':
        handled();
        return void this.refresh();
    }
    if (ctrl && event.key.toLowerCase() === 'a') {
      handled();
      this.selected = new Set(entries.map((entry) => entry.path));
      this.syncSelection();
    } else if (ctrl && event.key.toLowerCase() === 'l') {
      handled();
      this.pathInput.focus();
      this.pathInput.select();
    }
  }

  private showContextMenu(x: number, y: number): void {
    const chosen = this.selectedEntries();
    const one = chosen.length === 1 ? chosen[0]! : null;
    const items: MenuItem[] = [];
    if (one?.isDir) items.push({ label: t('files.open'), run: () => void this.load(one.path) });
    if (one && canPreview(one)) items.push({ label: t('files.preview'), run: () => void preview(one, this.side) });
    if (chosen.length) {
      items.push({
        label: this.side === 'local' ? t('files.uploadTo', { name: host?.name ?? '' }) : t('files.downloadHere'),
        run: () => void transferSelection(this),
        disabled: !this.other().listing || this.other().busy(),
      });
      items.push('separator');
      items.push({ label: t('files.rename'), run: () => void this.renameSelected(), disabled: !one });
      if (this.side === 'remote' && one && host?.protocol !== 's3') items.push({ label: t('files.chmod'), run: () => void this.chmod(one) });
      items.push({ label: t('files.copyPath'), run: () => void copyText(chosen.map((entry) => entry.path).join('\n')) });
      items.push({ label: t('files.delete'), run: () => void this.removeSelected(), danger: true });
      items.push('separator');
    }
    items.push({ label: t('files.newFolder'), run: () => void this.newFolder() });
    items.push({ label: t('files.refresh'), run: () => void this.refresh() });
    showMenu(items, x, y);
  }

  async newFolder(): Promise<void> {
    const listing = this.listing;
    if (!listing || (this.side === 'local' && listing.path === '')) return;
    const name = await ask({
      title: t('files.newFolderTitle'),
      confirm: t('files.create'),
      input: { value: t('files.newFolderName'), check: nameProblem },
    });
    if (name === null) return;
    try {
      if (this.side === 'local') await api.localMkdir(listing.path, name);
      else await api.filesMkdir(sessionId!, join('remote', listing.path, name));
      await this.refresh();
      this.select(this.listing?.entries.find((entry) => entry.name === name)?.path ?? null);
    } catch (err) {
      showError(asAppError(err));
    }
    this.body.focus();
  }

  async renameSelected(): Promise<void> {
    const chosen = this.selectedEntries();
    if (chosen.length !== 1 || !this.listing) return;
    const entry = chosen[0]!;
    const dot = entry.isDir ? -1 : entry.name.lastIndexOf('.');
    const name = await ask({
      title: t('files.renameTitle', { name: entry.name }),
      confirm: t('files.rename'),
      input: {
        value: entry.name,
        // Select the name without its extension, as file managers do.
        select: [0, dot > 0 ? dot : entry.name.length],
        check: (value) =>
          nameProblem(value) ??
          (value !== entry.name && this.listing!.entries.some((other) => other.name === value) ? t('err.file_exists') : null),
      },
    });
    if (name === null || name === entry.name) return this.body.focus();
    try {
      if (this.side === 'local') await api.localRename(entry.path, name);
      else await api.filesRename(sessionId!, entry.path, join('remote', this.listing.path, name));
      await this.refresh();
      this.select(this.listing?.entries.find((other) => other.name === name)?.path ?? null);
    } catch (err) {
      showError(asAppError(err));
    }
    this.body.focus();
  }

  async removeSelected(): Promise<void> {
    const chosen = this.selectedEntries();
    if (!chosen.length) return;
    const where = this.side === 'local' ? t('files.fromComputer') : t('files.fromServer', { name: host?.name ?? '' });
    const sure = await ask({
      title: chosen.length === 1 ? t('files.deleteOne', { name: chosen[0]!.name }) : t('files.deleteMany', { count: chosen.length }),
      text: (chosen.some((entry) => entry.isDir) ? t('files.deleteFolders') : t('files.deleteFiles')) + ' ' + where,
      confirm: t('files.delete'),
      danger: true,
    });
    if (sure === null) return this.body.focus();
    const paths = chosen.map((entry) => entry.path);
    try {
      if (this.side === 'local') await api.localRemove(paths);
      else await api.filesRemove(sessionId!, paths);
    } catch (err) {
      showError(asAppError(err));
    }
    await this.refresh();
    this.body.focus();
  }

  async chmod(entry: FileEntry): Promise<void> {
    const current = (entry.permissions ?? (entry.isDir ? 0o755 : 0o644)).toString(8).padStart(3, '0');
    const value = await ask({
      title: t('files.chmodTitle', { name: entry.name }),
      text: t('files.chmodText'),
      confirm: t('common.save'),
      input: { value: current, check: (text) => (/^[0-7]{3,4}$/.test(text) ? null : t('files.chmodBad')) },
    });
    if (value === null) return this.body.focus();
    try {
      await api.filesChmod(sessionId!, entry.path, parseInt(value, 8));
      await this.refresh();
    } catch (err) {
      showError(asAppError(err));
    }
    this.body.focus();
  }

  // ----- Remote states: connecting, a question, an error -----

  showOverlay(options: {
    title: string;
    text: string;
    code?: string;
    error?: boolean;
    action?: { label: string; danger?: boolean; run: () => void };
  }): void {
    this.card.classList.toggle('error', Boolean(options.error));
    const parts: HTMLElement[] = [el('h3', '', options.title), el('p', '', options.text)];
    if (options.code) parts.push(el('code', '', options.code));
    if (options.action) {
      const action = options.action;
      const button = el('button', `btn primary${action.danger ? ' danger' : ''}`, action.label);
      button.type = 'button';
      button.addEventListener('click', () => {
        button.disabled = true;
        action.run();
      });
      const actions = el('div', 'actions');
      actions.append(button);
      parts.push(actions);
    }
    this.card.replaceChildren(...parts);
    this.overlay.hidden = false;
    this.renderStatus();
    this.other().renderStatus();
  }

  hideOverlay(): void {
    this.overlay.hidden = true;
    this.renderStatus();
    this.other().renderStatus();
  }

  /** A listing failed. A dropped remote session offers to log in again. */
  problem(error: AppError): void {
    if (this.side === 'remote' && ['files_closed', 'ftp_connect', 'remote_timeout'].includes(error.code)) {
      return this.showOverlay({
        title: t('files.disconnected'),
        text: `${messageOf(error)} (${error.detail})`,
        error: true,
        action: { label: t('files.reconnect'), run: () => void connect(false, this.listing?.path) },
      });
    }
    showError(error);
  }
}

let dragFrom: Pane | null = null;
const localPane = new Pane('local', document.querySelector<HTMLElement>('#local')!);
const remotePane = new Pane('remote', document.querySelector<HTMLElement>('#remote')!);
let activePane: Pane = mobile ? remotePane : localPane;

/** On a phone, which pane is shown. */
const sideButtons = [...document.querySelectorAll<HTMLButtonElement>('.sides button')];

function setActive(pane: Pane): void {
  activePane = pane;
  localPane.el.classList.toggle('active', pane === localPane);
  remotePane.el.classList.toggle('active', pane === remotePane);
  for (const button of sideButtons) button.setAttribute('aria-pressed', String(button.dataset.side === pane.side));
}

async function copyText(text: string): Promise<void> {
  await (inApp ? writeText(text) : navigator.clipboard.writeText(text)).catch(() => {});
}

/** Errors outside a pane's own states: shown as a question with only one answer. */
function showError(error: AppError): void {
  void ask({ title: t('files.failed'), text: `${messageOf(error)} (${error.detail})`, confirm: t('files.ok'), single: true }).then(() =>
    activePane.el.querySelector<HTMLElement>('.rows')?.focus(),
  );
}

// ---------- Logging in ----------

function addressOf(target: SshHost): string {
  if (target.protocol === 's3') return target.host;
  return `${target.username}@${target.host}${target.port === DEFAULT_PORTS[target.protocol] ? '' : `:${target.port}`}`;
}

async function connect(trustNew: boolean, path?: string): Promise<void> {
  if (!host) return;
  const target = host;
  const address = addressOf(target);
  remotePane.showOverlay({ title: t('files.connecting'), text: t('files.loggingIn', { address }) });
  if (sessionId) {
    void api.filesClose(sessionId).catch(() => {});
    sessionId = null;
  }
  try {
    const opened = await (target.protocol === 's3' ? api.bucketOpen(target.id) : api.filesOpen(target.id, trustNew));
    sessionId = opened.sessionId;
    remotePane.hideOverlay();
    if (!(await remotePane.load(path ?? opened.home)) && path) await remotePane.load(opened.home);
  } catch (err) {
    const error = asAppError(err);
    const cert = target.protocol === 'ftps';
    if (error.code === 'hostkey_unknown') {
      return remotePane.showOverlay({
        title: cert ? t('files.trustCertTitle') : t('term.trustTitle'),
        text: cert ? t('files.trustCertText', { address }) : t('term.trustText', { address }),
        code: error.detail,
        action: { label: t('term.trust'), run: () => void connect(true, path) },
      });
    }
    if (error.code === 'hostkey_changed') {
      return remotePane.showOverlay({
        title: cert ? t('files.certChangedTitle') : t('term.changedTitle'),
        text: t('term.changedText', { message: messageOf(error), address }),
        code: error.detail,
        error: true,
        action: {
          label: t('term.forget'),
          danger: true,
          run: () =>
            void api
              .forgetHostKey(target.id)
              .then(() => connect(true, path))
              .catch((forgetErr) => remotePane.problem(asAppError(forgetErr))),
        },
      });
    }
    remotePane.showOverlay({
      title: t('term.cannotConnect'),
      text: `${messageOf(error)} (${error.detail})`,
      error: true,
      action: { label: t('term.retry'), run: () => void connect(false, path) },
    });
  }
}

// ---------- Transfers ----------

interface Running {
  id: string | null;
  direction: TransferDirection;
  /** Where the copies go, to refresh that pane when done. */
  targetDir: string;
  row: HTMLLIElement;
  bar: HTMLElement;
  detail: HTMLElement;
  cancel: HTMLButtonElement;
  ended: boolean;
}

const transfers: Running[] = [];

function runningCount(): number {
  return transfers.filter((transfer) => !transfer.ended).length;
}

/** Copy what is selected in `from` into the folder the other pane shows. */
async function transferSelection(from: Pane): Promise<void> {
  const to = from.other();
  const chosen = from.selectedEntries();
  if (!chosen.length || !to.listing || to.busy() || !sessionId) return;
  if (to.side === 'local' && to.listing.path === '') return; // the list of drives holds no files
  const targetDir = to.listing.path;
  const clashes = chosen.filter((entry) => to.listing!.entries.some((existing) => existing.name === entry.name));
  if (clashes.length) {
    const sure = await ask({
      title: clashes.length === 1 ? t('files.replaceOne', { name: clashes[0]!.name }) : t('files.replaceMany', { count: clashes.length }),
      text: t('files.replaceText'),
      confirm: t('files.replace'),
      danger: true,
    });
    if (sure === null) return;
  }
  const direction: TransferDirection = from.side === 'local' ? 'upload' : 'download';
  const items: TransferItem[] = chosen.map((entry) => ({ source: entry.path, target: join(to.side, targetDir, entry.name) }));
  startTransfer(direction, items, targetDir);
}

// ---------- A look at a file (phone) ----------

const PREVIEW_MAX = 20 * 1024 * 1024;
const IMAGE = /\.(png|jpe?g|gif|webp|bmp|avif|ico)$/i;
const TEXT = /\.(txt|md|log|csv|tsv|json|xml|ya?ml|toml|ini|conf|cfg|env|sh|bash|py|js|ts|tsx|jsx|css|html?|php|rb|go|rs|java|kt|c|h|cpp|sql|service|gitignore)$/i;
const previewEl = el('div', 'preview');
previewEl.hidden = true;
document.body.append(previewEl);

function canPreview(entry: FileEntry): boolean {
  return mobile && !entry.isDir && entry.size <= PREVIEW_MAX && (IMAGE.test(entry.name) || TEXT.test(entry.name));
}

function closePreview(): void {
  const image = previewEl.querySelector('img');
  if (image) URL.revokeObjectURL(image.src);
  previewEl.replaceChildren();
  previewEl.hidden = true;
}

async function preview(entry: FileEntry, side: Side): Promise<void> {
  try {
    if (side === 'local') return showPreview(entry.name, await readPreview(entry.path));
    const copy = await previewPath(entry.name);
    startTransfer('download', [{ source: entry.path, target: copy }], '', (done) => {
      if (!done) return dropPicked([copy]);
      void readPreview(copy)
        .then((data) => showPreview(entry.name, data))
        .catch((err) => showError(asAppError(err)))
        .finally(() => dropPicked([copy]));
    });
  } catch (err) {
    showError(asAppError(err));
  }
}

function showPreview(name: string, data: ArrayBuffer): void {
  closePreview();
  const bar = el('header', 'topbar');
  const close = el('button', 'icon-btn');
  close.type = 'button';
  close.innerHTML = ICONS.close;
  close.setAttribute('aria-label', t('common.done'));
  close.addEventListener('click', closePreview);
  bar.append(close, el('strong', '', name));
  let content: HTMLElement;
  if (IMAGE.test(name)) {
    const image = el('img');
    image.alt = name;
    image.src = URL.createObjectURL(new Blob([data]));
    content = image;
  } else {
    // A long log would freeze the page.
    const limit = 512 * 1024;
    content = el('pre', '', new TextDecoder().decode(data.slice(0, limit)) + (data.byteLength > limit ? '\n…' : ''));
  }
  previewEl.append(bar, content);
  previewEl.hidden = false;
}

/** Pick files of the phone and copy them into the remote folder shown. */
async function uploadFromPhone(): Promise<void> {
  const listing = remotePane.listing;
  if (!listing || remotePane.busy() || !sessionId) return;
  let paths: string[] = [];
  try {
    paths = await pickUploads();
  } catch (err) {
    return showError(asAppError(err));
  }
  if (!paths.length) return;
  const clashes = paths.map(baseName).filter((name) => listing.entries.some((entry) => entry.name === name));
  if (clashes.length) {
    const sure = await ask({
      title: clashes.length === 1 ? t('files.replaceOne', { name: clashes[0]! }) : t('files.replaceMany', { count: clashes.length }),
      text: t('files.replaceText'),
      confirm: t('files.replace'),
      danger: true,
    });
    if (sure === null) return dropPicked(paths);
  }
  const items = paths.map((path) => ({ source: path, target: join('remote', listing.path, baseName(path)) }));
  startTransfer('upload', items, listing.path, () => dropPicked(paths));
}

function startTransfer(direction: TransferDirection, items: TransferItem[], targetDir: string, onEnd?: (done: boolean) => void): void {
  const row = el('li', 'transfer');
  const arrow = el('span', 'arrow');
  arrow.innerHTML = direction === 'upload' ? ICONS.upload : ICONS.download;
  arrow.title = direction === 'upload' ? t('files.uploading') : t('files.downloading');
  const label = el('span', 'label', items.length === 1 ? baseName(items[0]!.source) : t('files.itemsLabel', { name: baseName(items[0]!.source), count: items.length - 1 }));
  const track = el('span', 'track');
  const bar = el('span', 'bar');
  track.append(bar);
  const detail = el('span', 'detail', t('files.preparing'));
  const cancel = el('button', 'icon-btn');
  cancel.type = 'button';
  cancel.innerHTML = ICONS.close;
  cancel.title = t('files.cancelTransfer');
  row.append(arrow, label, track, detail, cancel);
  transferList.prepend(row);
  transfersEl.hidden = false;

  const running: Running = { id: null, direction, targetDir, row, bar, detail, cancel, ended: false };
  transfers.push(running);
  cancel.addEventListener('click', () => {
    if (running.id) void api.filesCancel(running.id);
    cancel.disabled = true;
  });

  const onEvent = (event: TransferEvent) => {
    switch (event.kind) {
      case 'progress': {
        const share = event.bytesTotal ? event.bytesDone / event.bytesTotal : event.filesDone / Math.max(1, event.filesTotal);
        bar.style.width = `${Math.round(share * 100)}%`;
        const files = event.filesTotal > 1 ? ` · ${t('files.fileOf', { done: Math.min(event.filesDone + 1, event.filesTotal), total: event.filesTotal })}` : '';
        detail.textContent = `${formatBytes(event.bytesDone)} / ${formatBytes(event.bytesTotal)}${files}`;
        detail.title = event.current;
        return;
      }
      case 'done':
        bar.style.width = '100%';
        return finish('done', t('files.transferDone'));
      case 'cancelled':
        return finish('cancelled', t('files.transferCancelled'));
      case 'failed':
        detail.title = event.error.detail;
        return finish('failed', `${messageOf(event.error)} (${event.error.detail})`);
    }
  };
  const finish = (state: string, text: string) => {
    running.ended = true;
    onEnd?.(state === 'done');
    row.dataset.state = state;
    detail.textContent = text;
    cancel.hidden = true;
    const pane = direction === 'upload' ? remotePane : localPane;
    if (pane.listing?.path === targetDir) void pane.refresh();
  };

  api.filesTransfer(sessionId!, direction, items, onEvent).then(
    (id) => {
      running.id = id;
      if (cancel.disabled) void api.filesCancel(id);
    },
    (err) => onEvent({ kind: 'failed', error: asAppError(err) }),
  );
}

function clearFinished(): void {
  for (const transfer of transfers.filter((transfer) => transfer.ended)) {
    transfer.row.remove();
    transfers.splice(transfers.indexOf(transfer), 1);
  }
  transfersEl.hidden = transfers.length === 0;
}

// ---------- Window ----------

async function closeWindow(): Promise<void> {
  const count = runningCount();
  if (count > 0) {
    const sure = await ask({
      title: t('files.closeTitle'),
      text: t('files.closeText', { count }),
      confirm: t('files.closeConfirm'),
      danger: true,
    });
    if (sure === null) return;
  }
  if (sessionId) await api.filesClose(sessionId).catch(() => {});
  leavePage();
}

function relabelAll(): void {
  applyI18n();
  localPane.relabel();
  remotePane.relabel();
  localPane.render();
  remotePane.render();
  for (const transfer of transfers) transfer.cancel.title = t('files.cancelTransfer');
}

async function init(): Promise<void> {
  applyI18n();
  onLangChange(relabelAll);
  setActive(activePane);
  for (const button of sideButtons) button.addEventListener('click', () => setActive(button.dataset.side === 'local' ? localPane : remotePane));
  document.querySelector('#clear-transfers')!.addEventListener('click', clearFinished);
  showHidden.addEventListener('change', () => {
    try {
      localStorage.setItem('awan-drive.showHidden', showHidden.checked ? '1' : '');
    } catch {
      // not remembered, but applied
    }
    localPane.render();
    remotePane.render();
  });
  try {
    showHidden.checked = localStorage.getItem('awan-drive.showHidden') === '1';
  } catch {
    // storage can be unavailable
  }

  document.addEventListener('mousedown', (event) => {
    if (!menuEl.contains(event.target as Node)) hideMenu();
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && !menuEl.hidden) hideMenu();
    // Tab moves between the two lists while neither the path nor a question has focus.
    if (event.key === 'Tab' && modal.hidden && (event.target as HTMLElement).classList.contains('rows')) {
      event.preventDefault();
      activePane.other().el.querySelector<HTMLElement>('.rows')!.focus();
    }
  });
  addEventListener('resize', hideMenu);
  addEventListener('blur', hideMenu);

  onBack(() => {
    // Back closes what lies on top, then clears the selection, then goes up, then leaves.
    if (!previewEl.hidden) return closePreview();
    if (!menuEl.hidden) return hideMenu();
    if (!modal.hidden) return (modalNo.hidden ? modalYes : modalNo).click();
    if (activePane.selected.size) return activePane.select(null);
    if (activePane === localPane && !localPane.listing?.parent) return setActive(remotePane);
    if (activePane.listing?.parent && !activePane.busy()) return void activePane.up().then(() => activePane.select(null));
    void closeWindow();
  });
  if (inApp && !mobile) {
    void getCurrentWindow().onCloseRequested((event) => {
      event.preventDefault();
      void closeWindow();
    });
  }

  const params = new URLSearchParams(location.search);
  const hostId = params.get('host');
  const bucketId = params.get('bucket');
  const hosts = await api.listHosts().catch(() => [] as SshHost[]);
  host = hosts.find((candidate) => candidate.id === hostId) ?? null;
  if (bucketId) {
    const bucket = (await api.listDrives().catch(() => [])).find((candidate) => candidate.id === bucketId);
    // A bucket is browsed like a server that needs no more questions.
    if (bucket) {
      const address = bucket.prefix ? `${bucket.bucket}/${bucket.prefix}` : bucket.bucket;
      host = { id: bucket.id, name: bucket.name, host: address, port: 443, username: '', auth: { method: 'password' }, protocol: 's3', source: 'app', readOnly: false };
    }
  }
  // The browser preview has no saved hosts: show a made-up one.
  if (!host && !inApp) {
    host = { id: 'demo', name: 'server-kantor', host: '203.0.113.10', port: 22, username: 'deploy', auth: { method: 'password' }, protocol: 'ssh', source: 'app', readOnly: false };
  }
  const kind = document.querySelector<HTMLElement>('#host-kind')!;
  if (host) {
    document.title = `${host.name} — Awan Drive`;
    document.querySelector('#host-name')!.textContent = host.name;
    document.querySelector('#host-address')!.textContent = addressOf(host);
    kind.textContent = host.protocol === 'ssh' ? 'SFTP' : host.protocol.toUpperCase();
    kind.classList.toggle('warn', host.protocol === 'ftp');
    if (host.protocol === 'ftp') kind.title = t('hosts.unencrypted');
    remotePane.relabel();
    for (const button of sideButtons) if (button.dataset.side === 'remote') button.textContent = host.name;
  }

  void localPane.load(await api.localHome().catch(() => '/'));
  if (host) {
    void connect(false);
  } else {
    remotePane.showOverlay({ title: t('term.cannotConnect'), text: t('err.host_not_found'), error: true });
  }
  if (!mobile) localPane.el.querySelector<HTMLElement>('.rows')!.focus();
}

void init();
