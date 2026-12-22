/** The left side: the database in use and its tables, and what can be done with them. */
import { api, type ObjectInfo, type ObjectKind, type TableInfo, type TableRef } from '../api.ts';
import { t } from '../i18n.ts';
import { applyChange, askName, selectField, textField } from './change.ts';
import { openDesigner } from './designer.ts';
import { ICONS, KIND_LABELS, objectKey, objectKinds, objectMenu, objectOfView, openObject } from './objectTab.ts';
import { openQuery } from './queryTab.ts';
import { engine, objects, sessionId, setRelations, setTables, tables } from './session.ts';
import { openDiagram } from './diagram.ts';
import { dumpDatabase, exportRows, importCsv, runSqlFile } from './files.ts';
import { openProcesses } from './processesTab.ts';
import { openTable } from './tableTab.ts';
import { activeTab, openTabs } from './tabs.ts';
import { $, ask, button, copy, el, fail, showMenu, type MenuItem } from './ui.ts';
import { refreshCompletion } from './sqlEditor.ts';
import { openUsers } from './usersTab.ts';

const databaseSelect = $<HTMLSelectElement>('#database');
const databaseMenu = $<HTMLButtonElement>('#database-menu');
const newTable = $<HTMLButtonElement>('#new-table');
const tableFilter = $<HTMLInputElement>('#table-filter');
const tableList = $<HTMLUListElement>('#tables');
const tablesEmpty = $('#tables-empty');

/** Tables picked with Ctrl or Shift, by key: the menu then acts on all of them. */
const picked = new Set<string>();
let anchor = '';
/** Groups folded away. */
const folded = new Set<string>();

export function tableKey(table: TableRef): string {
  return `${table.schema}\u0000${table.name}`;
}

export function tableTitle(table: TableRef): string {
  // PostgreSQL schemas other than public are worth naming; MariaDB's schema is the database.
  return engine === 'postgres' && table.schema !== 'public' ? `${table.schema}.${table.name}` : table.name;
}

/** The schema new tables go to. */
export function defaultSchema(): string {
  return engine === 'postgres' ? 'public' : databaseSelect.value;
}

export function markActive(): void {
  for (const item of tableList.children as HTMLCollectionOf<HTMLElement>) {
    item.classList.toggle('active', activeTab !== null && activeTab.key !== '' && activeTab.key === item.dataset.key);
    item.classList.toggle('picked', picked.has(item.dataset.key ?? ''));
  }
}

function shownTables(): TableInfo[] {
  const words = tableFilter.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  return tables.filter((table) => words.every((word) => tableTitle(table).toLowerCase().includes(word)));
}

function pick(table: TableInfo, event: MouseEvent): void {
  const key = tableKey(table);
  if (event.shiftKey && anchor) {
    const keys = shownTables().map(tableKey);
    const [from, to] = [keys.indexOf(anchor), keys.indexOf(key)].sort((a, b) => a - b) as [number, number];
    for (const each of keys.slice(Math.max(0, from), to + 1)) picked.add(each);
  } else if (picked.has(key)) {
    picked.delete(key);
  } else {
    picked.add(key);
    anchor = key;
  }
  markActive();
}

function group(id: string, label: string, items: HTMLElement[], add: (() => void) | null): HTMLElement[] {
  const head = el('li', 'tree-group');
  const fold = button(`${folded.has(id) ? '▸' : '▾'} ${label} (${items.length})`, 'group-name', () => {
    if (!folded.delete(id)) folded.add(id);
    renderTables();
  });
  fold.setAttribute('aria-expanded', String(!folded.has(id)));
  head.append(fold);
  if (add) {
    const plus = button('+', 'group-add', add);
    plus.title = t('dbw.newOf', { kind: label });
    plus.setAttribute('aria-label', plus.title);
    head.append(plus);
  }
  return [head, ...(folded.has(id) ? [] : items)];
}

