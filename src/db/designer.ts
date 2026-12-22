/**
 * The table designer: columns, primary key, indexes, foreign keys and checks of a new or existing
 * table. It edits a copy of the design the core loaded; saving sends the whole copy back, and the
 * core works out the SQL.
 */
import {
  api,
  asAppError,
  type CheckDesign,
  type ColumnDesign,
  type ForeignKeyDesign,
  type IndexDesign,
  type TableDesign,
  type TableRef,
} from '../api.ts';
import { t } from '../i18n.ts';
import { applyChange } from './change.ts';
import { engine, sessionId, tables } from './session.ts';
import { activate, addTab, openTabs } from './tabs.ts';
import { defaultSchema, loadTables, tableKey, tableTitle } from './tree.ts';
import { button, el, errorText, fail, toast } from './ui.ts';

type Section = 'columns' | 'indexes' | 'foreignKeys' | 'checks';

const TYPES = {
  mysql: ['int', 'bigint', 'tinyint(1)', 'decimal(12,2)', 'double', 'varchar(255)', 'char(36)', 'text', 'longtext', 'date', 'datetime', 'timestamp', 'time', 'json', "enum('a','b')", 'blob', 'longblob'],
  postgres: ['integer', 'bigint', 'smallint', 'boolean', 'numeric(12,2)', 'double precision', 'character varying(255)', 'text', 'uuid', 'date', 'timestamp without time zone', 'timestamp with time zone', 'time without time zone', 'jsonb', 'bytea'],
  sqlite: ['INTEGER', 'TEXT', 'REAL', 'NUMERIC', 'BLOB'],
};

function newColumn(): ColumnDesign {
  return { original: null, name: '', dataType: '', nullable: true, default: null, autoIncrement: false, comment: '', generated: false };
}

function emptyDesign(): TableDesign {
  const id = { ...newColumn(), name: 'id', dataType: TYPES[engine][0]!, nullable: false, autoIncrement: engine !== 'sqlite' };
  return { schema: defaultSchema(), name: '', comment: '', columns: [id], primaryKey: ['id'], indexes: [], foreignKeys: [], checks: [] };
}

/** Columns picked in order: each a chip, and a list to add another. */
function columnPicker(chosen: string[], options: string[], changed: () => void, disabled = false): HTMLElement {
  const box = el('div', 'chips');
  const render = () => {
    const add = el('select', 'chip-add');
    add.append(new Option('+', ''), ...options.filter((name) => name && !chosen.includes(name)).map((name) => new Option(name, name)));
    add.setAttribute('aria-label', t('dbw.addColumn'));
    add.addEventListener('change', () => {
      chosen.push(add.value);
      changed();
      render();
    });
    const chips = chosen.map((name, i) => {
      const chip = button(disabled ? name : `${name} ×`, 'chip', () => {
        chosen.splice(i, 1);
        changed();
        render();
      });
      chip.disabled = disabled;
      return chip;
    });
    box.replaceChildren(...chips, ...(disabled ? [] : [add]));
  };
  render();
  return box;
}

