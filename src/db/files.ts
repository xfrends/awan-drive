/** Tables and databases to files and back: export, CSV import, SQL files and dumps. */
import { open as pickFile, save as pickSaveFile } from '@tauri-apps/plugin-dialog';
import { api, asAppError, type ColumnInfo, type CsvPreview, type ExportFormat, type ExportSource, type TableInfo } from '../api.ts';
import { formatBytes } from '../format.ts';
import { t } from '../i18n.ts';
import { selectField, textField } from './change.ts';
import { engine, sessionId, setTx, tx } from './session.ts';
import { openTabs } from './tabs.ts';
import { currentDatabase, loadTables, tableKey, tableTitle } from './tree.ts';
import { $, ask, button, checkField, el, errorText, fail, toast } from './ui.ts';

const jobEl = $('#job');

/** A file is being written or read. */
export function jobRunning(): boolean {
  return !jobEl.hidden;
}

/** The core names the place in the file first (`line 3: ...`, `lines 2-90: ...`). */
function withLine(text: string): string {
  return text.replace(/\blines? (\d+(?:-\d+)?)\b/, (_, lines: string) => t('dbw.atLine', { lines }));
}

/** Show how far `run` is until it ends, with a way to stop it. */
async function runJob<T>(title: string, run: (session: string) => Promise<T>): Promise<T | undefined> {
  if (!sessionId || jobRunning()) return undefined;
  const session = sessionId;
  const bar = el('progress');
  const text = el('p', '', t('dbw.jobStarting'));
  const stop = button(t('dbw.stop'), 'btn', () => {
    stop.disabled = true;
    text.textContent = t('dbw.stopping');
    api.dbJobStop(session).catch((err: unknown) => {
      stop.disabled = false;
      fail(err);
    });
  });
  const actions = el('div', 'actions');
  actions.append(stop);
  jobEl.querySelector('.card')!.replaceChildren(el('h2', '', title), bar, text, actions);
  jobEl.hidden = false;
  stop.focus();
  let asking = false;
  const timer = window.setInterval(() => {
    if (asking) return;
    asking = true;
    void api
      .dbJob(session)
      .then((progress) => {
        if (!progress || stop.disabled) return;
        const count = progress.rows.toLocaleString();
        text.textContent = progress.total ? t('dbw.jobRead', { count, done: formatBytes(progress.bytes), total: formatBytes(progress.total) }) : t('dbw.jobWritten', { count });
        if (progress.total) [bar.max, bar.value] = [progress.total, Math.min(progress.bytes, progress.total)];
      })
      .catch(() => {})
      .finally(() => (asking = false));
  }, 300);
  try {
    return await run(session);
  } catch (err) {
    const error = asAppError(err);
    // Long, and worth reading: a line number and what the server said.
    if (error.code === 'db_stopped') toast(t('dbw.jobStopped'), 'warn');
    else void ask({ title: t('dbw.jobFailed', { title }), text: withLine(errorText(error)), confirm: t('dbw.ok'), info: true });
    return undefined;
  } finally {
    clearInterval(timer);
    jobEl.hidden = true;
  }
}

const DELIMITERS: [string, () => string][] = [
  [',', () => t('dbw.comma')],
  [';', () => t('dbw.semicolon')],
  ['\t', () => t('dbw.tabulator')],
  ['|', () => '|'],
];

function delimiterField(value: string): { node: HTMLElement; input: HTMLSelectElement } {
  const field = selectField(t('dbw.delimiter'), [], '');
  field.input.replaceChildren(...DELIMITERS.map(([char, label]) => new Option(label(), char)));
  field.input.value = value;
  return field;
}

/** Ask for a format and a file, and write the rows of `source`. */
export async function exportRows(source: ExportSource, name: string): Promise<void> {
  const format = selectField(t('dbw.format_'), [], '');
  format.input.replaceChildren(new Option('CSV', 'csv'), new Option('JSON', 'json'), new Option('SQL (INSERT)', 'sql'));
  const delimiter = delimiterField(',');
  const header = checkField(t('dbw.withHeader'), true);
  const target = textField(t('dbw.insertInto'), name);
  const sync = () => {
    delimiter.node.hidden = header.node.hidden = format.input.value !== 'csv';
    target.node.hidden = format.input.value !== 'sql';
  };
  format.input.addEventListener('change', sync);
  sync();
  const title = t('dbw.exportTitle', { name });
  const text = source.kind === 'table' && source.filter ? t('dbw.exportFiltered', { filter: source.filter }) : t('dbw.exportAll');
  const check = () => (format.input.value === 'sql' && !target.input.value.trim() ? t('dbw.needName') : null);
  if (!(await ask({ title, text, confirm: t('dbw.chooseFile'), fields: [format.node, delimiter.node, header.node, target.node], check }))) return;
  const kind = format.input.value as ExportFormat['kind'];
  try {
    const path = await pickSaveFile({ title, defaultPath: `${name}.${kind}`, filters: [{ name: kind.toUpperCase(), extensions: [kind] }] });
    if (!path) return;
    const chosen: ExportFormat =
      kind === 'csv' ? { kind, delimiter: delimiter.input.value, header: header.input.checked } : kind === 'sql' ? { kind, table: target.input.value.trim() } : { kind };
    const rows = await runJob(title, (session) => api.dbExport(session, source, chosen, path));
    if (rows !== undefined) toast(t('dbw.exported', { count: rows.toLocaleString() }));
  } catch (err) {
    fail(err);
  }
}