function tableItem(table: TableInfo): HTMLElement {
  const item = el('li', 'table-item');
  item.setAttribute('role', 'option');
  item.dataset.key = tableKey(table);
  item.append(el('span', 'table-icon', table.isView ? ICONS[objectOfView(table.schema, table.name).kind] : '▦'), el('span', 'table-name', tableTitle(table)));
  item.title = table.isView ? t('dbw.view') : t('dbw.table');
  item.addEventListener('click', (event) => {
    if (event.ctrlKey || event.metaKey || event.shiftKey) return pick(table, event);
    picked.clear();
    anchor = tableKey(table);
    openTable(table);
    markActive();
  });
  item.addEventListener('contextmenu', (event) => {
    event.preventDefault();
    if (!picked.has(tableKey(table))) {
      picked.clear();
      markActive();
    }
    const many = shownTables().filter((each) => picked.has(tableKey(each)));
    showMenu(event.clientX, event.clientY, many.length > 1 ? manyMenu(many) : tableMenu(table));
  });
  return item;
}

function objectItem(object: ObjectInfo): HTMLElement {
  const item = el('li', 'table-item');
  item.setAttribute('role', 'option');
  item.dataset.key = objectKey(object);
  item.append(el('span', 'table-icon', ICONS[object.kind]), el('span', 'table-name', tableTitle(object)));
  // Overloads share a name; triggers of different tables may too.
  if (object.detail) {
    item.append(el('span', 'table-detail', object.kind === 'trigger' ? object.detail : `(${object.detail})`));
    item.title = object.detail;
  }
  item.addEventListener('click', () => openObject(object, object.kind));
  item.addEventListener('contextmenu', (event) => {
    event.preventDefault();
    showMenu(event.clientX, event.clientY, objectMenu(object));
  });
  return item;
}

function renderTables(): void {
  const shown = shownTables();
  const words = tableFilter.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const others = objects.filter((object) => words.every((word) => tableTitle(object).toLowerCase().includes(word)));
  tablesEmpty.hidden = shown.length > 0 || others.length > 0;
  tablesEmpty.textContent = tables.length || objects.length ? t('dbw.noTableMatch') : t('dbw.noTables');
  const groups = databaseSelect.value ? group('tables', t('dbw.tables'), shown.filter((table) => !table.isView).map(tableItem), () => void openDesigner(null)) : [];
  const addOf = (kind: ObjectKind) => () => openObject(null, kind);
  for (const kind of databaseSelect.value ? objectKinds() : []) {
    const isView = kind === 'view' || kind === 'materializedView';
    const items = isView
      ? shown.filter((table) => table.isView && objectOfView(table.schema, table.name).kind === kind).map(tableItem)
      : others.filter((object) => object.kind === kind).map(objectItem);
    if (items.length || !words.length) groups.push(...group(kind, KIND_LABELS[kind](), items, addOf(kind)));
  }
  tableList.replaceChildren(...groups);
  markActive();
}

function tableMenu(table: TableInfo): (MenuItem | null)[] {
  const name = engine === 'postgres' ? `"${table.schema}"."${table.name}"` : engine === 'mysql' ? `\`${table.name}\`` : `"${table.name}"`;
  if (table.isView) {
    return [
      { label: t('dbw.data'), run: () => openTable(table, 'data') },
      { label: t('dbw.structure'), run: () => openTable(table, 'structure') },
      { label: t('dbw.selectQuery'), run: () => openQuery(`SELECT * FROM ${name} LIMIT 100;`) },
      { label: t('dbw.copyName'), run: () => void copy(table.name) },
      { label: t('dbw.export'), run: () => exportTable(table) },
      null,
      ...objectMenu(objectOfView(table.schema, table.name)),
    ];
  }
  return [
    { label: t('dbw.data'), run: () => openTable(table, 'data') },
    { label: t('dbw.structure'), run: () => openTable(table, 'structure') },
    { label: t('dbw.source'), run: () => openTable(table, 'source') },
    { label: t('dbw.designTable'), run: () => void openDesigner(table) },
    null,
    { label: t('dbw.selectQuery'), run: () => openQuery(`SELECT * FROM ${name} LIMIT 100;`) },
    { label: t('dbw.copyName'), run: () => void copy(table.name) },
    null,
    { label: t('dbw.export'), run: () => exportTable(table) },
    { label: t('dbw.importCsv'), run: () => void importCsv(table) },
    null,
    { label: t('dbw.renameTable'), run: () => void renameTable(table) },
    { label: t('dbw.duplicate'), run: () => void duplicate(table) },
    { label: t('dbw.emptyTable'), danger: true, run: () => void emptyTables([table]) },
    { label: t('dbw.dropTable'), danger: true, run: () => void dropTables([table]) },
  ];
}

