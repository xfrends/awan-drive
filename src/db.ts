/**
 * A database window: the databases and tables of one connection on the left, tabs on the right.
 * A table tab shows the table's rows (paged, sorted, filtered, editable when it has a primary
 * key) or its structure; a query tab runs SQL. In safe mode every change waits in a transaction
 * until Commit or Rollback in the top bar.
 */
import { getCurrentWindow } from '@tauri-apps/api/window';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import {
  api,
  asAppError,
  DB_PORTS,
  ENGINE_NAMES,
  type AppError,
  type CellJson,
  type CellValue,
  type ColumnInfo,
  type DbConnection,
  type Engine,
  type ResultSet,
  type Structure,
  type TableInfo,
  type TxState,
} from './api.ts';
import { formatBytes } from './format.ts';
import { applyI18n, t } from './i18n.ts';
import { messageOf } from './messages.ts';

const inApp = '__TAURI_INTERNALS__' in window;
/** Rows on one page of a table. */
const PAGE = 100;

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const databaseSelect = $<HTMLSelectElement>('#database');
const tableFilter = $<HTMLInputElement>('#table-filter');
const tableList = $<HTMLUListElement>('#tables');
const tablesEmpty = $('#tables-empty');
const tabsEl = $('#tabs');
const pagesEl = $('#pages');
const welcome = $('#welcome');
const safeInput = $<HTMLInputElement>('#safe-mode');
const txBar = $('#tx-bar');
const txText = $('#tx-text');
const toastEl = $('#toast');
const menuEl = $('#menu');
const stateEl = $('#state');

const modal = $('#modal');
const modalForm = modal.querySelector('form')!;
const modalTitle = $('#modal-title');
const modalText = $('#modal-text');
const modalFields = $('#modal-fields');
const modalError = $('#modal-error');
const modalYes = $<HTMLButtonElement>('#modal-yes');
const modalNo = $<HTMLButtonElement>('#modal-no');

let connection: DbConnection | null = null;
let sessionId: string | null = null;
let engine: Engine = 'mysql';
let tables: TableInfo[] = [];
let tx: TxState = { safeMode: true, open: false, pending: 0 };

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = '', text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text; // textContent everywhere: data comes from the server
  return node;
}

function button(label: string, className: string, action: () => void): HTMLButtonElement {
  const node = el('button', className, label);
  node.type = 'button';
  node.addEventListener('click', action);
  return node;
}

function errorText(error: AppError): string {
  return error.code === 'db_error' ? error.detail : `${messageOf(error)} (${error.detail})`;
}

let toastTimer = 0;
function toast(text: string, kind: 'error' | 'ok' | 'warn' = 'ok'): void {
  toastEl.textContent = text;
  toastEl.className = `toast ${kind}`;
  toastEl.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toastEl.hidden = true), kind === 'error' ? 9000 : 4000);
}

function fail(err: unknown): void {
  toast(errorText(asAppError(err)), 'error');
}

// ---------- Questions and forms ----------

interface Question {
  title: string;
  text?: string;
  confirm: string;
  danger?: boolean;
  /** Form fields put in the card; `check` reads them and returns a problem or null. */
  fields?: HTMLElement[];
  check?: () => string | null;
}

function ask(question: Question): Promise<boolean> {
  hideMenu();
  modalTitle.textContent = question.title;
  modalText.textContent = question.text ?? '';
  modalText.hidden = !question.text;
  modalFields.replaceChildren(...(question.fields ?? []));
  modalFields.hidden = !question.fields;
  modalError.hidden = true;
  modalYes.textContent = question.confirm;
  modalYes.classList.toggle('danger', Boolean(question.danger));
  modal.hidden = false;
  const first = modalFields.querySelector<HTMLElement>('input:not(:disabled), textarea:not(:disabled)');
  (first ?? modalYes).focus();
  return new Promise((resolve) => {
    const finish = (value: boolean) => {
      modal.hidden = true;
      modalForm.onsubmit = null;
      modalNo.onclick = null;
      modal.onkeydown = null;
      resolve(value);
    };
    modalForm.onsubmit = (event) => {
      event.preventDefault();
      const problem = question.check?.() ?? null;
      if (problem) {
        modalError.textContent = problem;
        modalError.hidden = false;
        return;
      }
      finish(true);
    };
    modalNo.onclick = () => finish(false);
    modal.onkeydown = (event) => {
      if (event.key === 'Escape') finish(false);
    };
  });
}

// ---------- Right-click menu ----------

interface MenuItem {
  label: string;
  run: () => void;
  disabled?: boolean;
  danger?: boolean;
}

function showMenu(x: number, y: number, items: (MenuItem | null)[]): void {
  menuEl.replaceChildren(
    ...items.map((item) => {
      if (!item) return el('hr');
      const node = button(item.label, item.danger ? 'danger' : '', () => {
        hideMenu();
        item.run();
      });
      node.disabled = Boolean(item.disabled);
      return node;
    }),
  );
  menuEl.hidden = false;
  const { width, height } = menuEl.getBoundingClientRect();
  menuEl.style.left = `${Math.min(x, innerWidth - width - 4)}px`;
  menuEl.style.top = `${Math.min(y, innerHeight - height - 4)}px`;
}

function hideMenu(): void {
  menuEl.hidden = true;
}

async function copy(text: string): Promise<void> {
  await (inApp ? writeText(text) : navigator.clipboard.writeText(text)).catch(() => {});
}

