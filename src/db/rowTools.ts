/** Dialogs for rows: pasting many from a spreadsheet, and a roomy editor for long text and JSON. */
import type { ColumnInfo } from '../api.ts';
import { t } from '../i18n.ts';
import { ask, button, el } from './ui.ts';

/** Text copied from a spreadsheet: tabs between cells, quotes around cells that hold tabs, lines or quotes. */
export function parseSheet(text: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let i = 0;
  const source = text.replace(/\r\n?/g, '\n').replace(/\n+$/, '');
  if (!source) return [];
  while (i <= source.length) {
    let cell = '';
    const close = source[i] === '"' ? closingQuote(source, i) : -1;
    if (close > 0) {
      cell = source.slice(i + 1, close).replaceAll('""', '"');
      i = close + 1;
    } else {
      while (i < source.length && source[i] !== '\t' && source[i] !== '\n') cell += source[i++];
    }
    row.push(cell);
    if (source[i] !== '\t') {
      rows.push(row);
      row = [];
    }
    i++;
  }
  return rows;
}

/** Where the quoted cell starting at `from` ends, or -1 when the quote is just text. */
function closingQuote(text: string, from: number): number {
  for (let i = from + 1; i < text.length; i++) {
    if (text[i] !== '"') continue;
    if (text[i + 1] === '"') i++;
    else return i + 1 === text.length || text[i + 1] === '\t' || text[i + 1] === '\n' ? i : -1;
  }
  return -1;
}

export interface PastedRows {
  columns: string[];
  rows: (string | null)[][];
}

/** Which columns the cells belong to: by a first line of names, or by position. Null when they do not fit. */
export function matchColumns(cells: string[][], columns: ColumnInfo[]): PastedRows | null {
  const first = cells[0];
  if (!first) return null;
  const byName = new Map(columns.map((column) => [column.name.toLowerCase(), column]));
  const headed = first.every((name) => byName.has(name.trim().toLowerCase())) && new Set(first.map((name) => name.trim().toLowerCase())).size === first.length;
  const width = Math.max(...cells.map((row) => row.length));
  if (width > (headed ? first.length : columns.length)) return null;
  const chosen = headed ? first.map((name) => byName.get(name.trim().toLowerCase())!) : columns.slice(0, width);
  const value = (cell: string | undefined, column: ColumnInfo) => (cell === undefined || cell === 'NULL' || (cell === '' && column.nullable) ? null : cell);
  return { columns: chosen.map((column) => column.name), rows: cells.slice(headed ? 1 : 0).map((row) => chosen.map((column, i) => value(row[i], column))) };
}

/** Ask for rows to paste. `text` is what was already pasted, if anything. */
export async function askRows(title: string, columns: ColumnInfo[], text: string): Promise<PastedRows | null> {
  const input = el('textarea', 'long-text');
  input.value = text;
  input.spellcheck = false;
  input.placeholder = columns.map((column) => column.name).join('\t');
  const note = el('p', 'muted');
  const read = () => matchColumns(parseSheet(input.value), columns);
  const sync = () => {
    const found = read();
    note.textContent = !input.value.trim() ? '' : found ? t('dbw.pasteFound', { count: found.rows.length, columns: found.columns.join(', ') }) : t('dbw.pasteMismatch');
  };
  input.addEventListener('input', sync);
  sync();
  const check = () => (read()?.rows.length ? null : t('dbw.pasteMismatch'));
  const sure = await ask({ title, text: t('dbw.pasteText'), confirm: t('dbw.insert'), fields: [input, note], check });
  return sure ? read() : null;
}

/** Edit one value with room for lines. Undefined when cancelled. */
export async function askLongText(title: string, value: string): Promise<string | undefined> {
  const input = el('textarea', 'long-text');
  input.value = value;
  input.spellcheck = false;
  const note = el('p', 'muted');
  const format = button(t('dbw.formatJson'), 'btn small', () => {
    try {
      // Numbers too long for JavaScript would come back changed.
      if (/\d{16,}/.test(input.value)) throw new Error(t('dbw.jsonBigNumbers'));
      input.value = JSON.stringify(JSON.parse(input.value), null, 2);
      note.textContent = '';
    } catch (err) {
      note.textContent = t('dbw.jsonBad', { detail: err instanceof Error ? err.message : String(err) });
    }
  });
  const tools = el('div', 'long-tools');
  tools.append(format, note);
  return (await ask({ title, confirm: t('common.save'), fields: [input, tools] })) ? input.value : undefined;
}
