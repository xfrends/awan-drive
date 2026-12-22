/** Views, functions, procedures, triggers, events and sequences: edited as the SQL that makes them. */
import { api, asAppError, type ObjectInfo, type ObjectKind } from '../api.ts';
import { t } from '../i18n.ts';
import { applyChange, askName } from './change.ts';
import { openQuery } from './queryTab.ts';
import { engine, objects, sessionId, tables } from './session.ts';
import { createEditor } from './sqlEditor.ts';
import { activate, addTab, openTabs } from './tabs.ts';
import { defaultSchema, loadTables } from './tree.ts';
import { button, el, errorText, type MenuItem } from './ui.ts';

export function objectKey(object: ObjectInfo): string {
  return [object.kind, object.schema, object.name, object.detail].join('\u0000');
}

/** The kinds this engine has, in the order the tree shows them. */
export function objectKinds(): ObjectKind[] {
  if (engine === 'mysql') return ['view', 'function', 'procedure', 'trigger', 'event'];
  if (engine === 'postgres') return ['view', 'materializedView', 'function', 'procedure', 'trigger', 'sequence'];
  return ['view', 'trigger'];
}

function quoted(name: string): string {
  return engine === 'mysql' ? `\`${name.replaceAll('`', '``')}\`` : `"${name.replaceAll('"', '""')}"`;
}

function template(kind: ObjectKind): string {
  const first = tables.find((table) => !table.isView);
  const table = first ? quoted(first.name) : quoted(t('dbw.sampleTable'));
  const pg = engine === 'postgres';
  const body = 'BEGIN\n  \nEND';
  switch (kind) {
    case 'view':
      return `CREATE VIEW new_view AS\nSELECT *\nFROM ${table};`;
    case 'materializedView':
      return `CREATE MATERIALIZED VIEW new_view AS\nSELECT *\nFROM ${table};`;
    case 'function':
      return pg
        ? 'CREATE FUNCTION new_function(a integer)\nRETURNS integer\nLANGUAGE plpgsql\nAS $$\nBEGIN\n  RETURN a;\nEND;\n$$;'
        : 'CREATE FUNCTION new_function(a INT)\nRETURNS INT\nDETERMINISTIC\nBEGIN\n  RETURN a;\nEND;';
    case 'procedure':
      return pg ? `CREATE PROCEDURE new_procedure(a integer)\nLANGUAGE plpgsql\nAS $$\n${body};\n$$;` : `CREATE PROCEDURE new_procedure(IN a INT)\n${body};`;
    case 'trigger':
      if (pg) return `CREATE TRIGGER new_trigger\nBEFORE INSERT ON ${table}\nFOR EACH ROW\nEXECUTE FUNCTION trigger_function();`;
      return `CREATE TRIGGER new_trigger\nAFTER INSERT ON ${table}\nFOR EACH ROW\n${body};`;
    case 'event':
      return 'CREATE EVENT new_event\nON SCHEDULE EVERY 1 DAY\nDO\n  SELECT 1;';
    case 'sequence':
      return 'CREATE SEQUENCE new_sequence\n  START WITH 1\n  INCREMENT BY 1;';
  }
}

export const KIND_LABELS: Record<ObjectKind, () => string> = {
  view: () => t('dbw.views'),
  materializedView: () => t('dbw.matviews'),
  function: () => t('dbw.functions'),
  procedure: () => t('dbw.procedures'),
  trigger: () => t('dbw.triggers'),
  event: () => t('dbw.events'),
  sequence: () => t('dbw.sequences'),
};

/** Edit an object, or write a new one of `kind`. */
export function openObject(object: ObjectInfo | null, kind: ObjectKind): void {
  const key = object ? objectKey(object) : '';
  const existing = object && openTabs.find((tab) => tab.kind === 'object' && tab.key === key);
  if (existing) return activate(existing);

  let current = object;
  let saved = '';
  const page = el('div', 'page');
  const bar = el('div', 'page-bar');
  const saveButton = button(t('dbw.saveTable'), 'btn small primary', () => void save());
  const hint = el('span', 'muted', current ? '' : t('dbw.objectHint'));
  bar.append(saveButton, hint);
  const editor = createEditor({
    className: 'full',
    onChange: () => sync(),
    keys: {
      'Mod-s': () => {
        if (!saveButton.disabled) void save();
      },
    },
  });
  const status = el('div', 'page-status muted');
  page.append(bar, editor.dom, status);

  const dirty = () => editor.value !== saved;
  const sync = () => {
    saveButton.disabled = !editor.value.trim() || (current !== null && !dirty());
    tab.tabEl.classList.toggle('dirty', dirty());
  };

  async function load(): Promise<void> {
    if (current && sessionId) {
      try {
        editor.value = await api.dbObjectSource(sessionId, current);
        editor.setReadOnly(false);
        status.textContent = '';
      } catch (err) {
        editor.setReadOnly(true);
        status.textContent = errorText(asAppError(err));
      }
    } else {
      editor.value = template(kind);
    }
    saved = editor.value;
    sync();
  }

  async function save(): Promise<void> {
    const before = new Set([...objects.map(objectKey), ...tables.filter((table) => table.isView).map((table) => viewKey(table.schema, table.name))]);
    const title = current ? t('dbw.saveTitle', { name: current.name }) : t('dbw.createObject');
    const done = await applyChange({ kind: 'saveObject', object: current, sql: editor.value }, { title, confirm: current ? t('common.save') : t('dbw.create') });
    if (!done) return;
    saved = editor.value;
    await loadTables();
    // What the statement made: the one that was not there, or the same one again.
    const now = [...objects, ...tables.filter((table) => table.isView).map((table) => viewObject(table.schema, table.name))];
    const made = now.find((each) => each.kind === kind && !before.has(objectKey(each)));
    const found = made ?? now.find((each) => current && objectKey(each) === objectKey(current));
    if (!found) return tab.discard();
    current = found;
    tab.key = objectKey(found);
    tab.setTitle(found.name);
    hint.textContent = '';
    await load();
  }

  const tab = addTab(
    { kind: 'object', key, page, title: object?.name ?? KIND_LABELS[kind](), dirty, reload: async () => (dirty() ? undefined : load()), closed: editor.destroy },
    '✎',
  );
  void load().then(() => editor.focus());
}

export const ICONS: Record<ObjectKind, string> = { view: '◇', materializedView: '◈', function: 'ƒ', procedure: '⚙', trigger: '↯', event: '◷', sequence: '№' };

export function viewObject(schema: string, name: string): ObjectInfo {
  return { kind: 'view', schema, name, detail: '' };
}

function viewKey(schema: string, name: string): string {
  return objectKey(viewObject(schema, name));
}

/** `a integer, b numeric(1,2)` at its outer commas. */
function parameters(detail: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i <= detail.length; i++) {
    const c = detail[i];
    if (c === '(') depth++;
    if (c === ')') depth--;
    if (i === detail.length || (c === ',' && depth === 0)) {
      const part = detail.slice(start, i).trim();
      if (part) out.push(part);
      start = i + 1;
    }
  }
  return out;
}

/** A query that calls a function or procedure, with a place for each parameter. */
function openCall(object: ObjectInfo): void {
  const name = engine === 'postgres' ? `${quoted(object.schema)}.${quoted(object.name)}` : quoted(object.name);
  const outs: string[] = [];
  const args = parameters(object.detail).map((part) => {
    // MariaDB hands OUT values back in variables.
    const out = engine === 'mysql' && /^(OUT|INOUT)\s+(\S+)/.exec(part);
    if (!out) return `NULL /* ${part.replaceAll('*/', '')} */`;
    outs.push(`@${out[2]}`);
    return `@${out[2]}`;
  });
  const call = `${name}(${args.join(', ')})`;
  if (object.kind === 'procedure') openQuery(`CALL ${call};${outs.length ? `\nSELECT ${outs.join(', ')};` : ''}`);
  else openQuery(engine === 'postgres' ? `SELECT * FROM ${call};` : `SELECT ${call};`);
}