// ---------- Transaction state ----------

function setTx(next: TxState): void {
  tx = next;
  safeInput.checked = tx.safeMode;
  txBar.hidden = !tx.open;
  txText.textContent = tx.pending > 0 ? t('dbw.pending', { count: tx.pending }) : t('dbw.txOpen');
  document.body.classList.toggle('unsafe', !tx.safeMode);
}

async function finishTx(commit: boolean): Promise<void> {
  if (!sessionId) return;
  if (!commit && tx.pending > 0) {
    const sure = await ask({ title: t('dbw.rollbackTitle'), text: t('dbw.rollbackText', { count: tx.pending }), confirm: t('dbw.rollback'), danger: true });
    if (!sure) return;
  }
  try {
    setTx(commit ? await api.dbCommit(sessionId) : await api.dbRollback(sessionId));
    toast(commit ? t('dbw.committed') : t('dbw.rolledBack'));
    for (const tab of openTabs) if (tab.kind === 'table') void tab.reload();
  } catch (err) {
    fail(err);
  }
}

async function toggleSafeMode(): Promise<void> {
  if (!sessionId) return;
  const on = safeInput.checked;
  if (!on) {
    const sure = await ask({ title: t('dbw.unsafeTitle'), text: t('dbw.unsafeText'), confirm: t('dbw.unsafeConfirm'), danger: true });
    if (!sure) return setTx(tx);
  }
  try {
    setTx(await api.dbSafeMode(sessionId, on));
  } catch (err) {
    setTx(tx);
    fail(err);
  }
}

// ---------- Values ----------

function cellText(value: CellJson): string {
  if (value === null) return 'NULL';
  if (typeof value === 'string') return value;
  return `${t('dbw.binary')} · ${formatBytes(value.binary)}`;
}

function cellNode(value: CellJson): HTMLTableCellElement {
  const td = el('td');
  if (value === null) {
    td.append(el('span', 'null', 'NULL'));
  } else if (typeof value === 'string') {
    td.textContent = value.length > 300 ? `${value.slice(0, 300)}…` : value;
    if (value.length > 40 || value.includes('\n')) td.title = value.slice(0, 2000);
  } else {
    td.append(el('span', 'binary', cellText(value)));
    td.title = `0x${value.hex}${value.binary > value.hex.length / 2 ? '…' : ''}`;
  }
  return td;
}

/** A results grid; `onCell` makes the rows interactive (table tabs). */
function grid(result: ResultSet, head?: (th: HTMLTableCellElement, column: string) => void): HTMLTableElement {
  const table = el('table', 'grid');
  const thead = el('thead');
  const headRow = el('tr');
  headRow.append(el('th', 'num', '#'));
  for (const column of result.columns) {
    const th = el('th', '', column);
    head?.(th, column);
    headRow.append(th);
  }
  thead.append(headRow);
  const tbody = el('tbody');
  result.rows.forEach((row, index) => {
    const tr = el('tr');
    tr.dataset.index = String(index);
    tr.append(el('td', 'num', String(index + 1)));
    for (const value of row) tr.append(cellNode(value));
    tbody.append(tr);
  });
  table.append(thead, tbody);
  return table;
}

// ---------- Tabs ----------

interface Tab {
  kind: 'table' | 'query';
  key: string;
  tabEl: HTMLElement;
  page: HTMLElement;
  title: string;
  reload(): Promise<void>;
  close(): void;
}

const openTabs: Tab[] = [];
let activeTab: Tab | null = null;

function activate(tab: Tab | null): void {
  activeTab = tab;
  for (const other of openTabs) {
    const on = other === tab;
    other.tabEl.classList.toggle('active', on);
    other.tabEl.setAttribute('aria-selected', String(on));
    other.page.hidden = !on;
  }
  welcome.hidden = tab !== null;
  for (const item of tableList.children) {
    (item as HTMLElement).classList.toggle('active', tab?.kind === 'table' && (item as HTMLElement).dataset.key === tab.key);
  }
}

function addTab(tab: Omit<Tab, 'tabEl' | 'close'>, icon: string): Tab {
  const tabEl = el('div', 'tab');
  tabEl.setAttribute('role', 'tab');
  const label = el('span', 'tab-label', tab.title);
  const iconEl = el('span', 'tab-icon', icon);
  const closeButton = button('×', 'tab-close', () => full.close());
  closeButton.setAttribute('aria-label', t('dbw.closeTab'));
  tabEl.append(iconEl, label, closeButton);
  tabEl.title = tab.title;
  tabEl.addEventListener('mousedown', (event) => {
    if (event.button === 1) {
      event.preventDefault();
      full.close();
    } else if (event.button === 0 && event.target !== closeButton) {
      activate(full);
    }
  });
  const full: Tab = {
    ...tab,
    tabEl,
    close() {
      const index = openTabs.indexOf(full);
      if (index < 0) return;
      openTabs.splice(index, 1);
      tabEl.remove();
      tab.page.remove();
      if (activeTab === full) activate(openTabs[Math.min(index, openTabs.length - 1)] ?? null);
    },
  };
  tabsEl.insertBefore(tabEl, $('#new-query'));
  pagesEl.append(tab.page);
  openTabs.push(full);
  activate(full);
  return full;
}

function tableKey(table: TableInfo): string {
  return `${table.schema}\u0000${table.name}`;
}