function manyMenu(many: TableInfo[]): (MenuItem | null)[] {
  const count = many.length;
  // A materialized view is not dropped like a view.
  const odd = many.some((table) => table.isView && objectOfView(table.schema, table.name).kind !== 'view');
  return [
    { label: t('dbw.emptyMany', { count }), danger: true, disabled: many.some((table) => table.isView), run: () => void emptyTables(many) },
    { label: t('dbw.dropMany', { count }), danger: true, disabled: odd, run: () => void dropTables(many) },
  ];
}

const refOf = ({ schema, name }: TableInfo): TableRef => ({ schema, name });

function exportTable(table: TableInfo): void {
  void exportRows({ kind: 'table', table: refOf(table), filter: null, orderBy: null, descending: false }, table.name);
}

async function renameTable(table: TableInfo): Promise<void> {
  const newName = await askName(t('dbw.renameTitle', { name: table.name }), table.name);
  if (!newName || newName === table.name) return;
  const done = await applyChange({ kind: 'renameTable', table: refOf(table), newName }, { title: t('dbw.renameTitle', { name: table.name }), confirm: t('dbw.rename') });
  if (done) await loadTables();
}

async function duplicate(table: TableInfo): Promise<void> {
  const title = t('dbw.duplicateTitle', { name: table.name });
  const { node, input } = textField(t('dbw.name'), `${table.name}_copy`);
  const line = el('label', 'check-field');
  const rows = el('input');
  rows.type = 'checkbox';
  rows.checked = true;
  line.append(rows, el('span', '', t('dbw.withRows')));
  const text = engine === 'mysql' ? t('dbw.duplicateNoKeys') : undefined;
  const sure = await ask({ title, text, confirm: t('dbw.next'), fields: [node, line], check: () => (input.value.trim() ? null : t('dbw.needName')) });
  if (!sure) return;
  const change = { kind: 'copyTable' as const, table: refOf(table), newName: input.value.trim(), withRows: rows.checked };
  if (await applyChange(change, { title, confirm: t('dbw.duplicateDo') })) await loadTables();
}

async function emptyTables(which: TableInfo[]): Promise<void> {
  const names = which.map(tableTitle).join(', ');
  const done = await applyChange(
    { kind: 'emptyTables', tables: which.map(refOf) },
    { title: t('dbw.emptyTitle'), text: t('dbw.emptyText', { names }), confirm: t('dbw.emptyDo'), danger: true },
  );
  if (!done) return;
  const keys = new Set(which.map(tableKey));
  for (const tab of openTabs) if (tab.kind === 'table' && keys.has(tab.key)) void tab.reload();
}

async function dropTables(which: TableInfo[]): Promise<void> {
  const names = which.map(tableTitle).join(', ');
  const done = await applyChange(
    { kind: 'dropTables', tables: which },
    { title: t('dbw.dropTitle', { count: which.length }), text: t('dbw.dropText', { names }), confirm: t('dbw.drop'), danger: true },
  );
  if (done) await loadTables();
}

/** Whether the object an editor tab is for still exists. */
function stillThere(key: string): boolean {
  return objects.some((object) => objectKey(object) === key) || tables.some((table) => table.isView && objectKey(objectOfView(table.schema, table.name)) === key);
}

/** Load the table list again; tabs of tables that are gone close. */
export async function loadTables(): Promise<void> {
  if (!sessionId) return;
  try {
    const [found, others] = await Promise.all([
      api.dbTables(sessionId, databaseSelect.value),
      // The tables matter more: without the right to list the rest, show them alone.
      api.dbObjects(sessionId, databaseSelect.value).catch(() => [] as ObjectInfo[]),
    ]);
    const materialized = others.filter((object) => object.kind === 'materializedView').map(({ schema, name }) => ({ schema, name, isView: true }));
    setTables([...found, ...materialized], others);
    // Only for the way from a row to the one it refers to: nothing waits for it.
    void api.dbRelations(sessionId, databaseSelect.value).then(setRelations, () => setRelations([]));
    void refreshCompletion();
    const keys = new Set(tables.map(tableKey));
    for (const tab of [...openTabs]) {
      if (tab.kind === 'table' && !keys.has(tab.key)) tab.discard();
      if (tab.kind === 'object' && tab.key && !tab.dirty?.() && !stillThere(tab.key)) tab.discard();
      if (tab.kind === 'design' && tab.key && !keys.has(tab.key) && !tab.dirty?.()) tab.discard();
    }
    for (const key of [...picked]) if (!keys.has(key)) picked.delete(key);
  } catch (err) {
    setTables([], []);
    fail(err);
  }
  renderTables();
}

