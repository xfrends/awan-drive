/** Conditions on columns, put together with the mouse: they become the text of the filter box. */
import type { ColumnInfo, Engine } from '../api.ts';
import { t } from '../i18n.ts';
import { ask, button, el } from './ui.ts';

export type Operator = '=' | '<>' | '<' | '<=' | '>' | '>=' | 'contains' | 'without' | 'starts' | 'ends' | 'in' | 'null' | 'filled';

export interface Condition {
  column: string;
  operator: Operator;
  value: string;
}

export function quoteName(engine: Engine, name: string): string {
  return engine === 'mysql' ? `\`${name.replace(/`/g, '``')}\`` : `"${name.replace(/"/g, '""')}"`;
}

function literal(engine: Engine, value: string): string {
  const text = value.replace(/'/g, "''");
  return `'${engine === 'mysql' ? text.replace(/\\/g, '\\\\') : text}'`;
}

export function conditionSql(engine: Engine, columns: ColumnInfo[], { column, operator, value }: Condition): string {
  const type = columns.find((each) => each.name === column)?.dataType ?? '';
  const name = quoteName(engine, column);
  // PostgreSQL compares json with nothing, and LIKE takes only text.
  const text = engine === 'postgres' ? `${name}::text` : name;
  const left = engine === 'postgres' && type === 'json' ? text : name;
  // Without a type SQLite keeps 1 and '1' apart.
  const typeless = engine === 'sqlite' && /^(blob)?$/i.test(type);
  const right = (one: string) => (typeless && /^-?\d+(\.\d+)?$/.test(one) ? one : literal(engine, one));
  const like = (before: string, after: string) => {
    const pattern = literal(engine, before + value.replace(/[!%_]/g, '!$&') + after);
    return `${engine === 'postgres' ? 'ILIKE' : 'LIKE'} ${pattern} ESCAPE '!'`;
  };
  switch (operator) {
    case 'null':
      return `${name} IS NULL`;
    case 'filled':
      return `${name} IS NOT NULL`;
    case 'contains':
      return `${text} ${like('%', '%')}`;
    case 'without':
      return `(${text} NOT ${like('%', '%')} OR ${name} IS NULL)`;
    case 'starts':
      return `${text} ${like('', '%')}`;
    case 'ends':
      return `${text} ${like('%', '')}`;
    case 'in':
      return `${left} IN (${value.split(',').map((one) => right(one.trim())).join(', ')})`;
    case '<>':
      // Rows without a value differ from it too.
      return `(${left} <> ${right(value)} OR ${name} IS NULL)`;
    default:
      return `${left} ${operator} ${right(value)}`;
  }
}

/** One more condition on top of what is filtered already. */
export function addCondition(filter: string | null, condition: string): string {
  if (!filter) return condition;
  return `${/\bor\b/i.test(filter) ? `(${filter})` : filter} AND ${condition}`;
}

const OPERATORS: [Operator, () => string][] = [
  ['=', () => '='],
  ['<>', () => '≠'],
  ['<', () => '<'],
  ['<=', () => '≤'],
  ['>', () => '>'],
  ['>=', () => '≥'],
  ['contains', () => t('dbw.opContains')],
  ['without', () => t('dbw.opWithout')],
  ['starts', () => t('dbw.opStarts')],
  ['ends', () => t('dbw.opEnds')],
  ['in', () => t('dbw.opIn')],
  ['null', () => t('dbw.opNull')],
  ['filled', () => t('dbw.opFilled')],
];

/** The conditions as SQL (empty: no filter), or undefined when cancelled. `last` is kept for the next time. */
export async function askFilter(engine: Engine, columns: ColumnInfo[], last: { all: boolean; conditions: Condition[] }): Promise<string | undefined> {
  const list = el('div', 'conditions');
  const rows: { node: HTMLElement; read: () => Condition }[] = [];
  const add = (from?: Condition) => {
    const node = el('div', 'condition');
    const column = el('select');
    column.append(...columns.map((each) => new Option(each.name, each.name)));
    if (from) column.value = from.column;
    column.setAttribute('aria-label', t('dbw.colName'));
    const operator = el('select');
    operator.append(...OPERATORS.map(([value, label]) => new Option(label(), value)));
    operator.value = from?.operator ?? '=';
    operator.setAttribute('aria-label', t('dbw.operator'));
    const value = el('input');
    value.value = from?.value ?? '';
    value.setAttribute('aria-label', t('dbw.modeValue'));
    const sync = () => {
      value.disabled = operator.value === 'null' || operator.value === 'filled';
      value.placeholder = operator.value === 'in' ? 'a, b, c' : '';
    };
    operator.addEventListener('change', sync);
    sync();
    const row = { node, read: () => ({ column: column.value, operator: operator.value as Operator, value: value.value }) };
    const remove = button('×', 'btn small', () => {
      rows.splice(rows.indexOf(row), 1);
      node.remove();
    });
    remove.setAttribute('aria-label', t('dbw.removeCondition'));
    node.append(column, operator, value, remove);
    rows.push(row);
    list.append(node);
    if (!from) value.focus();
  };
  const mode = el('select');
  mode.append(new Option(t('dbw.matchAll'), 'all'), new Option(t('dbw.matchAny'), 'any'));
  mode.value = last.all ? 'all' : 'any';
  mode.setAttribute('aria-label', t('dbw.filterButton'));
  last.conditions.forEach(add);
  if (rows.length === 0) add();
  const more = button(t('dbw.addCondition'), 'btn small', () => add());
  if (!(await ask({ title: t('dbw.filterTitle'), confirm: t('dbw.apply'), fields: [mode, list, more], wide: true }))) return undefined;
  last.all = mode.value === 'all';
  last.conditions = rows.map((row) => row.read());
  return last.conditions.map((condition) => conditionSql(engine, columns, condition)).join(last.all ? ' AND ' : ' OR ');
}