function tableTitle(table: TableInfo): string {
  // PostgreSQL schemas other than public are worth naming; MariaDB's schema is the database.
  return engine === 'postgres' && table.schema !== 'public' ? `${table.schema}.${table.name}` : table.name;
}

// ---------- Table tab ----------

function openTable(table: TableInfo, view: 'data' | 'structure' = 'data'): void {
  const key = tableKey(table);
  const existing = openTabs.find((tab) => tab.kind === 'table' && tab.key === key);
  if (existing) {
    activate(existing);
    (existing as Tab & { show?: (view: 'data' | 'structure') => void }).show?.(view);
    return;
  }
  const ref = { schema: table.schema, name: table.name };
  const page = el('div', 'page');

  // Toolbar: Data/Structure, then the data tools.
  const bar = el('div', 'page-bar');
  const switchEl = el('div', 'segmented');
  const dataButton = button(t('dbw.data'), 'seg', () => show('data'));
  const structureButton = button(t('dbw.structure'), 'seg', () => show('structure'));
  switchEl.append(dataButton, structureButton);
  const filterInput = el('input', 'filter wide');
  filterInput.type = 'search';
  filterInput.placeholder = t('dbw.filterPlaceholder');
  filterInput.spellcheck = false;
  filterInput.autocomplete = 'off';
  const refreshButton = button(t('dbw.refresh'), 'btn small', () => void reload());
  const addButton = button(t('dbw.addRow'), 'btn small', () => void addRow());
  const deleteButton = button(t('dbw.deleteRows'), 'btn small danger-text', () => void deleteRows());
  const prevButton = button('‹', 'btn small', () => void loadPage(offset - PAGE));
  const nextButton = button('›', 'btn small', () => void loadPage(offset + PAGE));
  prevButton.setAttribute('aria-label', t('dbw.prevPage'));
  nextButton.setAttribute('aria-label', t('dbw.nextPage'));
  const pageLabel = el('span', 'muted page-label');
  const dataTools = el('div', 'tools');
  dataTools.append(filterInput, refreshButton, addButton, deleteButton, el('span', 'spacer'), pageLabel, prevButton, nextButton);
  bar.append(switchEl, dataTools);

  const notice = el('p', 'notice');
  notice.hidden = true;
  const body = el('div', 'page-body');
  const status = el('div', 'page-status muted');
  page.append(bar, notice, body, status);

  let structure: Structure | null = null;
  let result: ResultSet | null = null;
  let offset = 0;
  let orderBy: string | null = null;
  let descending = false;
  let filter: string | null = null;
  let current: 'data' | 'structure' = view;
  const selected = new Set<number>();
  let anchor = -1;

  const keyColumns = () => structure?.columns.filter((column) => column.primaryKey).map((column) => column.name) ?? [];
  const editable = () => !table.isView && keyColumns().length > 0;

  function syncTools(): void {
    dataButton.classList.toggle('on', current === 'data');
    structureButton.classList.toggle('on', current === 'structure');
    dataTools.hidden = current !== 'data';
    addButton.disabled = table.isView;
    deleteButton.disabled = !editable() || selected.size === 0;
    prevButton.disabled = offset === 0;
    nextButton.disabled = !result?.truncated;
    pageLabel.textContent = result
      ? result.rows.length
        ? t('dbw.rowsRange', { from: offset + 1, to: offset + result.rows.length })
        : t('dbw.noRows')
      : '';
    notice.hidden = current !== 'data' || !structure || editable() || table.isView;
    notice.textContent = t('dbw.noKey');
    if (table.isView && current === 'data') {
      notice.hidden = false;
      notice.textContent = t('dbw.viewReadOnly');
    }
  }

  function show(next: 'data' | 'structure'): void {
    current = next;
    syncTools();
    if (next === 'structure') renderStructure();
    else renderData();
  }

  async function loadStructure(): Promise<void> {
    if (!sessionId) return;
    structure = await api.dbStructure(sessionId, ref);
  }

  async function loadPage(nextOffset: number): Promise<void> {
    if (!sessionId) return;
    const started = performance.now();
    status.textContent = t('dbw.loading');
    try {
      if (!structure) await loadStructure();
      result = await api.dbRows(sessionId, ref, Math.max(0, nextOffset), PAGE, orderBy, descending, filter);
      offset = Math.max(0, nextOffset);
      selected.clear();
      anchor = -1;
      status.textContent = t('dbw.loaded', { ms: Math.round(performance.now() - started) });
    } catch (err) {
      status.textContent = '';
      body.replaceChildren(el('p', 'error pad', errorText(asAppError(err))));
      result = null;
      syncTools();
      return;
    }
    if (current === 'data') renderData();
    syncTools();
  }

  async function reload(): Promise<void> {
    structure = null;
    if (current === 'structure') {
      try {
        await loadStructure();
        renderStructure();
      } catch (err) {
        body.replaceChildren(el('p', 'error pad', errorText(asAppError(err))));
      }
      syncTools();
    } else {
      await loadPage(offset);
    }
  }

  function renderStructure(): void {
    if (!structure) {
      void reload();
      return;
    }
    const columns = el('table', 'grid structure');
    const head = el('tr');
    for (const label of [t('dbw.colName'), t('dbw.colType'), t('dbw.colNull'), t('dbw.colDefault'), t('dbw.colKey'), t('dbw.colExtra')]) {
      head.append(el('th', '', label));
    }
    const thead = el('thead');
    thead.append(head);
    const tbody = el('tbody');
    for (const column of structure.columns) {
      const tr = el('tr');
      tr.append(
        el('td', 'strong', column.name),
        el('td', 'mono', column.dataType),
        el('td', '', column.nullable ? t('dbw.yes') : t('dbw.no')),
        column.default === null ? cellNode(null) : el('td', 'mono', column.default),
        el('td', column.primaryKey ? 'key' : '', column.primaryKey ? 'PRIMARY' : ''),
        el('td', 'muted', column.extra),
      );
      tbody.append(tr);
    }
    columns.append(thead, tbody);
    const indexes = el('div', 'indexes');
    indexes.append(el('h4', '', t('dbw.indexes')));
    if (structure.indexes.length === 0) indexes.append(el('p', 'muted', t('dbw.noIndexes')));
    for (const index of structure.indexes) {
      const row = el('div', 'index');
      row.append(el('strong', '', index.name), el('code', '', index.definition));
      indexes.append(row);
    }
    body.replaceChildren(columns, indexes);
  }

  function rowKey(row: CellJson[]): CellValue[] | null {
    if (!result) return null;
    const key: CellValue[] = [];
    for (const column of keyColumns()) {
      const value = row[result.columns.indexOf(column)] ?? null;
      if (value !== null && typeof value !== 'string') return null; // a binary key: leave it alone
      key.push({ column, value });
    }
    return key;
  }

  function columnInfo(name: string): ColumnInfo | undefined {
    return structure?.columns.find((column) => column.name === name);
  }

  function renderData(): void {
    if (!result) {
      void loadPage(offset);
      return;
    }
    const current = result;
    const gridEl = grid(current, (th, column) => {
      th.classList.add('sortable');
      if (column === orderBy) th.classList.add(descending ? 'desc' : 'asc');
      if (columnInfo(column)?.primaryKey) th.classList.add('pk');
      th.title = columnInfo(column)?.dataType ?? '';
      th.addEventListener('click', () => {
        if (orderBy !== column) [orderBy, descending] = [column, false];
        else if (!descending) descending = true;
        else [orderBy, descending] = [null, false];
        void loadPage(0);
      });
    });
    const tbody = gridEl.tBodies[0]!;
    const paint = () => {
      for (const tr of tbody.rows) tr.classList.toggle('selected', selected.has(Number(tr.dataset.index)));
      syncTools();
    };
    tbody.addEventListener('mousedown', (event) => {
      const tr = (event.target as HTMLElement).closest('tr');
      if (!tr || (event.target as HTMLElement).closest('input')) return;
      const index = Number(tr.dataset.index);
      if (event.button === 2 && selected.has(index)) return;
      if (event.shiftKey && anchor >= 0) {
        if (!(event.ctrlKey || event.metaKey)) selected.clear();
        for (let i = Math.min(anchor, index); i <= Math.max(anchor, index); i++) selected.add(i);
      } else if (event.ctrlKey || event.metaKey) {
        if (selected.has(index)) selected.delete(index);
        else selected.add(index);
        anchor = index;
      } else {
        selected.clear();
        selected.add(index);
        anchor = index;
      }
      paint();
    });
    tbody.addEventListener('dblclick', (event) => {
      const td = (event.target as HTMLElement).closest('td');
      if (!td || td.classList.contains('num')) return;
      editCell(td);
    });
    tbody.addEventListener('contextmenu', (event) => {
      event.preventDefault();
      const td = (event.target as HTMLElement).closest('td');
      const tr = (event.target as HTMLElement).closest('tr');
      const row = tr ? current.rows[Number(tr.dataset.index)] : undefined;
      if (!td || !row) return;
      const columnIndex = td.cellIndex - 1;
      const column = current.columns[columnIndex] ?? '';
      const value = columnIndex >= 0 ? row[columnIndex] : undefined;
      const canEdit = editable() && rowKey(row) !== null;
      const textValue = typeof value === 'string';
      showMenu(event.clientX, event.clientY, [
        { label: t('dbw.editCell'), run: () => editCell(td), disabled: !canEdit || columnIndex < 0 || (value !== null && !textValue) },
        { label: t('dbw.setNull'), run: () => void saveCell(row, column, null), disabled: !canEdit || columnIndex < 0 || value === null || columnInfo(column)?.nullable === false },
        { label: t('dbw.editRow'), run: () => void editRow(row), disabled: !canEdit },
        null,
        { label: t('dbw.copyValue'), run: () => void copy(value === undefined ? '' : cellText(value)), disabled: columnIndex < 0 },
        { label: t('dbw.copyRow'), run: () => void copy(row.map(cellText).join('\t')) },
        null,
        { label: t('dbw.addRow'), run: () => void addRow(), disabled: table.isView },
        { label: t('dbw.deleteSelected', { count: selected.size }), run: () => void deleteRows(), disabled: !editable() || selected.size === 0, danger: true },
      ]);
    });
    tbody.tabIndex = 0;
    tbody.addEventListener('keydown', (event) => {
      if (event.key === 'Delete' && selected.size > 0 && editable()) void deleteRows();
      if (event.key.toLowerCase() === 'a' && (event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        current.rows.forEach((_, index) => selected.add(index));
        paint();
      }
    });
    const wrap = el('div', 'grid-wrap');
    wrap.append(gridEl);
    if (current.rows.length === 0) wrap.append(el('p', 'muted pad', filter ? t('dbw.noMatch') : t('dbw.empty')));
    body.replaceChildren(wrap);
    paint();
  }

  /** Inline editing of one cell: Enter saves, Escape cancels. */
  function editCell(td: HTMLTableCellElement): void {
    if (!result || !editable()) {
      if (!editable()) toast(table.isView ? t('dbw.viewReadOnly') : t('dbw.noKey'), 'warn');
      return;
    }
    const row = result.rows[Number((td.parentElement as HTMLElement).dataset.index)];
    const column = result.columns[td.cellIndex - 1];
    if (!row || column === undefined) return;
    const value = row[td.cellIndex - 1] ?? null;
    if (value !== null && typeof value !== 'string') return toast(t('dbw.binaryReadOnly'), 'warn');
    if (!rowKey(row)) return;
    const input = el('input', 'cell-input');
    input.value = value ?? '';
    input.placeholder = value === null ? 'NULL' : '';
    td.replaceChildren(input);
    td.classList.add('editing');
    input.focus();
    input.select();
    let done = false;
    const finish = (save: boolean) => {
      if (done) return;
      done = true;
      if (save && input.value !== (value ?? '')) void saveCell(row, column, input.value);
      else renderData();
    };
    input.addEventListener('keydown', (event) => {
      event.stopPropagation();
      if (event.key === 'Enter') finish(true);
      if (event.key === 'Escape') finish(false);
    });
    input.addEventListener('blur', () => finish(false));
  }

  async function saveCell(row: CellJson[], column: string, value: string | null): Promise<void> {
    const key = rowKey(row);
    if (!sessionId || !key) return;
    try {
      setTx(await api.dbUpdate(sessionId, ref, key, [{ column, value }]));
      changed();
      await loadPage(offset);
    } catch (err) {
      fail(err);
      renderData();
    }
  }

  /** The row form: one line per column with its value, or NULL, or (new rows) the default. */
  function rowFields(values: Map<string, CellJson> | null): { fields: HTMLElement[]; read: () => CellValue[] | string } {
    const lines: { column: ColumnInfo; input: HTMLTextAreaElement; mode: HTMLSelectElement; original: CellJson | undefined }[] = [];
    const fields = (structure?.columns ?? []).map((column) => {
      const line = el('label', 'row-field');
      const name = el('span', 'row-name');
      name.append(el('strong', '', column.name), el('small', 'muted', ` ${column.dataType}${column.primaryKey ? ' · PK' : ''}`));
      const input = el('textarea', 'row-input');
      input.rows = 1;
      input.spellcheck = false;
      const mode = el('select', 'row-mode');
      mode.append(new Option(t('dbw.modeValue'), 'value'));
      if (column.nullable) mode.append(new Option('NULL', 'null'));
      const original = values?.get(column.name);
      const binary = original !== undefined && original !== null && typeof original !== 'string';
      if (!values) {
        mode.append(new Option(t('dbw.modeDefault'), 'default'));
        const automatic = column.default !== null || /auto_increment|identity|generated/i.test(column.extra) || (engine === 'sqlite' && column.primaryKey);
        mode.value = automatic ? 'default' : 'value';
        input.placeholder = column.default ?? '';
      } else if (binary) {
        mode.replaceChildren(new Option(t('dbw.modeKeep'), 'keep'));
        input.value = cellText(original);
      } else {
        mode.value = original === null ? 'null' : 'value';
        input.value = original ?? '';
      }
      const sync = () => (input.disabled = mode.value !== 'value');
      mode.addEventListener('change', () => {
        sync();
        if (mode.value === 'value') input.focus();
      });
      sync();
      input.addEventListener('keydown', (event) => {
        // Enter saves the form; Shift+Enter makes a new line.
        if (event.key === 'Enter' && !event.shiftKey) {
          event.preventDefault();
          modalForm.requestSubmit();
        }
      });
      line.append(name, input, mode);
      lines.push({ column, input, mode, original });
      return line;
    });
    const read = (): CellValue[] | string => {
      const out: CellValue[] = [];
      for (const { column, input, mode, original } of lines) {
        if (mode.value === 'default' || mode.value === 'keep') continue;
        const value = mode.value === 'null' ? null : input.value;
        if (values && value === original) continue; // unchanged
        if (value === '' && !values && !column.nullable && column.default === null && !/char|text|clob|string/i.test(column.dataType)) {
          return t('dbw.needValue', { column: column.name });
        }
        out.push({ column: column.name, value });
      }
      return out;
    };
    return { fields, read };
  }

  async function addRow(): Promise<void> {
    if (!sessionId || table.isView) return;
    try {
      if (!structure) await loadStructure();
    } catch (err) {
      return fail(err);
    }
    const { fields, read } = rowFields(null);
    let values: CellValue[] = [];
    const sure = await ask({
      title: t('dbw.addRowTitle', { table: tableTitle(table) }),
      confirm: t('dbw.insert'),
      fields,
      check: () => {
        const out = read();
        if (typeof out === 'string') return out;
        values = out;
        return null;
      },
    });
    if (!sure) return;
    try {
      setTx(await api.dbInsert(sessionId, ref, values));
      changed();
      await loadPage(offset);
    } catch (err) {
      fail(err);
    }
  }

  async function editRow(row: CellJson[]): Promise<void> {
    const key = rowKey(row);
    if (!sessionId || !result || !key) return;
    const current = new Map(result.columns.map((column, index): [string, CellJson] => [column, row[index] ?? null]));
    const { fields, read } = rowFields(current);
    let values: CellValue[] = [];
    const sure = await ask({
      title: t('dbw.editRowTitle', { table: tableTitle(table) }),
      confirm: t('common.save'),
      fields,
      check: () => {
        const out = read();
        if (typeof out === 'string') return out;
        values = out;
        return null;
      },
    });
    if (!sure || values.length === 0) return;
    try {
      setTx(await api.dbUpdate(sessionId, ref, key, values));
      changed();
      await loadPage(offset);
    } catch (err) {
      fail(err);
    }
  }

  async function deleteRows(): Promise<void> {
    if (!sessionId || !result || !editable() || selected.size === 0) return;
    const rows = [...selected].map((index) => result!.rows[index]).filter((row): row is CellJson[] => row !== undefined);
    const keys = rows.map(rowKey).filter((key): key is CellValue[] => key !== null);
    const sure = await ask({
      title: t('dbw.deleteTitle', { count: keys.length }),
      text: tx.safeMode ? t('dbw.deleteSafe') : t('dbw.deleteNow'),
      confirm: t('dbw.delete'),
      danger: true,
    });
    if (!sure) return;
    try {
      setTx(await api.dbDeleteRows(sessionId, ref, keys));
      changed();
      await loadPage(offset);
    } catch (err) {
      fail(err);
    }
  }

  filterInput.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      filter = filterInput.value.trim() || null;
      void loadPage(0);
    }
    if (event.key === 'Escape' && filterInput.value) {
      filterInput.value = '';
      filter = null;
      void loadPage(0);
    }
  });

  const tab = addTab({ kind: 'table', key, page, title: tableTitle(table), reload }, table.isView ? '◇' : '▦');
  Object.assign(tab, { show });
  syncTools();
  if (view === 'structure') {
    void reload().then(() => show('structure'));
  } else {
    void loadPage(0);
  }
}

