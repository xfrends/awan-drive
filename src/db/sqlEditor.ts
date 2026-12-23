/** The SQL editor (CodeMirror) of query and object tabs: colours, find and replace, and completion
 *  of tables and columns. */
import { acceptCompletion, autocompletion, completionStatus, moveCompletionSelection } from '@codemirror/autocomplete';
import { indentWithTab, isolateHistory } from '@codemirror/commands';
import { MySQL, PostgreSQL, sql, SQLite, type SQLNamespace } from '@codemirror/lang-sql';
import { syntaxHighlighting } from '@codemirror/language';
import { Compartment, EditorState, Prec, Transaction } from '@codemirror/state';
import { EditorView, keymap, placeholder } from '@codemirror/view';
import { classHighlighter } from '@lezer/highlight';
import { basicSetup } from 'codemirror';
import { api, type TableColumns } from '../api.ts';
import { lang, t } from '../i18n.ts';
import { engine, sessionId, tables } from './session.ts';
import { currentDatabase } from './tree.ts';
import { el } from './ui.ts';

export interface SqlEditor {
  dom: HTMLElement;
  value: string;
  readonly selection: { from: number; to: number };
  /** Replace a part, as one step to undo. */
  replace(from: number, to: number, text: string): void;
  setReadOnly(on: boolean): void;
  focus(): void;
  destroy(): void;
}

export interface EditorOptions {
  value?: string;
  placeholder?: string;
  className?: string;
  onChange?: () => void;
  /** Keys as CodeMirror names them (`Mod-Enter`). */
  keys?: Record<string, () => void>;
}

const language = new Compartment();
const readOnly = new Compartment();
const views = new Set<EditorView>();
let columns: TableColumns[] = [];

const COMMON = new Set(
  `SELECT FROM WHERE AND OR NOT NULL IN IS LIKE BETWEEN EXISTS AS ON JOIN LEFT RIGHT INNER OUTER GROUP BY ORDER HAVING LIMIT OFFSET
  DISTINCT UNION ALL ASC DESC CASE WHEN THEN ELSE END INSERT INTO VALUES UPDATE SET DELETE CREATE TABLE VIEW INDEX ALTER ADD DROP
  COLUMN PRIMARY KEY FOREIGN REFERENCES DEFAULT UNIQUE CHECK WITH BEGIN COMMIT ROLLBACK COUNT SUM AVG MIN MAX`.split(/\s+/),
);

/** `.` separates levels in names given to the completion. */
const escaped = (name: string) => name.replaceAll('.', '\\.');

function sqlLanguage() {
  const known = new Map(columns.map((each) => [`${each.schema}\u0000${each.name}`, each.columns]));
  const namespace: Record<string, Record<string, SQLNamespace> | readonly string[]> = {};
  for (const table of tables) {
    const names = known.get(`${table.schema}\u0000${table.name}`) ?? [];
    if (engine === 'postgres') {
      const schema = (namespace[escaped(table.schema)] ??= {}) as Record<string, SQLNamespace>;
      schema[escaped(table.name)] = names;
    } else {
      namespace[escaped(table.name)] = names;
    }
  }
  return sql({
    dialect: engine === 'postgres' ? PostgreSQL : engine === 'sqlite' ? SQLite : MySQL,
    schema: namespace,
    defaultSchema: engine === 'postgres' ? 'public' : undefined,
    upperCaseKeywords: true,
    // The dialects list hundreds of words: `sel` is SELECT, not SELF.
    keywordCompletion: (label, type) => ({ label, type, boost: COMMON.has(label.toUpperCase()) ? 1 : -1 }),
  });
}

/** Offer the tables there are now, then their columns once the server has listed them. */
export async function refreshCompletion(): Promise<void> {
  if (!sessionId || views.size === 0) return;
  const apply = () => {
    for (const view of views) view.dispatch({ effects: language.reconfigure(sqlLanguage()) });
  };
  apply();
  const database = currentDatabase();
  try {
    const found = await api.dbColumns(sessionId, database);
    if (database !== currentDatabase()) return;
    columns = found;
    apply();
  } catch {
    // Completion does without the columns.
  }
}

/** Tab takes the suggestion chosen, or the first. */
function completeFirst(view: EditorView): boolean {
  if (completionStatus(view.state) !== 'active') return false;
  return acceptCompletion(view) || (moveCompletionSelection(true)(view) && acceptCompletion(view));
}

/** CodeMirror's own words (the find panel). */
const INDONESIAN = {
  Find: 'Cari',
  Replace: 'Ganti dengan',
  next: 'berikutnya',
  previous: 'sebelumnya',
  all: 'semua',
  'match case': 'huruf besar/kecil',
  'by word': 'kata utuh',
  regexp: 'regexp',
  replace: 'ganti',
  'replace all': 'ganti semua',
  close: 'tutup',
};

export function createEditor(options: EditorOptions = {}): SqlEditor {
  const dom = el('div', `editor ${options.className ?? ''}`.trim());
  const keys = Object.entries(options.keys ?? {}).map(([key, action]) => ({
    key,
    preventDefault: true,
    run: () => {
      action();
      return true;
    },
  }));
  const view = new EditorView({
    parent: dom,
    state: EditorState.create({
      doc: options.value ?? '',
      extensions: [
        Prec.highest(keymap.of(keys)),
        keymap.of([{ key: 'Tab', run: completeFirst }, indentWithTab]),
        // Enter ends the line unless a suggestion was chosen with the arrows.
        autocompletion({ selectOnOpen: false }),
        basicSetup,
        language.of(sqlLanguage()),
        readOnly.of([]),
        syntaxHighlighting(classHighlighter),
        EditorView.lineWrapping,
        EditorView.contentAttributes.of({ 'aria-label': 'SQL', spellcheck: 'false' }),
        placeholder(options.placeholder ?? ''),
        EditorState.phrases.of(lang() === 'id' ? INDONESIAN : {}),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) options.onChange?.();
        }),
      ],
    }),
  });
  const first = views.size === 0;
  views.add(view);
  if (first) void refreshCompletion();
  return {
    dom,
    get value() {
      return view.state.doc.toString();
    },
    set value(text) {
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text }, annotations: Transaction.addToHistory.of(false) });
    },
    get selection() {
      const { from, to } = view.state.selection.main;
      return { from, to };
    },
    replace(from, to, text) {
      view.dispatch({ changes: { from, to, insert: text }, scrollIntoView: true, annotations: isolateHistory.of('full') });
    },
    setReadOnly(on) {
      view.dispatch({ effects: readOnly.reconfigure(on ? [EditorState.readOnly.of(true), EditorView.editable.of(false)] : []) });
    },
    focus: () => view.focus(),
    destroy() {
      views.delete(view);
      view.destroy();
    },
  };
}

/** Lay SQL out in lines; throws when it cannot be read. */
export async function formatSql(text: string): Promise<string> {
  const { formatDialect, mysql, postgresql, sqlite } = await import('sql-formatter');
  try {
    return formatDialect(text, { dialect: engine === 'postgres' ? postgresql : engine === 'sqlite' ? sqlite : mysql, tabWidth: 2 });
  } catch {
    // Its own message is about grammar states.
    throw { code: 'db_format', detail: t('dbw.formatFailed') };
  }
}
