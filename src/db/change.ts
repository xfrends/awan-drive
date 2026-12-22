/** Changes to databases and tables: show the SQL, run it, and refresh what it touched. */
import { api, asAppError, type SchemaChange, type SchemaDone } from '../api.ts';
import { t } from '../i18n.ts';
import { sessionId, setTx, tx } from './session.ts';
import { ask, el, errorText, fail, toast } from './ui.ts';

export interface ChangeQuestion {
  title: string;
  confirm: string;
  danger?: boolean;
  /** Said before the SQL. */
  text?: string;
  /** The user must type this to go on. */
  typeName?: string;
  /** Sent beside the plan; the SQL shown has a mark in its place. */
  password?: string | null;
}

/**
 * Ask the core for the SQL, show it, and run it once confirmed. Returns what came of it, or null
 * when it did not run (refused, cancelled, or failed: the user has been told).
 */
export async function applyChange(change: SchemaChange, question: ChangeQuestion): Promise<SchemaDone | null> {
  if (!sessionId) return null;
  try {
    const plan = await api.dbPlan(sessionId, change);
    if (plan.statements.length === 0) {
      toast(t('dbw.nothingToChange'));
      return null;
    }
    const waits = plan.mode === 'transaction' && tx.safeMode;
    if (plan.mode !== 'transaction' && tx.open) {
      toast(t('dbw.finishFirst'), 'warn');
      return null;
    }
    const sql = el('pre', 'sql', plan.statements.map((statement) => `${statement};`).join('\n\n'));
    const note = el('p', waits ? 'muted' : 'warn-text', waits ? t('dbw.planWaits') : t('dbw.planNow'));
    const fields: HTMLElement[] = [sql, note];
    const typed = el('input', 'filter');
    if (question.typeName) {
      const label = el('label', 'form-field');
      typed.autocomplete = 'off';
      typed.spellcheck = false;
      label.append(el('span', '', t('dbw.typeName', { name: question.typeName })), typed);
      fields.push(label);
    }
    const sure = await ask({
      ...question,
      fields,
      check: () => (question.typeName && typed.value !== question.typeName ? t('dbw.typeNameWrong') : null),
    });
    if (!sure || !sessionId) return null;
    const done = await api.dbRunPlan(sessionId, plan, question.password ?? null);
    setTx(done.tx);
    toast(waits ? t('dbw.changedSafe', { count: done.tx.pending }) : t('dbw.changedSaved'));
    return done;
  } catch (err) {
    const error = asAppError(err);
    if (error.code === 'db_partly_done') toast(errorText(error), 'error');
    else fail(err);
    return null;
  }
}

/** A labelled text field for a question. */
export function textField(label: string, value = ''): { node: HTMLElement; input: HTMLInputElement } {
  const node = el('label', 'form-field');
  const input = el('input', 'filter');
  input.value = value;
  input.autocomplete = 'off';
  input.spellcheck = false;
  node.append(el('span', '', label), input);
  return { node, input };
}

export function selectField(label: string, options: string[], value: string, empty?: string): { node: HTMLElement; input: HTMLSelectElement } {
  const node = el('label', 'form-field');
  const input = el('select');
  if (empty !== undefined) input.append(new Option(empty, ''));
  input.append(...options.map((option) => new Option(option, option)));
  input.value = value;
  node.append(el('span', '', label), input);
  return { node, input };
}

/** Ask for one name; null when cancelled. */
export async function askName(title: string, value = ''): Promise<string | null> {
  const { node, input } = textField(t('dbw.name'), value);
  const sure = await ask({ title, confirm: t('dbw.next'), fields: [node], check: () => (input.value.trim() ? null : t('dbw.needName')) });
  return sure ? input.value.trim() : null;
}
