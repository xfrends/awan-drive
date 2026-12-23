/** The window's session: its connection, tables, and the state of its transaction. */
import { api, type DbConnection, type DbOpened, type Engine, type ObjectInfo, type Relation, type TableInfo, type TxState } from '../api.ts';
import { t } from '../i18n.ts';
import { openTabs } from './tabs.ts';
import { loadTables } from './tree.ts';
import { $, ask, fail, toast } from './ui.ts';

const safeInput = $<HTMLInputElement>('#safe-mode');
const txBar = $('#tx-bar');
const txText = $('#tx-text');

// Read anywhere (imports follow changes); changed only through the functions below.
export let connection: DbConnection | null = null;
export let sessionId: string | null = null;
export let engine: Engine = 'mysql';
export let tables: TableInfo[] = [];
/** Everything beside tables and views. */
export let objects: ObjectInfo[] = [];
/** The foreign keys of the database in use; none until they are loaded. */
export let relations: Relation[] = [];
export let tx: TxState = { safeMode: true, open: false, pending: 0 };

export function setConnection(next: DbConnection | null): void {
  connection = next;
}

export function setSession(opened: DbOpened): void {
  sessionId = opened.sessionId;
  engine = opened.engine;
  setTx(opened.tx);
}

export function setTables(next: TableInfo[], others: ObjectInfo[]): void {
  tables = next;
  objects = others;
}

export function setRelations(next: Relation[]): void {
  relations = next;
}

// ---------- Transaction state ----------

export function setTx(next: TxState): void {
  tx = next;
  safeInput.checked = tx.safeMode;
  txBar.hidden = !tx.open;
  txText.textContent = tx.pending > 0 ? t('dbw.pending', { count: tx.pending }) : t('dbw.txOpen');
  document.body.classList.toggle('unsafe', !tx.safeMode);
}

// The server ended the transaction by itself.
window.addEventListener('db-tx-ended', () => {
  if (sessionId) void api.dbTx(sessionId).then(setTx, () => {});
});

export async function finishTx(commit: boolean): Promise<void> {
  if (!sessionId) return;
  if (!commit && tx.pending > 0) {
    const sure = await ask({ title: t('dbw.rollbackTitle'), text: t('dbw.rollbackText', { count: tx.pending }), confirm: t('dbw.rollback'), danger: true });
    if (!sure) return;
  }
  try {
    setTx(commit ? await api.dbCommit(sessionId) : await api.dbRollback(sessionId));
    toast(commit ? t('dbw.committed') : t('dbw.rolledBack'));
    // Tables may have come or gone with the transaction.
    await loadTables();
    for (const tab of openTabs) if (tab.kind !== 'query' && !tab.dirty?.()) void tab.reload();
  } catch (err) {
    fail(err);
  }
}

export async function toggleSafeMode(): Promise<void> {
  if (!sessionId) return;
  const on = safeInput.checked;
  if (!on) {
    const sure = await ask({ title: t('dbw.unsafeTitle'), text: t('dbw.unsafeText'), confirm: t('dbw.unsafeConfirm'), danger: true });
    if (!sure) return setTx(tx);
  }
  try {
    setTx(await api.dbSafeMode(sessionId, on));
  } catch (err) {
    setTx(tx);
    fail(err);
  }
}