/** After a change: say where it went. */
function changed(): void {
  if (tx.safeMode) toast(t('dbw.changedSafe', { count: tx.pending }));
  else toast(t('dbw.changedSaved'));
}

// ---------- Query tab ----------

/** Where each statement of `sql` starts and ends (on `;` outside quotes and comments). */
function statementRanges(sql: string): [number, number][] {
  const ranges: [number, number][] = [];
  let start = 0;
  let i = 0;
  while (i < sql.length) {
    const c = sql[i];
    const next = sql[i + 1];
    if (c === "'" || c === '"' || c === '`') {
      i++;
      while (i < sql.length && sql[i] !== c) i += sql[i] === '\\' && c === "'" ? 2 : 1;
      i++;
    } else if ((c === '-' && next === '-') || c === '#') {
      while (i < sql.length && sql[i] !== '\n') i++;
    } else if (c === '/' && next === '*') {
      const end = sql.indexOf('*/', i + 2);
      i = end < 0 ? sql.length : end + 2;
    } else if (c === '$') {
      const tag = /^\$[A-Za-z_]*\$/.exec(sql.slice(i));
      if (tag) {
        const end = sql.indexOf(tag[0], i + tag[0].length);
        i = end < 0 ? sql.length : end + tag[0].length;
      } else {
        i++;
      }
    } else if (c === ';') {
      ranges.push([start, i + 1]);
      start = i + 1;
      i++;
    } else {
      i++;
    }
  }
  if (start < sql.length) ranges.push([start, sql.length]);
  return ranges.filter(([from, to]) => sql.slice(from, to).replace(/;$/, '').trim() !== '');
}

