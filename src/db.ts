/**
 * A database window: the databases and tables of one connection on the left, tabs on the right.
 * This file connects and closes; the parts are in `db/`: `tree` (databases and tables),
 * `tableTab`, `designer`, `queryTab`, `files` (exports, imports, dumps), `diagram`, `processesTab`, `change` (showing and running schema changes), `session`,
 * `tabs` and `ui`. In safe mode every change waits in a transaction until Commit or Rollback in
 * the top bar.
 */
import { getCurrentWindow } from '@tauri-apps/api/window';
import { api, asAppError, DB_PORTS, ENGINE_NAMES, type DbConnection } from './api.ts';
import { jobRunning } from './db/files.ts';
import { openQuery } from './db/queryTab.ts';
import { connection, finishTx, sessionId, setConnection, setSession, toggleSafeMode, tx } from './db/session.ts';
import { activeTab, openTabs } from './db/tabs.ts';
import { initTree, showDatabases } from './db/tree.ts';
import { $, ask, errorText, hideMenu, inApp, menuEl, modal } from './db/ui.ts';
import { applyI18n, t } from './i18n.ts';

const stateEl = $('#state');

function showState(state: { title: string; text?: string; code?: string; action?: { label: string; danger?: boolean; run: () => void } } | null): void {
  stateEl.hidden = state === null;
  if (!state) return;
  $('#state-title').textContent = state.title;
  $('#state-text').textContent = state.text ?? '';
  const code = $('#state-code');
  code.textContent = state.code ?? '';
  code.hidden = !state.code;
  const action = $<HTMLButtonElement>('#state-action');
  action.hidden = !state.action;
  if (state.action) {
    action.textContent = state.action.label;
    action.classList.toggle('danger', Boolean(state.action.danger));
    action.onclick = state.action.run;
  }
}

function addressOf(target: DbConnection): string {
  if (target.engine === 'sqlite') return target.path;
  return `${target.username}@${target.host}${target.port === DB_PORTS[target.engine] ? '' : `:${target.port}`}`;
}

async function connect(trustNew: boolean): Promise<void> {
  if (!connection) return;
  const target = connection;
  showState({ title: t('files.connecting'), text: t('dbw.connectingTo', { address: addressOf(target) }) });
  try {
    const opened = await api.dbOpen(target.id, trustNew);
    setSession(opened);
    $('#db-address').textContent = `${addressOf(target)} · ${opened.serverVersion}`;
    showState(null);
    await showDatabases(opened.databases, opened.current);
  } catch (err) {
    const error = asAppError(err);
    if (error.code === 'hostkey_unknown') {
      return showState({
        title: t('term.trustTitle'),
        text: t('dbw.trustText'),
        code: error.detail,
        action: { label: t('term.trust'), run: () => void connect(true) },
      });
    }
    if (error.code === 'hostkey_changed') {
      return showState({
        title: t('term.changedTitle'),
        text: t('dbw.changedText'),
        code: error.detail,
        action: { label: t('term.retry'), run: () => void connect(false) },
      });
    }
    showState({
      title: t('term.cannotConnect'),
      text: errorText(error),
      action: { label: t('term.retry'), run: () => void connect(false) },
    });
  }
}

async function closeWindow(): Promise<void> {
  if (openTabs.some((tab) => tab.dirty?.())) {
    const sure = await ask({ title: t('dbw.closeDesignTitle'), text: t('dbw.discardText'), confirm: t('dbw.discard'), danger: true });
    if (!sure) return;
  }
  if (jobRunning()) {
    const sure = await ask({ title: t('dbw.closeJobTitle'), text: t('dbw.closeJobText'), confirm: t('dbw.closeJobDo'), danger: true });
    if (!sure) return;
  }
  if (tx.pending > 0) {
    const sure = await ask({ title: t('dbw.closeTitle'), text: t('dbw.closeText', { count: tx.pending }), confirm: t('dbw.closeConfirm'), danger: true });
    if (!sure) return;
  }
  if (sessionId) await api.dbClose(sessionId).catch(() => {});
  if (inApp) void getCurrentWindow().destroy();
  else window.close();
}

async function init(): Promise<void> {
  applyI18n();
  $('#safe-mode').addEventListener('change', () => void toggleSafeMode());
  $('#tx-commit').addEventListener('click', () => void finishTx(true));
  $('#tx-rollback').addEventListener('click', () => void finishTx(false));
  $('#new-query').addEventListener('click', () => openQuery());
  initTree();
  addEventListener('mousedown', (event) => {
    if (!menuEl.contains(event.target as Node)) hideMenu();
  });
  addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && !menuEl.hidden) hideMenu();
    const ctrl = event.ctrlKey || event.metaKey;
    if (ctrl && event.key.toLowerCase() === 't' && modal.hidden && !jobRunning()) {
      event.preventDefault();
      openQuery();
    }
    if (ctrl && event.key.toLowerCase() === 'w' && activeTab && modal.hidden && !jobRunning()) {
      event.preventDefault();
      activeTab.close();
    }
    if (event.key === 'F5' && activeTab && modal.hidden && !jobRunning()) {
      event.preventDefault();
      void activeTab.reload();
    }
  });
  addEventListener('resize', hideMenu);
  addEventListener('blur', hideMenu);
  if (inApp) {
    void getCurrentWindow().onCloseRequested((event) => {
      event.preventDefault();
      void closeWindow();
    });
  }

  const id = new URLSearchParams(location.search).get('id');
  const all = await api.dbList().catch(() => [] as DbConnection[]);
  setConnection(all.find((candidate) => candidate.id === id) ?? (inApp ? null : (all[0] ?? null)));
  if (!connection) {
    showState({ title: t('term.cannotConnect'), text: t('err.db_not_found') });
    return;
  }
  document.title = `${connection.name} — Awan Drive`;
  $('#db-name').textContent = connection.name;
  $('#db-kind').textContent = ENGINE_NAMES[connection.engine];
  await connect(false);
}

void init();