export function objectMenu(object: ObjectInfo): (MenuItem | null)[] {
  const routine = object.kind === 'function' || object.kind === 'procedure';
  const renamable = engine === 'postgres' || (engine === 'mysql' && (object.kind === 'view' || object.kind === 'event'));
  return [
    { label: t('dbw.editSql'), run: () => openObject(object, object.kind) },
    ...(routine ? [{ label: t('dbw.call'), run: () => openCall(object) }] : []),
    ...(object.kind === 'materializedView' ? [{ label: t('dbw.refreshView'), run: () => void refreshView(object) }] : []),
    null,
    ...(renamable ? [{ label: t('dbw.renameTable'), run: () => void rename(object) }] : []),
    { label: t('dbw.dropItem'), danger: true, run: () => void drop(object) },
  ];
}

async function rename(object: ObjectInfo): Promise<void> {
  const title = t('dbw.renameTitle', { name: object.name });
  const newName = await askName(title, object.name);
  if (!newName || newName === object.name) return;
  if (await applyChange({ kind: 'renameObject', object, newName }, { title, confirm: t('dbw.rename') })) await loadTables();
}

async function drop(object: ObjectInfo): Promise<void> {
  const change = { kind: 'dropObjects' as const, objects: [object] };
  if (await applyChange(change, { title: t('dbw.dropObjectTitle', { name: object.name }), confirm: t('dbw.drop'), danger: true })) await loadTables();
}

async function refreshView(object: ObjectInfo): Promise<void> {
  const change = { kind: 'refreshView' as const, object };
  if (!(await applyChange(change, { title: t('dbw.refreshView'), confirm: t('dbw.refreshDo') }))) return;
  for (const tab of openTabs) if (tab.kind === 'table') void tab.reload();
}

/** The object a table entry stands for, when it is a view. */
export function objectOfView(schema: string, name: string): ObjectInfo {
  return objects.find((each) => each.kind === 'materializedView' && each.schema === schema && each.name === name) ?? viewObject(schema || defaultSchema(), name);
}