// ---------- Databases ----------

export function currentDatabase(): string {
  return databaseSelect.value;
}

export function databaseNames(): string[] {
  return [...databaseSelect.options].map((option) => option.value).filter(Boolean);
}

/** Fill the list of databases and load the tables of the one in use. */
export async function showDatabases(databases: string[], current: string | null): Promise<void> {
  const names = current && !databases.includes(current) ? [...databases, current] : databases;
  databaseSelect.replaceChildren(...(current ? [] : [new Option(t('dbw.noDatabase'), '')]), ...names.map((name) => new Option(name, name)));
  databaseSelect.value = current ?? '';
  databaseSelect.dataset.current = databaseSelect.value;
  databaseSelect.disabled = engine === 'sqlite' && names.length < 2;
  await loadTables();
}

async function reloadDatabases(current: string | null): Promise<void> {
  if (!sessionId) return;
  try {
    const moved = current !== (databaseSelect.dataset.current || null);
    if (moved) closeTableTabs();
    await showDatabases(await api.dbDatabases(sessionId), current);
  } catch (err) {
    fail(err);
  }
}

function closeTableTabs(): void {
  // Users belong to the server, queries to no database in particular.
  for (const tab of [...openTabs]) if (tab.kind !== 'query' && tab.kind !== 'users' && tab.kind !== 'queries' && tab.kind !== 'processes') tab.discard();
}

async function switchDatabase(name: string): Promise<void> {
  if (!sessionId) return;
  const previous = databaseSelect.dataset.current ?? '';
  try {
    if (openTabs.some((tab) => tab.dirty?.())) {
      const sure = await ask({ title: t('dbw.switchTitle'), text: t('dbw.discardText'), confirm: t('dbw.discard'), danger: true });
      if (!sure) {
        databaseSelect.value = previous;
        return;
      }
    }
    await api.dbUse(sessionId, name);
    // The "none" entry has served its purpose.
    if (name) databaseSelect.querySelector('option[value=""]')?.remove();
    databaseSelect.value = name;
    databaseSelect.dataset.current = name;
    // Tabs of the other database's tables no longer apply.
    closeTableTabs();
    await loadTables();
  } catch (err) {
    databaseSelect.value = previous;
    fail(err);
  }
}

async function editDatabase(name: string | null): Promise<void> {
  if (!sessionId) return;
  try {
    const options = await api.dbDatabaseOptions(sessionId, name);
    const title = name ? t('dbw.editDatabase', { name }) : t('dbw.newDatabase');
    const nameField = textField(t('dbw.name'), name ?? '');
    const fields = [nameField.node];
    let read: () => { charset?: string; collation?: string; owner?: string; encoding?: string };
    if (engine === 'mysql') {
      nameField.input.disabled = name !== null; // MariaDB has no way to rename a database
      const keep = name ? undefined : t('dbw.serverDefault');
      const charset = selectField(t('dbw.charset'), options.charsets.map((each) => each.name), options.charset, keep);
      const collation = selectField(t('dbw.collation'), [], '', t('dbw.charsetDefault'));
      const fill = (value: string) => {
        const known = options.charsets.find((each) => each.name === charset.input.value)?.collations ?? [];
        collation.input.replaceChildren(new Option(t('dbw.charsetDefault'), ''), ...known.map((each) => new Option(each, each)));
        collation.input.value = known.includes(value) ? value : '';
      };
      fill(options.collation);
      charset.input.addEventListener('change', () => fill(''));
      fields.push(charset.node, collation.node);
      read = () => {
        const same = name !== null && charset.input.value === options.charset && collation.input.value === options.collation;
        return same ? {} : { charset: charset.input.value, collation: collation.input.value };
      };
    } else {
      const owner = selectField(t('dbw.owner'), options.owners, options.owner, name ? undefined : t('dbw.ownerMe'));
      fields.push(owner.node);
      const encoding = textField(t('dbw.encoding'));
      encoding.input.placeholder = 'UTF8';
      if (!name) fields.push(encoding.node);
      read = () => ({ owner: owner.input.value === options.owner ? '' : owner.input.value, encoding: encoding.input.value.trim() });
    }
    const sure = await ask({ title, confirm: t('dbw.next'), fields, check: () => (nameField.input.value.trim() ? null : t('dbw.needName')) });
    if (!sure) return;
    const typed = nameField.input.value.trim();
    if (name) {
      const done = await applyChange({ kind: 'alterDatabase', name, newName: typed, ...read() }, { title, confirm: t('common.save') });
      if (done) await reloadDatabases(done.current);
    } else {
      const done = await applyChange({ kind: 'createDatabase', name: typed, ...read() }, { title, confirm: t('dbw.create') });
      if (!done) return;
      await reloadDatabases(done.current);
      await switchDatabase(typed);
    }
  } catch (err) {
    fail(err);
  }
}

