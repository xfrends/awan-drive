/** The connection's saved queries, and what was run (the history). */
import { api, type SavedQuery } from '../api.ts';
import { locale, t } from '../i18n.ts';
import { askName } from './change.ts';
import { openQuery } from './queryTab.ts';
import { connection } from './session.ts';
import { activate, addTab, openTabs } from './tabs.ts';
import { ask, button, copy, el, fail, showMenu } from './ui.ts';

/** Show changes in the tab, when it is open. */
export function refreshQueries(): void {
  void openTabs.find((tab) => tab.kind === 'queries')?.reload();
}

export function openQueries(): void {
  const existing = openTabs.find((tab) => tab.kind === 'queries');
  if (existing) return activate(existing);
  if (!connection) return;
  const { id } = connection;
  const page = el('div', 'page');
  const bar = el('div', 'page-bar');
  const filter = el('input', 'filter');
  filter.type = 'search';
  filter.placeholder = t('dbw.filterQueries');
  filter.setAttribute('aria-label', filter.placeholder);
  const keep = el('label', 'check-field');
  const keepInput = el('input');
  keepInput.type = 'checkbox';
  keep.append(keepInput, el('span', '', t('dbw.keepHistory')));
  const clearButton = button(t('dbw.clearHistory'), 'btn small danger-text', () => void clear());
  bar.append(filter, el('span', 'spacer'), keep, clearButton);
  const savedList = el('ul', 'queries');
  const historyList = el('ul', 'queries');
  const body = el('div', 'queries-body');
  body.append(el('h4', '', t('dbw.savedQueries')), savedList, el('h4', '', t('dbw.history')), historyList);
  page.append(bar, body);

  let show = () => {};

  async function load(): Promise<void> {
    try {
      const { saved, history, historyOff } = await api.dbQueries(id);
      keepInput.checked = !historyOff;
      clearButton.disabled = history.length === 0;
      show = () => {
        const words = filter.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
        const matches = (text: string) => words.every((word) => text.toLowerCase().includes(word));
        const times = new Intl.DateTimeFormat(locale(), { dateStyle: 'medium', timeStyle: 'short' });
        const savedItems = saved.filter((query) => matches(`${query.name} ${query.sql}`)).map((query) => item(query.name, query.sql, query));
        const past = history
          .filter((entry) => matches(entry.sql))
          .map((entry) => item(`${times.format(entry.at)}${entry.ok ? '' : ` · ${t('dbw.historyFailed')}`}`, entry.sql, null));
        savedList.replaceChildren(...(savedItems.length ? savedItems : [el('li', 'muted', words.length ? t('dbw.noQueryMatch') : t('dbw.noSaved'))]));
        historyList.replaceChildren(...(past.length ? past : [el('li', 'muted', words.length ? t('dbw.noQueryMatch') : t('dbw.noHistory'))]));
      };
      show();
    } catch (err) {
      fail(err);
    }
  }

  function item(title: string, sql: string, saved: SavedQuery | null): HTMLElement {
    const row = el('li');
    const open = button('', 'query-item', () => openQuery(sql, saved));
    open.append(el('span', saved ? 'query-name' : 'muted', title), el('code', '', sql.replace(/\s+/g, ' ').slice(0, 300)));
    open.title = sql.slice(0, 2000);
    row.append(open);
    row.addEventListener('contextmenu', (event) => {
      event.preventDefault();
      showMenu(event.clientX, event.clientY, [
        { label: t('dbw.openQuery'), run: () => openQuery(sql, saved) },
        { label: t('dbw.copySql'), run: () => void copy(sql) },
        ...(saved
          ? [null, { label: t('dbw.renameTable'), run: () => void rename(saved) }, { label: t('dbw.dropItem'), danger: true, run: () => void remove(saved) }]
          : []),
      ]);
    });
    return row;
  }

  async function rename(query: SavedQuery): Promise<void> {
    const name = await askName(t('dbw.renameTitle', { name: query.name }), query.name);
    if (!name || name === query.name) return;
    try {
      await api.dbQuerySave(id, query.id, name, query.sql);
      openTabs.find((tab) => tab.key === `saved:${query.id}`)?.renamed?.(name);
    } catch (err) {
      fail(err);
    }
    await load();
  }

  async function remove(query: SavedQuery): Promise<void> {
    if (!(await ask({ title: t('dbw.dropObjectTitle', { name: query.name }), confirm: t('dbw.drop'), danger: true }))) return;
    await api.dbQueryDelete(id, query.id).catch(fail);
    await load();
  }

  async function clear(): Promise<void> {
    if (!(await ask({ title: t('dbw.clearHistoryTitle'), confirm: t('dbw.clearHistory'), danger: true }))) return;
    await api.dbHistoryClear(id).catch(fail);
    await load();
  }

  filter.addEventListener('input', () => show());
  keepInput.addEventListener('change', () => void api.dbHistorySet(id, keepInput.checked).catch(fail).then(load));
  addTab({ kind: 'queries', key: 'queries', page, title: t('dbw.queries'), reload: load }, '☰');
  void load();
}