/** Pick a CSV file, match its columns to the table's, and add its rows. */
export async function importCsv(table: TableInfo): Promise<void> {
  if (!sessionId) return;
  const title = t('dbw.importTitle', { table: tableTitle(table) });
  try {
    const path = await pickFile({ title, multiple: false, directory: false, filters: [{ name: 'CSV', extensions: ['csv', 'tsv', 'txt'] }, { name: t('dbw.allFiles'), extensions: ['*'] }] });
    if (typeof path !== 'string') return;
    const [preview, structure] = await Promise.all([api.dbCsvPreview(path, null), api.dbStructure(sessionId, { schema: table.schema, name: table.name })]);
    const columns = structure.columns.filter((column) => !/generated/i.test(column.extra.replace(/default_generated/i, '')));
    const form = importForm(path, preview, columns);
    if (!(await ask({ title, text: tx.safeMode ? t('dbw.importSafe') : t('dbw.importNow'), confirm: t('dbw.importDo'), fields: form.fields, check: form.check, wide: true }))) return;
    const done = await runJob(title, (session) => api.dbImportCsv(session, { schema: table.schema, name: table.name }, form.read(), path));
    if (done) {
      setTx(done[1]);
      toast(t(tx.safeMode ? 'dbw.importedSafe' : 'dbw.imported', { count: done[0].toLocaleString() }));
      await reloadTables([tableKey(table)]);
    } else {
      setTx(await api.dbTx(sessionId));
    }
  } catch (err) {
    fail(err);
  }
}

function importForm(path: string, preview: CsvPreview, columns: ColumnInfo[]) {
  const delimiter = delimiterField(preview.delimiter);
  const plain = (text: string) => text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
  const known = new Set(columns.map((column) => plain(column.name)));
  const headerLike = () => (preview.rows[0] ?? []).some((cell) => known.has(plain(cell)));
  const header = checkField(t('dbw.hasHeader'), headerLike());
  const empty = checkField(t('dbw.emptyNull'), true);
  const wrap = el('div', 'grid-wrap csv-preview');
  let targets: HTMLSelectElement[] = [];

  const draw = () => {
    const width = Math.max(0, ...preview.rows.map((row) => row.length));
    const names = header.input.checked ? (preview.rows[0] ?? []) : [];
    const free = new Set(columns.map((column) => column.name));
    targets = Array.from({ length: width }, (_, index) => {
      const select = el('select');
      select.append(new Option(t('dbw.skipColumn'), ''), ...columns.map((column) => new Option(column.name, column.name)));
      // By name when there are names, otherwise in order.
      const match = header.input.checked ? columns.find((column) => free.has(column.name) && plain(column.name) === plain(names[index] ?? '')) : columns[index];
      select.value = match?.name ?? '';
      if (match) free.delete(match.name);
      select.setAttribute('aria-label', t('dbw.columnFor', { name: names[index] || String(index + 1) }));
      return select;
    });
    const grid = el('table', 'grid');
    const head = el('thead');
    const line = el('tr');
    targets.forEach((select, index) => {
      const th = el('th');
      th.append(el('span', 'muted', names[index] || t('dbw.columnNumber', { number: index + 1 })), select);
      line.append(th);
    });
    head.append(line);
    const body = el('tbody');
    for (const row of preview.rows.slice(header.input.checked ? 1 : 0, 9)) {
      const tr = el('tr');
      for (let i = 0; i < width; i++) tr.append(el('td', '', (row[i] ?? '').slice(0, 80)));
      body.append(tr);
    }
    grid.append(head, body);
    wrap.replaceChildren(preview.rows.length ? grid : el('p', 'muted pad', t('dbw.csvEmpty')));
  };
  header.input.addEventListener('change', draw);
  delimiter.input.addEventListener('change', () => {
    void api
      .dbCsvPreview(path, delimiter.input.value)
      .then((next) => {
        preview = next;
        header.input.checked = headerLike();
        draw();
      })
      .catch(fail);
  });
  draw();
  const chosen = () => targets.map((select) => select.value || null);
  return {
    fields: [delimiter.node, header.node, empty.node, wrap],
    check: () => {
      const used = chosen().filter((name): name is string => name !== null);
      if (used.length === 0) return t('dbw.needColumn');
      const twice = used.find((name, index) => used.indexOf(name) !== index);
      return twice ? t('dbw.columnTwice', { name: twice }) : null;
    },
    read: () => ({
      delimiter: delimiter.input.value,
      header: header.input.checked,
      columns: chosen(),
      emptyAsNull: empty.input.checked ? columns.filter((column) => column.nullable || !/char|text|clob|string/i.test(column.dataType)).map((column) => column.name) : [],
    }),
  };
}