async function dropDatabase(name: string): Promise<void> {
  const done = await applyChange(
    { kind: 'dropDatabase', name },
    { title: t('dbw.dropDatabaseTitle', { name }), text: t('dbw.dropDatabaseText'), confirm: t('dbw.drop'), danger: true, typeName: name },
  );
  if (done) await reloadDatabases(done.current);
}

async function schemaMenu(x: number, y: number): Promise<void> {
  if (!sessionId) return;
  try {
    const schemas = await api.dbSchemas(sessionId);
    showMenu(x, y, [
      { label: t('dbw.newSchema'), run: () => void createSchema() },
      null,
      ...schemas.flatMap((name) => [
        { label: t('dbw.renameTitle', { name }), run: () => void renameSchema(name) },
        { label: t('dbw.dropNamed', { name }), danger: true, run: () => void dropSchema(name) },
      ]),
    ]);
  } catch (err) {
    fail(err);
  }
}

async function createSchema(): Promise<void> {
  const name = await askName(t('dbw.newSchema'));
  if (name) await applyChange({ kind: 'createSchema', name }, { title: t('dbw.newSchema'), confirm: t('dbw.create') });
}

async function renameSchema(name: string): Promise<void> {
  const title = t('dbw.renameTitle', { name });
  const newName = await askName(title, name);
  if (!newName || newName === name) return;
  if (await applyChange({ kind: 'renameSchema', name, newName }, { title, confirm: t('dbw.rename') })) await loadTables();
}

async function dropSchema(name: string): Promise<void> {
  const inside = tables.filter((table) => table.schema === name).length;
  const done = await applyChange(
    { kind: 'dropSchema', name, cascade: true },
    { title: t('dbw.dropNamed', { name }), text: t('dbw.dropSchemaText', { count: inside }), confirm: t('dbw.drop'), danger: true, typeName: name },
  );
  if (done) await loadTables();
}

export function initTree(): void {
  tableFilter.addEventListener('input', renderTables);
  databaseSelect.addEventListener('change', () => void switchDatabase(databaseSelect.value));
  newTable.addEventListener('click', () => {
    if (databaseSelect.value) void openDesigner(null);
  });
  databaseMenu.addEventListener('click', () => {
    const { left, bottom } = databaseMenu.getBoundingClientRect();
    const name = databaseSelect.value;
    const files = [
      { label: t('dbw.diagram'), disabled: !name, run: openDiagram },
      null,
      { label: t('dbw.dump'), disabled: !name, run: () => void dumpDatabase() },
      { label: t('dbw.runFile'), run: () => void runSqlFile() },
    ];
    // An SQLite database is its file: made, and removed, in the connection list.
    if (engine === 'sqlite') return showMenu(left, bottom + 4, files);
    showMenu(left, bottom + 4, [
      ...files,
      null,
      { label: t('dbw.newDatabase'), run: () => void editDatabase(null) },
      { label: t('dbw.editDatabase', { name }), disabled: !name, run: () => void editDatabase(name) },
      { label: t('dbw.dropNamed', { name }), danger: true, disabled: !name, run: () => void dropDatabase(name) },
      ...(engine === 'postgres' ? [null, { label: t('dbw.schemas'), run: () => void schemaMenu(left, bottom + 4) }] : []),
      null,
      { label: t('dbw.users'), run: openUsers },
      { label: t('dbw.processes'), run: openProcesses },
    ]);
  });
}