/** SQL without its leading comments, to read the first word. */
function stripComments(sql: string): string {
  return sql.replace(/^(\s*(--[^\n]*\n?|#[^\n]*\n?|\/\*[\s\S]*?\*\/))*/, '');
}

let queryCount = 0;

function openQuery(sql = ''): void {
  queryCount += 1;
  const page = el('div', 'page query');
  const bar = el('div', 'page-bar');
  const runButton = button(t('dbw.run'), 'btn small primary', () => void run(false));
  const runAllButton = button(t('dbw.runAll'), 'btn small', () => void run(true));
  runButton.title = 'Ctrl+Enter';
  runAllButton.title = 'Ctrl+Shift+Enter';
  const hint = el('span', 'muted', t('dbw.runHint'));
  bar.append(runButton, runAllButton, el('span', 'spacer'), hint);
  const editor = el('textarea', 'editor');
  editor.spellcheck = false;
  editor.value = sql;
  editor.placeholder = t('dbw.queryPlaceholder');
  const splitter = el('div', 'splitter');
  const output = el('div', 'output');
  const status = el('div', 'page-status muted');
  page.append(bar, editor, splitter, output, status);

  let running = false;

  /** The selection, or the statement the cursor is in (or right after), or everything. */
  function pick(all: boolean): string {
    const text = editor.value;
    if (all) return text;
    if (editor.selectionStart !== editor.selectionEnd) return text.slice(editor.selectionStart, editor.selectionEnd);
    const cursor = editor.selectionStart;
    const ranges = statementRanges(text);
    const found =
      ranges.find(([from, to]) => cursor >= from && cursor < to) ??
      [...ranges].reverse().find(([, to]) => to <= cursor) ??
      ranges[0];
    return found ? text.slice(found[0], found[1]) : '';
  }

  async function run(all: boolean): Promise<void> {
    const sql = pick(all).trim();
    if (!sessionId || running || !sql) return;
    // MariaDB cannot roll back CREATE, ALTER or DROP: say so before safe mode is relied on.
    const ddl = statementRanges(sql).some(([from, to]) => /^\s*(create|alter|drop|truncate|rename)\b/i.test(stripComments(sql.slice(from, to))));
    if (engine === 'mysql' && tx.safeMode && ddl) {
      const sure = await ask({ title: t('dbw.ddlTitle'), text: t(tx.pending > 0 ? 'dbw.ddlPending' : 'dbw.ddlText', { count: tx.pending }), confirm: t('dbw.run'), danger: true });
      if (!sure) return;
    }
    running = true;
    runButton.disabled = runAllButton.disabled = true;
    status.textContent = t('dbw.running');
    try {
      const outcome = await api.dbQuery(sessionId, sql);
      setTx(outcome.tx);
      const blocks = outcome.results.map((result) => {
        if (result.columns.length === 0) {
          return el('p', 'affected', t('dbw.affected', { count: result.rowsAffected ?? 0 }));
        }
        const wrap = el('div', 'grid-wrap');
        wrap.append(grid(result));
        if (result.rows.length === 0) wrap.append(el('p', 'muted pad', t('dbw.noRows')));
        const block = el('div', 'result');
        const caption = el('p', 'muted caption', result.truncated ? t('dbw.truncated', { count: result.rows.length }) : t('dbw.rowCount', { count: result.rows.length }));
        block.append(caption, wrap);
        return block;
      });
      output.replaceChildren(...(blocks.length ? blocks : [el('p', 'affected', t('dbw.done'))]));
      status.textContent = t('dbw.ranIn', { ms: outcome.elapsedMs });
      if (outcome.implicitCommit) toast(t('dbw.implicitCommit'), 'warn');
      else if (outcome.tx.open && outcome.tx.safeMode && outcome.tx.pending > 0) status.textContent += ` · ${t('dbw.pending', { count: outcome.tx.pending })}`;
      // Tables may have come or gone.
      if (/\b(create|drop|alter|rename)\b/i.test(sql)) void loadTables();
    } catch (err) {
      output.replaceChildren(el('pre', 'query-error', errorText(asAppError(err))));
      status.textContent = '';
    } finally {
      running = false;
      runButton.disabled = runAllButton.disabled = false;
    }
  }

  editor.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void run(event.shiftKey);
    }
    // Tab indents instead of leaving the editor.
    if (event.key === 'Tab' && !event.shiftKey && editor.selectionStart === editor.selectionEnd) {
      event.preventDefault();
      editor.setRangeText('  ', editor.selectionStart, editor.selectionEnd, 'end');
    }
  });

  // Drag the line between the editor and the results.
  splitter.addEventListener('pointerdown', (event) => {
    splitter.setPointerCapture(event.pointerId);
    const top = editor.getBoundingClientRect().top;
    const move = (moveEvent: PointerEvent) => {
      editor.style.height = `${Math.max(60, Math.min(moveEvent.clientY - top, page.clientHeight - 120))}px`;
    };
    splitter.addEventListener('pointermove', move);
    splitter.addEventListener('pointerup', () => splitter.removeEventListener('pointermove', move), { once: true });
  });

  addTab({ kind: 'query', key: `q${queryCount}`, page, title: `SQL ${queryCount}`, reload: async () => {} }, '⌘');
  editor.focus();
}