async function reloadTables(keys: string[] | null): Promise<void> {
  await Promise.all(openTabs.filter((tab) => tab.kind === 'table' && (keys === null || keys.includes(tab.key))).map((tab) => tab.reload()));
}

/** Changes that wait would not be in the file, or in the way of it. */
function pendingFirst(): boolean {
  if (!tx.open) return false;
  toast(t('err.db_tx_open'), 'warn');
  return true;
}

export async function runSqlFile(): Promise<void> {
  if (pendingFirst()) return;
  const title = t('dbw.runFile');
  try {
    const path = await pickFile({ title, multiple: false, directory: false, filters: [{ name: 'SQL', extensions: ['sql'] }, { name: t('dbw.allFiles'), extensions: ['*'] }] });
    if (typeof path !== 'string') return;
    const whole = checkField(t('dbw.fileWhole'), true);
    // Commit and Rollback do not reach what a file does: make sure that is read.
    const warning = el('div', 'warn-box');
    warning.append(el('strong', '', t('dbw.runFileWarn')), el('span', '', t(engine === 'mysql' ? 'dbw.runFileMysql' : 'dbw.runFileText')));
    const understood = checkField(t('dbw.runFileSure'), false);
    const sure = await ask({
      title,
      text: t('dbw.runFileWhere', { file: path, database: currentDatabase() }),
      confirm: t('dbw.runFileDo'),
      danger: true,
      fields: [warning, ...(engine === 'mysql' ? [] : [whole.node]), understood.node],
      check: () => (understood.input.checked ? null : t('dbw.runFileTick')),
    });
    if (!sure) return;
    const count = await runJob(title, (session) => api.dbRunFile(session, path, whole.input.checked));
    if (count !== undefined) toast(t('dbw.fileRan', { count: count.toLocaleString() }));
    // Even a failed one may have done something.
    await loadTables();
    await reloadTables(null);
  } catch (err) {
    fail(err);
  }
}

const SKIPPED: Record<string, () => string> = {
  sequences: () => t('dbw.sequences'),
  virtualTables: () => t('dbw.skipVirtual'),
  rangeTypes: () => t('dbw.skipRange'),
  foreignTables: () => t('dbw.skipForeign'),
  inheritance: () => t('dbw.skipInheritance'),
  policies: () => t('dbw.skipPolicies'),
  rules: () => t('dbw.skipRules'),
  aggregates: () => t('dbw.skipAggregates'),
};

export async function dumpDatabase(): Promise<void> {
  const name = currentDatabase();
  const title = t('dbw.dumpTitle', { name });
  const rows = checkField(t('dbw.dumpRows'), true);
  const text = `${t('dbw.dumpText')}${tx.pending > 0 ? ` ${t('dbw.dumpPending')}` : ''}`;
  if (!(await ask({ title, text, confirm: t('dbw.chooseFile'), fields: [rows.node] }))) return;
  try {
    const path = await pickSaveFile({ title, defaultPath: `${name}.sql`, filters: [{ name: 'SQL', extensions: ['sql'] }] });
    if (!path) return;
    const done = await runJob(title, (session) => api.dbDump(session, path, rows.input.checked));
    if (!done) return;
    const said = t('dbw.dumped', { tables: done.tables.toLocaleString(), rows: done.rows.toLocaleString() });
    if (done.skipped.length === 0) return toast(said);
    const missing = done.skipped.map((what) => SKIPPED[what]?.() ?? what).join(', ');
    await ask({ title, text: `${said} ${t('dbw.dumpSkipped', { names: missing })}`, confirm: t('dbw.ok'), info: true });
  } catch (err) {
    fail(err);
  }
}
