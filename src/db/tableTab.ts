/** A table tab: its rows (paged, sorted, filtered, editable), its structure, and its SQL. */
import { api, asAppError, type CellJson, type CellValue, type ColumnInfo, type Relation, type ResultSet, type Structure, type TableInfo } from '../api.ts';
import { open as pickFile, save as pickSaveFile } from '@tauri-apps/plugin-dialog';
import { formatBytes } from '../format.ts';
import { t } from '../i18n.ts';
import { openDesigner } from './designer.ts';
import { exportRows, importCsv } from './files.ts';
import { addCondition, askFilter, conditionSql, type Condition, type Operator } from './filter.ts';
import { askLongText, askRows } from './rowTools.ts';
import { engine, relations, sessionId, setTx, tables, tx } from './session.ts';
import { activate, addTab, openTabs, type Tab } from './tabs.ts';
import { tableKey, tableTitle } from './tree.ts';
import { ask, button, cellNode, cellText, copy, el, errorText, fail, grid, modalForm, showMenu, toast, type MenuItem } from './ui.ts';

/** Rows on one page of a table. */
const PAGE = 100;

export type TableView = 'data' | 'structure' | 'source';

/** `rows` shows only the rows that match a condition. */
export function openTable(table: TableInfo, view: TableView = 'data', rows: string | null = null): void {
  const key = tableKey(table);
  const existing = openTabs.find((tab) => tab.kind === 'table' && tab.key === key);
  if (existing) {
    activate(existing);
    const shown = existing as Tab & { show?: (view: TableView) => void; only?: (filter: string) => void };
    if (rows !== null) shown.only?.(rows);
    else shown.show?.(view);
    return;
  }
  const ref = { schema: table.schema, name: table.name };
  const page = el('div', 'page');

  // Toolbar: Data/Structure, then the data tools.
  const bar = el('div', 'page-bar');
  const switchEl = el('div', 'segmented');
  const dataButton = button(t('dbw.data'), 'seg', () => show('data'));
  const structureButton = button(t('dbw.structure'), 'seg', () => show('structure'));
  const sourceButton = button(t('dbw.source'), 'seg', () => show('source'));
  switchEl.append(dataButton, structureButton, sourceButton);
  const filterInput = el('input', 'filter wide');
  filterInput.type = 'search';
  filterInput.placeholder = t('dbw.filterPlaceholder');
  filterInput.spellcheck = false;
  filterInput.autocomplete = 'off';
  const filterButton = button(t('dbw.filterButton'), 'btn small', () => void chooseFilter());
  const filesButton = button(`${t('dbw.files')} ▾`, 'btn small', () => {
    const { left, bottom } = filesButton.getBoundingClientRect();
    showMenu(left, bottom + 4, [
      { label: t('dbw.export'), run: () => void exportRows({ kind: 'table', table: ref, filter, orderBy, descending }, table.name) },
      { label: t('dbw.importCsv'), disabled: table.isView, run: () => void importCsv(table) },
    ]);
  });
  const refreshButton = button(t('dbw.refresh'), 'btn small', () => void reload());
  const addButton = button(t('dbw.addRow'), 'btn small', () => void addRow());
  const pasteButton = button(t('dbw.pasteRows'), 'btn small', () => void pasteRows(''));
  const deleteButton = button(t('dbw.deleteRows'), 'btn small danger-text', () => void deleteRows());
  const prevButton = button('‹', 'btn small', () => void loadPage(offset - PAGE));
  const nextButton = button('›', 'btn small', () => void loadPage(offset + PAGE));
  prevButton.setAttribute('aria-label', t('dbw.prevPage'));
  nextButton.setAttribute('aria-label', t('dbw.nextPage'));
  const pageLabel = el('span', 'muted page-label');
  const dataTools = el('div', 'tools');
  dataTools.append(filterInput, filterButton, refreshButton, addButton, pasteButton, deleteButton, filesButton, el('span', 'spacer'), pageLabel, prevButton, nextButton);
  const designButton = button(t('dbw.design'), 'btn small', () => void openDesigner(table));
  designButton.hidden = table.isView;
  bar.append(switchEl, designButton, dataTools);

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
  let filter: string | null = rows;
  filterInput.value = rows ?? '';
  /** What the filter dialog had last. */
  const conditions = { all: true, conditions: [] as Condition[] };
  let current: TableView = view;
  const selected = new Set<number>();
  let anchor = -1;

  const keyColumns = () => structure?.columns.filter((column) => column.primaryKey).map((column) => column.name) ?? [];
  const editable = () => !table.isView && keyColumns().length > 0;

  function syncTools(): void {
    dataButton.classList.toggle('on', current === 'data');
    structureButton.classList.toggle('on', current === 'structure');
    sourceButton.classList.toggle('on', current === 'source');
    dataTools.hidden = current !== 'data';
    addButton.disabled = pasteButton.disabled = table.isView;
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

  function show(next: TableView): void {
    current = next;
    syncTools();
    if (next === 'structure') renderStructure();
    else if (next === 'source') void loadSource();
    else renderData();
  }

  async function loadStructure(): Promise<void> {
    if (!sessionId) return;
    structure = await api.dbStructure(sessionId, ref);
  }

  async function loadSource(): Promise<void> {
    if (!sessionId) return;
    try {
      const sql = await api.dbSource(sessionId, table);
      if (current !== 'source') return;
      const wrap = el('div', 'source');
      wrap.append(button(t('dbw.copySql'), 'btn small', () => void copy(sql)), el('pre', 'sql', sql));
      body.replaceChildren(wrap);
    } catch (err) {
      body.replaceChildren(el('p', 'error pad', errorText(asAppError(err))));
    }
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
    if (current === 'source') {
      await loadSource();
    } else if (current === 'structure') {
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
        { label: t('dbw.editLong'), run: () => void editLong(row, column, value), disabled: !canEdit || columnIndex < 0 || (value !== null && !textValue) || isBinary(column) },
        { label: t('dbw.editRow'), run: () => void editRow(row), disabled: !canEdit },
        ...(selected.size > 1
          ? [{ label: t('dbw.fillColumn', { column, count: selected.size }), run: () => void fillColumn(column), disabled: !canEdit || columnIndex < 0 || isBinary(column) }]
          : []),
        ...(columnIndex >= 0 && (isBinary(column) || (value !== null && !textValue))
          ? [
              null,
              { label: t('dbw.loadFile'), run: () => void loadFile(row, column), disabled: !canEdit },
              { label: t('dbw.saveFile'), run: () => void saveFile(row, column), disabled: value === null || rowKey(row) === null || keyColumns().length === 0 },
            ]
          : []),
        ...(columnIndex >= 0 && (value === null || textValue) && !isBinary(column)
          ? [
              null,
              { label: t('dbw.onlyThis'), run: () => narrow(column, value === null ? 'null' : '=', value ?? '') },
              { label: t('dbw.allButThis'), run: () => narrow(column, value === null ? 'filled' : '<>', value ?? '') },
            ]
          : []),
        ...follow(row, column),
        null,
        { label: t('dbw.copyValue'), run: () => void copy(value === undefined ? '' : cellText(value)), disabled: columnIndex < 0 },
        { label: t('dbw.copyRow'), run: () => void copy(row.map(cellText).join('\t')) },
        null,
        { label: t('dbw.addRow'), run: () => void addRow(), disabled: table.isView },
        { label: t('dbw.duplicateRow'), run: () => void addRow(row), disabled: table.isView },
        { label: t('dbw.deleteSelected', { count: selected.size }), run: () => void deleteRows(), disabled: !editable() || selected.size === 0, danger: true },
      ]);
    });
    tbody.tabIndex = 0;
    tbody.addEventListener('paste', (event) => {
      if ((event.target as HTMLElement).closest('input') || table.isView) return;
      event.preventDefault();
      void pasteRows(event.clipboardData?.getData('text/plain') ?? '');
    });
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

  function applyFilter(next: string | null): void {
    filter = next || null;
    filterInput.value = filter ?? '';
    void loadPage(0);
  }

  async function chooseFilter(): Promise<void> {
    try {
      if (!structure) await loadStructure();
    } catch (err) {
      return fail(err);
    }
    const next = await askFilter(engine, structure?.columns ?? [], conditions);
    if (next !== undefined) applyFilter(next);
  }

  function narrow(column: string, operator: Operator, value: string): void {
    applyFilter(addCondition(filter, conditionSql(engine, structure?.columns ?? [], { column, operator, value })));
  }

  /** The way to the rows this one refers to, and to those that refer to it. */
  function follow(row: CellJson[], column: string): (MenuItem | null)[] {
    const jump = (relation: Relation, back: boolean): MenuItem[] => {
      const [from, to] = back ? [relation.refColumns, relation.columns] : [relation.columns, relation.refColumns];
      const other = back ? relation.table : relation.refTable;
      const target = tables.find((each) => tableKey(each) === tableKey(other));
      const values = from.map((name) => row[result?.columns.indexOf(name) ?? -1]);
      if (!target || !values.every((value) => typeof value === 'string') || from.some(isBinary)) return [];
      const label = t(back ? 'dbw.rowsReferring' : 'dbw.rowReferred', { table: tableTitle(other), columns: relation.columns.join(', ') });
      return [
        {
          label,
          run: () => {
            const run = async () => {
              // The other table's column types decide how values are written.
              const { columns } = await api.dbStructure(sessionId!, other);
              openTable(target, 'data', to.map((name, index) => conditionSql(engine, columns, { column: name, operator: '=', value: values[index] as string })).join(' AND '));
            };
            run().catch(fail);
          },
        },
      ];
    };
    const forward = relations.filter((each) => tableKey(each.table) === key && each.columns.includes(column)).flatMap((each) => jump(each, false));
    const back = relations.filter((each) => tableKey(each.refTable) === key && each.refColumns.includes(column)).flatMap((each) => jump(each, true));
    const all = [...forward, ...back.slice(0, 8)];
    return all.length ? [null, ...all] : [];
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
    if (isBinary(column)) return toast(t('dbw.binaryReadOnly'), 'warn');
    // One line would lose the others.
    if (value !== null && (value.includes('\n') || value.length > 300)) return void editLong(row, column, value);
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

  /** Bytes, whatever the server shows for them (PostgreSQL spells bytea as text). */
  function isBinary(column: string): boolean {
    return /blob|binary|bytea/i.test(columnInfo(column)?.dataType ?? '');
  }

  async function editLong(row: CellJson[], column: string, value: CellJson | undefined): Promise<void> {
    const before = typeof value === 'string' ? value : '';
    const after = await askLongText(column, before);
    if (after !== undefined && (after !== before || value === null)) await saveCell(row, column, after);
  }

  /** Run a change, say where it went, and show the rows again. */
  async function change(run: (session: string) => Promise<typeof tx>): Promise<void> {
    if (!sessionId) return;
    try {
      setTx(await run(sessionId));
      changed();
      await loadPage(offset);
    } catch (err) {
      fail(err);
    }
  }

  async function fillColumn(column: string): Promise<void> {
    const info = columnInfo(column);
    const keys = [...selected].map((index) => result?.rows[index]).flatMap((row) => (row ? [rowKey(row)] : [])).filter((key): key is CellValue[] => key !== null);
    if (!info || keys.length === 0) return;
    const input = el('textarea', 'row-input');
    input.rows = 2;
    const line = el('label', 'check-field');
    const none = el('input');
    none.type = 'checkbox';
    none.addEventListener('change', () => (input.disabled = none.checked));
    line.append(none, el('span', '', 'NULL'));
    const title = t('dbw.fillColumn', { column, count: keys.length });
    if (!(await ask({ title, confirm: t('common.save'), fields: [input, ...(info.nullable ? [line] : [])] }))) return;
    await change((session) => api.dbUpdateMany(session, ref, keys, [{ column, value: none.checked ? null : input.value }]));
  }

  async function pasteRows(text: string): Promise<void> {
    if (!sessionId || table.isView) return;
    try {
      if (!structure) await loadStructure();
    } catch (err) {
      return fail(err);
    }
    const columns = (structure?.columns ?? []).filter((column) => !/generated/i.test(column.extra.replace(/default_generated/i, '')));
    const pasted = await askRows(t('dbw.pasteTitle', { table: tableTitle(table) }), columns, text);
    if (pasted) await change((session) => api.dbInsertMany(session, ref, pasted.columns, pasted.rows));
  }

  async function loadFile(row: CellJson[], column: string): Promise<void> {
    const key = rowKey(row);
    try {
      const path = await pickFile({ title: t('dbw.loadFile'), multiple: false, directory: false });
      if (key && typeof path === 'string') await change((session) => api.dbLoadCell(session, ref, key, column, path));
    } catch (err) {
      fail(err);
    }
  }

  async function saveFile(row: CellJson[], column: string): Promise<void> {
    const key = rowKey(row);
    if (!sessionId || !key) return;
    try {
      const path = await pickSaveFile({ title: t('dbw.saveFile'), defaultPath: `${table.name}-${column}.bin` });
      if (!path) return;
      toast(t('dbw.savedFile', { size: formatBytes(await api.dbSaveCell(sessionId, ref, key, column, path)) }));
    } catch (err) {
      fail(err);
    }
  }

  /** The row form: one line per column with its value, or NULL, or (new rows) the default. */
  function rowFields(values: Map<string, CellJson> | null, from: Map<string, CellJson> | null = null): { fields: HTMLElement[]; read: () => CellValue[] | string } {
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
      const binary = original !== undefined && original !== null && (typeof original !== 'string' || isBinary(column.name));
      if (!values) {
        mode.append(new Option(t('dbw.modeDefault'), 'default'));
        const automatic = column.default !== null || /auto_increment|identity|generated/i.test(column.extra) || (engine === 'sqlite' && column.primaryKey);
        mode.value = automatic ? 'default' : 'value';
        input.placeholder = column.default ?? '';
        const copied = from?.get(column.name);
        // The copy gets its own number; bytes cannot be typed here, so they stay behind.
        if (copied !== undefined && !(automatic && column.primaryKey) && !/generated/i.test(column.extra.replace(/default_generated/i, ''))) {
          if (copied === null && column.nullable) mode.value = 'null';
          else if (typeof copied === 'string' && !isBinary(column.name)) [mode.value, input.value] = ['value', copied];
        }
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

  /** The form for a new row, filled from `like` when duplicating. */
  async function addRow(like?: CellJson[]): Promise<void> {
    if (!sessionId || table.isView) return;
    try {
      if (!structure) await loadStructure();
    } catch (err) {
      return fail(err);
    }
    const from = like && result ? new Map(result.columns.map((column, index): [string, CellJson] => [column, like[index] ?? null])) : null;
    const { fields, read } = rowFields(null, from);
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
  Object.assign(tab, {
    show,
    only(next: string) {
      current = 'data';
      applyFilter(next);
    },
  });
  syncTools();
  if (view !== 'data') {
    void reload().then(() => show(view));
  } else {
    void loadPage(0);
  }
}

/** After a change: say where it went. */
function changed(): void {
  if (tx.safeMode) toast(t('dbw.changedSafe', { count: tx.pending }));
  else toast(t('dbw.changedSaved'));
}