// ---------- Tables on the left ----------

function renderTables(): void {
  const words = tableFilter.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const shown = tables.filter((table) => words.every((word) => tableTitle(table).toLowerCase().includes(word)));
  tablesEmpty.hidden = shown.length > 0;
  tablesEmpty.textContent = tables.length ? t('dbw.noTableMatch') : t('dbw.noTables');
  tableList.replaceChildren(
    ...shown.map((table) => {
      const item = el('li', 'table-item');
      item.setAttribute('role', 'option');
      item.dataset.key = tableKey(table);
      item.append(el('span', 'table-icon', table.isView ? '◇' : '▦'), el('span', 'table-name', tableTitle(table)));
      item.title = table.isView ? t('dbw.view') : t('dbw.table');
      item.classList.toggle('active', activeTab?.kind === 'table' && activeTab.key === item.dataset.key);
      item.addEventListener('click', () => openTable(table));
      item.addEventListener('contextmenu', (event) => {
        event.preventDefault();
        const name = engine === 'postgres' ? `"${table.schema}"."${table.name}"` : engine === 'mysql' ? `\`${table.name}\`` : `"${table.name}"`;
        showMenu(event.clientX, event.clientY, [
          { label: t('dbw.data'), run: () => openTable(table, 'data') },
          { label: t('dbw.structure'), run: () => openTable(table, 'structure') },
          null,
          { label: t('dbw.selectQuery'), run: () => openQuery(`SELECT * FROM ${name} LIMIT 100;`) },
          { label: t('dbw.copyName'), run: () => void copy(table.name) },
        ]);
      });
      return item;
    }),
  );
}

