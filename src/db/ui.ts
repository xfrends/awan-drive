/** Parts every piece of the database window uses: elements, messages, questions, menus, grids. */
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { asAppError, type AppError, type CellJson, type ResultSet } from '../api.ts';
import { formatBytes } from '../format.ts';
import { t } from '../i18n.ts';
import { messageOf } from '../messages.ts';

export const inApp = '__TAURI_INTERNALS__' in window;

export const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const toastEl = $('#toast');
export const menuEl = $('#menu');
export const modal = $('#modal');
export const modalForm = modal.querySelector('form')!;
const modalTitle = $('#modal-title');
const modalText = $('#modal-text');
const modalFields = $('#modal-fields');
const modalError = $('#modal-error');
const modalYes = $<HTMLButtonElement>('#modal-yes');
const modalNo = $<HTMLButtonElement>('#modal-no');

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, className = '', text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text; // textContent everywhere: data comes from the server
  return node;
}

export function button(label: string, className: string, action: () => void): HTMLButtonElement {
  const node = el('button', className, label);
  node.type = 'button';
  node.addEventListener('click', action);
  return node;
}

/** A tick box with its label. */
export function checkField(label: string, on: boolean): { node: HTMLElement; input: HTMLInputElement } {
  const node = el('label', 'check-field');
  const input = el('input');
  input.type = 'checkbox';
  input.checked = on;
  node.append(input, el('span', '', label));
  return { node, input };
}

export function errorText(error: AppError): string {
  return error.code === 'db_error' ? error.detail : `${messageOf(error)} (${error.detail})`;
}

let toastTimer = 0;
export function toast(text: string, kind: 'error' | 'ok' | 'warn' = 'ok'): void {
  toastEl.textContent = text;
  toastEl.className = `toast ${kind}`;
  toastEl.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toastEl.hidden = true), kind === 'error' ? 9000 : 4000);
}

export function fail(err: unknown): void {
  const error = asAppError(err);
  toast(errorText(error), 'error');
  // The bar with Commit and Rollback has to go (session.ts).
  if (error.code === 'db_tx_ended') window.dispatchEvent(new Event('db-tx-ended'));
}

// ---------- Questions and forms ----------

export interface Question {
  title: string;
  text?: string;
  confirm: string;
  danger?: boolean;
  /** Form fields put in the card; `check` reads them and returns a problem or null. */
  fields?: HTMLElement[];
  check?: () => string | null;
  /** A wider card, for grids. */
  wide?: boolean;
  /** Nothing to decide: one button. */
  info?: boolean;
}

export function ask(question: Question): Promise<boolean> {
  hideMenu();
  modalTitle.textContent = question.title;
  modalText.textContent = question.text ?? '';
  modalText.hidden = !question.text;
  modalFields.replaceChildren(...(question.fields ?? []));
  modalFields.hidden = !question.fields;
  modalError.hidden = true;
  modalYes.textContent = question.confirm;
  modalYes.classList.toggle('danger', Boolean(question.danger));
  modalNo.hidden = Boolean(question.info);
  modalForm.classList.toggle('wide', Boolean(question.wide));
  modal.hidden = false;
  const first = modalFields.querySelector<HTMLElement>('input:not(:disabled), textarea:not(:disabled)');
  (first ?? modalYes).focus();
  return new Promise((resolve) => {
    const finish = (value: boolean) => {
      modal.hidden = true;
      modalForm.onsubmit = null;
      modalNo.onclick = null;
      modal.onkeydown = null;
      resolve(value);
    };
    modalForm.onsubmit = (event) => {
      event.preventDefault();
      const problem = question.check?.() ?? null;
      if (problem) {
        modalError.textContent = problem;
        modalError.hidden = false;
        return;
      }
      finish(true);
    };
    modalNo.onclick = () => finish(false);
    modal.onkeydown = (event) => {
      if (event.key === 'Escape') finish(false);
    };
  });
}

// ---------- Right-click menu ----------

export interface MenuItem {
  label: string;
  run: () => void;
  disabled?: boolean;
  danger?: boolean;
}

export function showMenu(x: number, y: number, items: (MenuItem | null)[]): void {
  menuEl.replaceChildren(
    ...items.map((item) => {
      if (!item) return el('hr');
      const node = button(item.label, item.danger ? 'danger' : '', () => {
        hideMenu();
        item.run();
      });
      node.disabled = Boolean(item.disabled);
      return node;
    }),
  );
  menuEl.hidden = false;
  const { width, height } = menuEl.getBoundingClientRect();
  menuEl.style.left = `${Math.min(x, innerWidth - width - 4)}px`;
  menuEl.style.top = `${Math.min(y, innerHeight - height - 4)}px`;
}

export function hideMenu(): void {
  menuEl.hidden = true;
}

export async function copy(text: string): Promise<void> {
  await (inApp ? writeText(text) : navigator.clipboard.writeText(text)).catch(() => {});
}

// ---------- Values ----------

export function cellText(value: CellJson): string {
  if (value === null) return 'NULL';
  if (typeof value === 'string') return value;
  return `${t('dbw.binary')} · ${formatBytes(value.binary)}`;
}

export function cellNode(value: CellJson): HTMLTableCellElement {
  const td = el('td');
  if (value === null) {
    td.append(el('span', 'null', 'NULL'));
  } else if (typeof value === 'string') {
    td.textContent = value.length > 300 ? `${value.slice(0, 300)}…` : value;
    if (value.length > 40 || value.includes('\n')) td.title = value.slice(0, 2000);
  } else {
    td.append(el('span', 'binary', cellText(value)));
    td.title = `0x${value.hex}${value.binary > value.hex.length / 2 ? '…' : ''}`;
  }
  return td;
}

/** A results grid; `onCell` makes the rows interactive (table tabs). */
export function grid(result: ResultSet, head?: (th: HTMLTableCellElement, column: string) => void): HTMLTableElement {
  const table = el('table', 'grid');
  const thead = el('thead');
  const headRow = el('tr');
  headRow.append(el('th', 'num', '#'));
  for (const column of result.columns) {
    const th = el('th', '', column);
    head?.(th, column);
    headRow.append(th);
  }
  thead.append(headRow);
  const tbody = el('tbody');
  result.rows.forEach((row, index) => {
    const tr = el('tr');
    tr.dataset.index = String(index);
    tr.append(el('td', 'num', String(index + 1)));
    for (const value of row) tr.append(cellNode(value));
    tbody.append(tr);
  });
  table.append(thead, tbody);
  return table;
}