export async function openDesigner(table: TableRef | null): Promise<void> {
  const key = table ? tableKey(table) : '';
  const existing = table && openTabs.find((tab) => tab.kind === 'design' && tab.key === key);
  if (existing) return activate(existing);

  let ref: TableRef | null = table ? { schema: table.schema, name: table.name } : null;
  let design = emptyDesign();
  let saved = JSON.stringify(design);
  let section: Section = 'columns';
  let schemas: string[] = [];
  /** Columns of the tables foreign keys refer to. */
  const known = new Map<string, string[]>();

  const page = el('div', 'page');
  const bar = el('div', 'page-bar');
  const nameInput = el('input', 'filter');
  nameInput.placeholder = t('dbw.tableName');
  nameInput.setAttribute('aria-label', t('dbw.tableName'));
  nameInput.autocomplete = 'off';
  nameInput.spellcheck = false;
  const schemaSelect = el('select');
  schemaSelect.setAttribute('aria-label', t('dbw.schema'));
  const commentInput = el('input', 'filter wide');
  commentInput.placeholder = t('dbw.comment');
  commentInput.setAttribute('aria-label', t('dbw.comment'));
  const revertButton = button(t('dbw.revert'), 'btn small', () => void load());
  const saveButton = button(t('dbw.saveTable'), 'btn small primary', () => void save());
  bar.append(schemaSelect, nameInput, commentInput, el('span', 'spacer'), revertButton, saveButton);

  const sections = el('div', 'page-bar');
  const switcher = el('div', 'segmented');
  const LABELS: Record<Section, string> = {
    columns: t('dbw.columns'),
    indexes: t('dbw.indexes'),
    foreignKeys: t('dbw.foreignKeys'),
    checks: t('dbw.checks'),
  };
  const sectionButtons = (Object.keys(LABELS) as Section[]).map((name) => {
    const node = button('', 'seg', () => {
      section = name;
      render();
    });
    switcher.append(node);
    return { name, node };
  });
  const addButton = button(t('dbw.add'), 'btn small', () => add());
  const hint = el('span', 'muted');
  sections.append(switcher, addButton, hint);

  const body = el('div', 'page-body');
  const types = el('datalist');
  types.id = `types-${Math.random().toString(36).slice(2)}`;
  types.append(...TYPES[engine].map((type) => new Option(type, type)));
  page.append(bar, sections, body, types);

  const dirty = () => JSON.stringify(design) !== saved;
  const columnNames = () => design.columns.map((column) => column.name).filter(Boolean);
  const isSelf = (item: ForeignKeyDesign) => item.refTable === (ref?.name ?? design.name) && item.refSchema === design.schema;

  function sync(): void {
    saveButton.disabled = !dirty();
    revertButton.disabled = !dirty();
    for (const { name, node } of sectionButtons) {
      node.classList.toggle('on', name === section);
      node.textContent = `${LABELS[name]} (${design[name].length})`;
    }
    tab.tabEl.classList.toggle('dirty', dirty());
  }

  function add(): void {
    if (section === 'columns') design.columns.push(newColumn());
    if (section === 'indexes') {
      design.indexes.push({ original: null, name: '', columns: [], unique: false, custom: false, definition: '', constraint: false });
    }
    if (section === 'foreignKeys') {
      const refSchema = design.schema;
      design.foreignKeys.push({ original: null, name: '', columns: [], refSchema, refTable: '', refColumns: [], onDelete: 'NO ACTION', onUpdate: 'NO ACTION', custom: false });
    }
    if (section === 'checks') design.checks.push({ original: null, name: '', expression: '' });
    render();
    body.querySelector<HTMLInputElement>('tbody tr:last-child input[type=text]')?.focus();
  }

  /** Give a column another name everywhere the design mentions it. */
  function renameColumn(column: ColumnDesign, name: string): boolean {
    if (design.columns.some((other) => other !== column && other.name.toLowerCase() === name.toLowerCase() && name)) return false;
    const from = column.name;
    column.name = name;
    if (!from) return true;
    const swap = (list: string[]) => list.forEach((each, i) => each === from && (list[i] = name));
    swap(design.primaryKey);
    design.indexes.forEach((index) => !index.custom && swap(index.columns));
    for (const item of design.foreignKeys) {
      swap(item.columns);
      if (isSelf(item)) swap(item.refColumns);
    }
    return true;
  }

  function removeColumn(column: ColumnDesign): void {
    const without = (list: string[]) => list.filter((name) => name !== column.name);
    design.columns = design.columns.filter((other) => other !== column);
    design.primaryKey = without(design.primaryKey);
    // What rested on this column alone goes with it; the rest keeps its other columns.
    for (const index of design.indexes) if (!index.custom) index.columns = without(index.columns);
    design.indexes = design.indexes.filter((index) => index.custom || index.columns.length > 0);
    design.foreignKeys = design.foreignKeys.filter((item) => !item.columns.includes(column.name));
    render();
  }

  function text(value: string, label: string, change: (value: string) => void, disabled = false): HTMLInputElement {
    const input = el('input', 'cell');
    input.type = 'text';
    input.value = value;
    input.disabled = disabled;
    input.autocomplete = 'off';
    input.spellcheck = false;
    input.setAttribute('aria-label', label);
    input.addEventListener('input', () => {
      change(input.value);
      sync();
    });
    return input;
  }

  function tick(value: boolean, label: string, change: (value: boolean) => void, disabled = false): HTMLInputElement {
    const input = el('input');
    input.type = 'checkbox';
    input.checked = value;
    input.disabled = disabled;
    input.setAttribute('aria-label', label);
    input.addEventListener('change', () => {
      change(input.checked);
      sync();
    });
    return input;
  }

  function choice(value: string, options: string[], label: string, change: (value: string) => void, disabled = false): HTMLSelectElement {
    const input = el('select');
    input.append(...[...new Set([value, ...options])].map((option) => new Option(option, option)));
    input.value = value;
    input.disabled = disabled;
    input.setAttribute('aria-label', label);
    input.addEventListener('change', () => {
      change(input.value);
      sync();
    });
    return input;
  }

  function sheet(heads: string[], rows: (HTMLElement | string)[][]): HTMLElement {
    if (rows.length === 0) return el('p', 'muted pad', t('dbw.nothingYet'));
    const node = el('table', 'grid design');
    const head = el('tr');
    head.append(...heads.map((label) => el('th', '', label)));
    const thead = el('thead');
    thead.append(head);
    const tbody = el('tbody');
    for (const cells of rows) {
      const tr = el('tr');
      for (const cell of cells) {
        const td = el('td');
        td.append(cell);
        tr.append(td);
      }
      tbody.append(tr);
    }
    node.append(thead, tbody);
    return node;
  }

  function remover(run: () => void): HTMLButtonElement {
    const node = button('×', 'tab-close', () => {
      run();
      render();
    });
    node.title = t('dbw.remove');
    node.setAttribute('aria-label', t('dbw.remove'));
    return node;
  }

  function columnRow(column: ColumnDesign, index: number): (HTMLElement | string)[] {
    const fixed = column.generated;
    const name = text(column.name, t('dbw.colName'), () => {});
    // Saving takes the name in, so it must be possible while it is still being typed.
    name.addEventListener('input', () => (saveButton.disabled = false));
    // Taken when left, not while typing: a half-typed name may be another column's.
    name.addEventListener('change', () => {
      if (!renameColumn(column, name.value.trim())) toast(t('dbw.columnTaken', { name: name.value }), 'warn');
      name.value = column.name;
      sync();
    });
    const type = text(column.dataType, t('dbw.colType'), (value) => (column.dataType = value), fixed);
    type.setAttribute('list', types.id);
    const initial = text(column.default ?? '', t('dbw.colDefault'), (value) => (column.default = value.trim() ? value : null), fixed);
    const key = tick(design.primaryKey.includes(column.name) && column.name !== '', 'Primary key', (on) => {
      if (on && !column.name) return render();
      if (on) design.primaryKey.push(column.name);
      else design.primaryKey = design.primaryKey.filter((other) => other !== column.name);
      if (on && engine !== 'sqlite') column.nullable = false;
      render();
    });
    const nullable = tick(column.nullable, t('dbw.colNull'), (on) => (column.nullable = on), fixed || (engine !== 'sqlite' && design.primaryKey.includes(column.name)));
    const auto = tick(column.autoIncrement, t('dbw.auto'), (on) => (column.autoIncrement = on), fixed);
    const move = (by: number) =>
      button(by < 0 ? '↑' : '↓', 'tab-close', () => {
        const [moved] = design.columns.splice(index, 1);
        design.columns.splice(index + by, 0, moved!);
        render();
      });
    const tools = el('span', 'row-tools');
    // PostgreSQL cannot move the columns of an existing table.
    if (engine !== 'postgres' || !ref) {
      const [up, down] = [move(-1), move(1)];
      up.disabled = index === 0;
      down.disabled = index === design.columns.length - 1;
      up.setAttribute('aria-label', t('dbw.moveUp'));
      down.setAttribute('aria-label', t('dbw.moveDown'));
      tools.append(up, down);
    }
    tools.append(remover(() => removeColumn(column)));
    const cells: (HTMLElement | string)[] = [key, name, type, nullable, initial, auto];
    if (engine !== 'sqlite') cells.push(text(column.comment, t('dbw.comment'), (value) => (column.comment = value), fixed));
    return [...cells, tools];
  }

  function indexRow(index: IndexDesign): (HTMLElement | string)[] {
    const columns = index.custom ? el('code', 'muted', index.definition) : columnPicker(index.columns, columnNames(), sync);
    return [
      text(index.name, t('dbw.name'), (value) => (index.name = value.trim()), index.custom || (engine === 'sqlite' && index.constraint)),
      columns,
      tick(index.unique, 'UNIQUE', (on) => (index.unique = on), index.custom || index.constraint),
      remover(() => (design.indexes = design.indexes.filter((other) => other !== index))),
    ];
  }

  async function refColumns(item: ForeignKeyDesign): Promise<string[]> {
    if (isSelf(item)) return columnNames();
    const at = tableKey({ schema: item.refSchema, name: item.refTable });
    if (!known.has(at) && sessionId && item.refTable) {
      const structure = await api.dbStructure(sessionId, { schema: item.refSchema, name: item.refTable });
      known.set(at, structure.columns.map((column) => column.name));
    }
    return known.get(at) ?? [];
  }

  function foreignKeyRow(item: ForeignKeyDesign): (HTMLElement | string)[] {
    const target = el('div');
    const fill = () => {
      target.replaceChildren(columnPicker(item.refColumns, [], sync, true));
      if (!item.custom) {
        refColumns(item).then((names) => target.replaceChildren(columnPicker(item.refColumns, names, sync)), fail);
      }
    };
    fill();
    const reachable = tables.filter((other) => !other.isView);
    const own = { schema: design.schema, name: ref?.name ?? design.name };
    const refs: TableRef[] = [{ schema: item.refSchema, name: item.refTable }, own, ...reachable].filter((each) => each.name);
    const list = new Map(refs.map((each) => [tableKey(each), each]));
    const select = el('select');
    select.append(...(item.refTable ? [] : [new Option('', '')]), ...[...list].map(([at, each]) => new Option(tableTitle(each), at)));
    if (item.refTable) select.value = tableKey({ schema: item.refSchema, name: item.refTable });
    select.disabled = item.custom;
    select.setAttribute('aria-label', t('dbw.refTable'));
    select.addEventListener('change', () => {
      const chosen = list.get(select.value);
      if (!chosen) return;
      [item.refSchema, item.refTable, item.refColumns] = [chosen.schema, chosen.name, []];
      fill();
      sync();
    });
    const actions = ['NO ACTION', 'RESTRICT', 'CASCADE', 'SET NULL', ...(engine === 'mysql' ? [] : ['SET DEFAULT'])];
    const cells: (HTMLElement | string)[] = [
      columnPicker(item.columns, columnNames(), sync, item.custom),
      select,
      target,
      choice(item.onDelete, actions, 'ON DELETE', (value) => (item.onDelete = value), item.custom),
      choice(item.onUpdate, actions, 'ON UPDATE', (value) => (item.onUpdate = value), item.custom),
      remover(() => (design.foreignKeys = design.foreignKeys.filter((other) => other !== item))),
    ];
    if (engine !== 'sqlite') cells.unshift(text(item.name, t('dbw.name'), (value) => (item.name = value.trim()), item.custom));
    return cells;
  }

  function checkRow(check: CheckDesign): (HTMLElement | string)[] {
    return [
      text(check.name, t('dbw.name'), (value) => (check.name = value.trim())),
      text(check.expression, t('dbw.expression'), (value) => (check.expression = value)),
      remover(() => (design.checks = design.checks.filter((other) => other !== check))),
    ];
  }

  function render(): void {
    sync();
    hint.textContent = section === 'columns' ? t('dbw.defaultHint') : section === 'foreignKeys' || section === 'indexes' ? t('dbw.pickHint') : '';
    if (section === 'columns') {
      const heads = ['PK', t('dbw.colName'), t('dbw.colType'), t('dbw.colNull'), t('dbw.colDefault'), t('dbw.auto'), ...(engine === 'sqlite' ? [] : [t('dbw.comment')]), ''];
      body.replaceChildren(sheet(heads, design.columns.map(columnRow)));
    } else if (section === 'indexes') {
      body.replaceChildren(sheet([t('dbw.name'), t('dbw.columns'), 'UNIQUE', ''], design.indexes.map(indexRow)));
    } else if (section === 'foreignKeys') {
      const heads = [...(engine === 'sqlite' ? [] : [t('dbw.name')]), t('dbw.columns'), t('dbw.refTable'), t('dbw.refColumns'), 'ON DELETE', 'ON UPDATE', ''];
      body.replaceChildren(sheet(heads, design.foreignKeys.map(foreignKeyRow)));
    } else {
      body.replaceChildren(sheet([t('dbw.name'), t('dbw.expression'), ''], design.checks.map(checkRow)));
    }
  }

  function renderHead(): void {
    nameInput.value = design.name;
    commentInput.value = design.comment;
    commentInput.hidden = engine === 'sqlite';
    schemaSelect.hidden = engine !== 'postgres';
    schemaSelect.disabled = ref !== null;
    schemaSelect.replaceChildren(...[...new Set([design.schema, ...schemas])].map((name) => new Option(name, name)));
    schemaSelect.value = design.schema;
  }

  async function load(): Promise<void> {
    try {
      if (ref && sessionId) design = await api.dbDesign(sessionId, ref);
      else design = emptyDesign();
      saved = JSON.stringify(design);
      known.clear();
      renderHead();
      render();
    } catch (err) {
      body.replaceChildren(el('p', 'error pad', errorText(asAppError(err))));
    }
  }

  function problem(): string | null {
    if (!design.name) return t('dbw.needName');
    if (design.columns.some((column) => !column.name)) return t('dbw.needColumnName');
    if (engine !== 'sqlite' && design.columns.some((column) => !column.dataType.trim())) return t('dbw.needType');
    if (design.indexes.some((index) => !index.custom && (index.columns.length === 0 || (!index.name && !index.constraint)))) return t('dbw.needIndex');
    if (design.foreignKeys.some((item) => !item.refTable || item.columns.length === 0)) return t('dbw.needForeignKey');
    if (design.checks.some((check) => !check.expression.trim())) return t('dbw.needCheck');
    return null;
  }

  async function save(): Promise<void> {
    // A name being typed counts.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    const wrong = problem();
    if (wrong) return toast(wrong, 'warn');
    const change = ref ? { kind: 'alterTable' as const, table: ref, design } : { kind: 'createTable' as const, design };
    const title = ref ? t('dbw.saveTitle', { name: ref.name }) : t('dbw.createTitle', { name: design.name });
    const done = await applyChange(change, { title, confirm: ref ? t('common.save') : t('dbw.create') });
    if (!done) return;
    ref = { schema: design.schema, name: design.name };
    saved = JSON.stringify(design);
    tab.key = tableKey(ref);
    tab.setTitle(tableTitle(ref));
    await loadTables();
    for (const other of openTabs) if (other.kind === 'table' && other.key === tab.key) void other.reload();
    await load();
  }

  nameInput.addEventListener('input', () => {
    // Foreign keys of a new table to itself follow its name.
    if (!ref) design.foreignKeys.filter(isSelf).forEach((item) => (item.refTable = nameInput.value.trim()));
    design.name = nameInput.value.trim();
    sync();
  });
  commentInput.addEventListener('input', () => {
    design.comment = commentInput.value;
    sync();
  });
  schemaSelect.addEventListener('change', () => {
    design.schema = schemaSelect.value;
    sync();
  });
  page.addEventListener('keydown', (event) => {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
      event.preventDefault();
      if (dirty() || document.activeElement instanceof HTMLInputElement) void save();
    }
  });

  const tab = addTab({ kind: 'design', key, page, title: ref ? tableTitle(ref) : t('dbw.newTable'), dirty, reload: async () => (dirty() ? undefined : load()) }, '✎');
  if (engine === 'postgres' && sessionId) schemas = await api.dbSchemas(sessionId).catch(() => []);
  await load();
  if (!ref) nameInput.focus();
}
