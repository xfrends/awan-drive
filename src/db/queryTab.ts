/** Query tabs: an editor, and the results of what it runs. */
import { api, asAppError, type SavedQuery } from '../api.ts';
import { t } from '../i18n.ts';
import { askName } from './change.ts';
import { exportRows } from './files.ts';
import { openQueries, refreshQueries } from './queriesTab.ts';
import { connection, engine, sessionId, setTx, tx } from './session.ts';
import { statementRanges } from './statements.ts';
import { createEditor, formatSql } from './sqlEditor.ts';
import { activate, addTab, openTabs } from './tabs.ts';
import { loadTables } from './tree.ts';
import { ask, button, el, errorText, fail, grid, toast } from './ui.ts';

/** SQL without its leading comments, to read the first word. */
function stripComments(sql: string): string {
  return sql.replace(/^(\s*(--[^\n]*\n?|#[^\n]*\n?|\/\*[\s\S]*?\*\/))*/, '');
}

let queryCount = 0;
/** A session does one thing at a time: one query in the window. */
let running = false;

/** Open a tab with `sql`; `saved` is the saved query it comes from. */
export function openQuery(sql = '', saved: SavedQuery | null = null): void {
  const existing = saved && openTabs.find((tab) => tab.key === `saved:${saved.id}`);
  if (existing) return activate(existing);
  queryCount += 1;
  let link = saved;
  const page = el('div', 'page query');
  const bar = el('div', 'page-bar');
  const runButton = button(t('dbw.run'), 'btn small primary', () => void run(false));
  const runAllButton = button(t('dbw.runAll'), 'btn small', () => void run(true));
  const stopButton = button(t('dbw.stop'), 'btn small danger-text', () => void stop());
  const explainButton = button('Explain', 'btn small', () => void explain());
  const formatButton = button(t('dbw.format'), 'btn small', () => void format());
  const exportButton = button(t('dbw.export'), 'btn small', () => void exportResult());
  const saveButton = button(t('common.save'), 'btn small', () => void save());
  const queriesButton = button(t('dbw.queries'), 'btn small', openQueries);
  runButton.title = `${t('dbw.runHint')} (Ctrl+Enter)`;
  runAllButton.title = 'Ctrl+Shift+Enter';
  exportButton.title = t('dbw.exportHint');
  explainButton.title = t('dbw.explainHint');
  formatButton.title = 'Ctrl+Shift+F';
  saveButton.title = 'Ctrl+S';
  stopButton.hidden = true;
  bar.append(runButton, runAllButton, stopButton, explainButton, formatButton, exportButton, el('span', 'spacer'), saveButton, queriesButton);
  const editor = createEditor({
    value: sql,
    placeholder: t('dbw.queryPlaceholder'),
    onChange: () => markDirty(),
    keys: {
      'Mod-Enter': () => void run(false),
      'Mod-Shift-Enter': () => void run(true),
      'Mod-Shift-f': () => void format(),
      'Mod-s': () => void save(),
    },
  });
  const splitter = el('div', 'splitter');
  const output = el('div', 'output');
  const status = el('div', 'page-status muted');
  page.append(bar, editor.dom, splitter, output, status);

  // Only a saved query has something to lose: the rest is in the history once it ran.
  const dirty = () => link !== null && editor.value !== link.sql;
  const markDirty = () => tab.tabEl.classList.toggle('dirty', dirty());

  const renamed = (name: string) => {
    if (link) link = { ...link, name };
    tab.setTitle(name);
  };

  /** The selection, or the statement the cursor is in (or right after), or everything. */
  function pick(all: boolean): string {
    const text = editor.value;
    if (all) return text;
    const { from: cursor, to: end } = editor.selection;
    if (cursor !== end) return text.slice(cursor, end);
    const ranges = statementRanges(engine, text);
    const found =
      ranges.find(([from, to]) => cursor >= from && cursor < to) ??
      [...ranges].reverse().find(([, to]) => to <= cursor) ??
      ranges[0];
    return found ? text.slice(found[0], found[1]) : '';
  }

  async function run(all: boolean): Promise<void> {
    await runSql(pick(all).trim());
  }

  /** How the server would go about the statement, without running it. */
  async function explain(): Promise<void> {
    const text = pick(false);
    const ranges = statementRanges(engine, text);
    const only = ranges[0];
    if (!only) return;
    const statement = stripComments(text.slice(...only)).replace(/;$/, '').trim();
    if (ranges.length > 1 || !/^(select|with|insert|update|delete|replace|merge|values|table)\b/i.test(statement)) return toast(t('dbw.explainOne'), 'warn');
    await runSql(`${engine === 'sqlite' ? 'EXPLAIN QUERY PLAN' : 'EXPLAIN'} ${statement}`);
  }

  /** All rows of the statement, not only those shown. */
  async function exportResult(): Promise<void> {
    if (running) return toast(t('dbw.busy'), 'warn');
    const text = pick(false);
    const ranges = statementRanges(engine, text);
    const statement = ranges[0] ? text.slice(...ranges[0]).replace(/;\s*$/, '').trim() : '';
    if (ranges.length !== 1 || !/^(select|with|values|table|show|explain|describe|desc|pragma)\b/i.test(stripComments(statement))) return toast(t('err.db_export_read'), 'warn');
    await exportRows({ kind: 'query', sql: statement }, link?.name ?? 'query');
  }

  async function format(): Promise<void> {
    const text = editor.value;
    const { from, to } = editor.selection;
    const [start, end] = from === to ? [0, text.length] : [from, to];
    if (!text.slice(start, end).trim()) return;
    try {
      const formatted = await formatSql(text.slice(start, end));
      // Typed in meanwhile: leave it.
      if (editor.value === text) editor.replace(start, end, formatted);
    } catch (err) {
      fail(err);
    }
  }

  async function save(): Promise<void> {
    if (!connection) return;
    const text = editor.value;
    const name = link ? link.name : await askName(t('dbw.saveQuery'));
    if (!name) return;
    try {
      link = await api.dbQuerySave(connection.id, link?.id ?? null, name, text);
      tab.key = `saved:${link.id}`;
      tab.setTitle(link.name);
      markDirty();
      toast(t('dbw.savedQuery', { name: link.name }));
      refreshQueries();
    } catch (err) {
      fail(err);
    }
  }

  async function stop(): Promise<void> {
    if (!sessionId) return;
    stopButton.disabled = true;
    status.textContent = t('dbw.stopping');
    try {
      await api.dbStop(sessionId);
    } catch (err) {
      stopButton.disabled = false;
      fail(err);
    }
  }

  async function runSql(sql: string): Promise<void> {
    if (!sessionId || !sql) return;
    if (running) return toast(t('dbw.busy'), 'warn');
    // MariaDB cannot roll back CREATE, ALTER or DROP: say so before safe mode is relied on.
    const ddl = statementRanges(engine, sql).some(([from, to]) => /^\s*(create|alter|drop|truncate|rename)\b/i.test(stripComments(sql.slice(from, to))));
    if (engine === 'mysql' && tx.safeMode && ddl) {
      const sure = await ask({ title: t('dbw.ddlTitle'), text: t(tx.pending > 0 ? 'dbw.ddlPending' : 'dbw.ddlText', { count: tx.pending }), confirm: t('dbw.run'), danger: true });
      if (!sure || running) return;
    }
    running = true;
    runButton.disabled = runAllButton.disabled = explainButton.disabled = true;
    stopButton.hidden = stopButton.disabled = false;
    status.textContent = t('dbw.running');
    const pending = tx.pending;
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
      // Stopping a change in SQLite takes the whole transaction with it; so do some errors in MariaDB.
      const now = await api.dbTx(sessionId).catch(() => null);
      if (now) setTx(now);
      if (now && pending > 0 && !now.open) toast(t(engine === 'mysql' ? 'dbw.txEnded' : 'dbw.txLost', { count: pending }), 'warn');
    } finally {
      running = false;
      runButton.disabled = runAllButton.disabled = explainButton.disabled = false;
      stopButton.hidden = true;
      refreshQueries();
    }
  }

  // Drag the line between the editor and the results.
  splitter.addEventListener('pointerdown', (event) => {
    splitter.setPointerCapture(event.pointerId);
    const top = editor.dom.getBoundingClientRect().top;
    const move = (moveEvent: PointerEvent) => {
      editor.dom.style.height = `${Math.max(60, Math.min(moveEvent.clientY - top, page.clientHeight - 120))}px`;
    };
    splitter.addEventListener('pointermove', move);
    splitter.addEventListener('pointerup', () => splitter.removeEventListener('pointermove', move), { once: true });
  });

  const tab = addTab(
    { kind: 'query', key: link ? `saved:${link.id}` : `q${queryCount}`, page, title: link?.name ?? `SQL ${queryCount}`, reload: async () => {}, dirty, renamed, closed: editor.destroy },
    '⌘',
  );
  // It may have been opened with text that differs from what is saved.
  markDirty();
  editor.focus();
}