async function loadTables(): Promise<void> {
  if (!sessionId) return;
  try {
    tables = await api.dbTables(sessionId, databaseSelect.value);
  } catch (err) {
    tables = [];
    fail(err);
  }
  renderTables();
}

async function switchDatabase(): Promise<void> {
  if (!sessionId) return;
  const previous = databaseSelect.dataset.current ?? '';
  try {
    await api.dbUse(sessionId, databaseSelect.value);
    databaseSelect.dataset.current = databaseSelect.value;
    // Tabs of the other database's tables no longer apply.
    for (const tab of [...openTabs]) if (tab.kind === 'table') tab.close();
    await loadTables();
  } catch (err) {
    databaseSelect.value = previous;
    fail(err);
  }
}

// ---------- Connecting ----------

function showState(state: { title: string; text?: string; code?: string; action?: { label: string; danger?: boolean; run: () => void } } | null): void {
  stateEl.hidden = state === null;
  if (!state) return;
  $('#state-title').textContent = state.title;
  $('#state-text').textContent = state.text ?? '';
  const code = $('#state-code');
  code.textContent = state.code ?? '';
  code.hidden = !state.code;
  const action = $<HTMLButtonElement>('#state-action');
  action.hidden = !state.action;
  if (state.action) {
    action.textContent = state.action.label;
    action.classList.toggle('danger', Boolean(state.action.danger));
    action.onclick = state.action.run;
  }
}

