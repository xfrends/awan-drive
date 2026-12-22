/** What the server is doing, for whom, and a way to stop it (MariaDB, MySQL and PostgreSQL). */
import { api, asAppError, type Process } from '../api.ts';
import { t } from '../i18n.ts';
import { engine, sessionId } from './session.ts';
import { activate, addTab, openTabs } from './tabs.ts';
import { ask, button, checkField, copy, el, errorText, fail, showMenu, toast } from './ui.ts';

const EVERY = 3000;

export function openProcesses(): void {
  const existing = openTabs.find((tab) => tab.kind === 'processes');
  if (existing) return activate(existing);
  if (engine === 'sqlite') return;
  const page = el('div', 'page');
  const bar = el('div', 'page-bar');
  const auto = checkField(t('dbw.autoRefresh'), true);
  bar.append(button(t('dbw.refresh'), 'btn small', () => void load()), auto.node);
  const body = el('div', 'page-body');
  page.append(bar, body);

  let loading = false;
  async function load(): Promise<void> {
    if (!sessionId || loading) return;
    loading = true;
    try {
      render(await api.dbProcesses(sessionId));
    } catch (err) {
      auto.input.checked = false;
      body.replaceChildren(el('p', 'error pad', errorText(asAppError(err))));
    } finally {
      loading = false;
    }
  }

  function render(processes: Process[]): void {
    const table = el('table', 'grid processes');
    const head = el('tr');
    for (const label of ['ID', t('dbw.procUser'), t('dbw.procFrom'), t('dbw.database'), t('dbw.procState'), t('dbw.procSeconds'), 'SQL']) head.append(el('th', '', label));
    const thead = el('thead');
    thead.append(head);
    const tbody = el('tbody');
    for (const process of processes) {
      const tr = el('tr', process.own ? 'own' : '');
      const sql = el('td', '', process.sql.replace(/\s+/g, ' ').slice(0, 200));
      sql.title = process.sql.slice(0, 2000);
      tr.append(el('td', '', process.id), el('td', '', process.user), el('td', '', process.from), el('td', '', process.database), el('td', '', process.own ? `${process.state} · ${t('dbw.procOwn')}` : process.state), el('td', '', process.seconds), sql);
      tr.addEventListener('contextmenu', (event) => {
        event.preventDefault();
        showMenu(event.clientX, event.clientY, [
          { label: t('dbw.procStop'), disabled: process.own, run: () => void end(process, false) },
          { label: t('dbw.procEnd'), disabled: process.own, danger: true, run: () => void end(process, true) },
          null,
          { label: t('dbw.copySql'), disabled: !process.sql, run: () => void copy(process.sql) },
        ]);
      });
      tbody.append(tr);
    }
    table.append(thead, tbody);
    body.replaceChildren(table);
  }

  async function end(process: Process, connection: boolean): Promise<void> {
    if (!sessionId) return;
    const sure = await ask({
      title: t(connection ? 'dbw.procEndTitle' : 'dbw.procStopTitle', { id: process.id }),
      text: t(connection ? 'dbw.procEndText' : 'dbw.procStopText', { user: process.user, from: process.from }),
      confirm: t(connection ? 'dbw.procEndDo' : 'dbw.stop'),
      danger: true,
    });
    if (!sure) return;
    try {
      await api.dbEndProcess(sessionId, process.id, connection);
      toast(t('dbw.procAsked'));
    } catch (err) {
      fail(err);
    }
    await load();
  }

  const timer = window.setInterval(() => {
    // The menu belongs to a row: leave the rows alone while it is open.
    if (auto.input.checked && !page.hidden && document.querySelector('#menu')?.hasAttribute('hidden')) void load();
  }, EVERY);
  addTab({ kind: 'processes', key: '', page, title: t('dbw.processes'), reload: load, closed: () => clearInterval(timer) }, '≡');
  void load();
}