function addressOf(target: DbConnection): string {
  if (target.engine === 'sqlite') return target.path;
  return `${target.username}@${target.host}${target.port === DB_PORTS[target.engine] ? '' : `:${target.port}`}`;
}

async function connect(trustNew: boolean): Promise<void> {
  if (!connection) return;
  const target = connection;
  showState({ title: t('files.connecting'), text: t('dbw.connectingTo', { address: addressOf(target) }) });
  try {
    const opened = await api.dbOpen(target.id, trustNew);
    sessionId = opened.sessionId;
    engine = opened.engine;
    setTx(opened.tx);
    $('#db-address').textContent = `${addressOf(target)} · ${opened.serverVersion}`;
    const databases = opened.databases.length ? opened.databases : [opened.current ?? ''];
    databaseSelect.replaceChildren(...databases.map((name) => new Option(name || t('dbw.noDatabase'), name)));
    if (opened.current) databaseSelect.value = opened.current;
    databaseSelect.dataset.current = databaseSelect.value;
    databaseSelect.disabled = engine === 'sqlite' && databases.length < 2;
    showState(null);
    await loadTables();
  } catch (err) {
    const error = asAppError(err);
    if (error.code === 'hostkey_unknown') {
      return showState({
        title: t('term.trustTitle'),
        text: t('dbw.trustText'),
        code: error.detail,
        action: { label: t('term.trust'), run: () => void connect(true) },
      });
    }
    if (error.code === 'hostkey_changed') {
      return showState({
        title: t('term.changedTitle'),
        text: t('dbw.changedText'),
        code: error.detail,
        action: { label: t('term.retry'), run: () => void connect(false) },
      });
    }
    showState({
      title: t('term.cannotConnect'),
      text: errorText(error),
      action: { label: t('term.retry'), run: () => void connect(false) },
    });
  }
}

async function closeWindow(): Promise<void> {
  if (tx.pending > 0) {
    const sure = await ask({ title: t('dbw.closeTitle'), text: t('dbw.closeText', { count: tx.pending }), confirm: t('dbw.closeConfirm'), danger: true });
    if (!sure) return;
  }
  if (sessionId) await api.dbClose(sessionId).catch(() => {});
  if (inApp) void getCurrentWindow().destroy();
  else window.close();
}

async function init(): Promise<void> {
  applyI18n();
  safeInput.addEventListener('change', () => void toggleSafeMode());
  $('#tx-commit').addEventListener('click', () => void finishTx(true));
  $('#tx-rollback').addEventListener('click', () => void finishTx(false));
  $('#new-query').addEventListener('click', () => openQuery());
  tableFilter.addEventListener('input', renderTables);
  databaseSelect.addEventListener('change', () => void switchDatabase());
  addEventListener('mousedown', (event) => {
    if (!menuEl.contains(event.target as Node)) hideMenu();
  });
  addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && !menuEl.hidden) hideMenu();
    const ctrl = event.ctrlKey || event.metaKey;
    if (ctrl && event.key.toLowerCase() === 't' && modal.hidden) {
      event.preventDefault();
      openQuery();
    }
    if (ctrl && event.key.toLowerCase() === 'w' && activeTab && modal.hidden) {
      event.preventDefault();
      activeTab.close();
    }
    if (event.key === 'F5' && activeTab && modal.hidden) {
      event.preventDefault();
      void activeTab.reload();
    }
  });
  addEventListener('resize', hideMenu);
  addEventListener('blur', hideMenu);
  if (inApp) {
    void getCurrentWindow().onCloseRequested((event) => {
      event.preventDefault();
      void closeWindow();
    });
  }

  const id = new URLSearchParams(location.search).get('id');
  const all = await api.dbList().catch(() => [] as DbConnection[]);
  connection = all.find((candidate) => candidate.id === id) ?? (inApp ? null : (all[0] ?? null));
  if (!connection) {
    showState({ title: t('term.cannotConnect'), text: t('err.db_not_found') });
    return;
  }
  document.title = `${connection.name} — Awan Drive`;
  $('#db-name').textContent = connection.name;
  $('#db-kind').textContent = ENGINE_NAMES[connection.engine];
  await connect(false);
}

void init();
