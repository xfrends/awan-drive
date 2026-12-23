/**
 * Where each statement of a text starts and ends, the way the core splits them (db/split.rs):
 * quotes, comments, PostgreSQL's `$tag$` strings, and the bodies of routines and triggers.
 */
import type { Engine } from '../api.ts';

const ROUTINES = /^(FUNCTION|PROCEDURE|TRIGGER|EVENT)$/;
const OTHERS = /^(TABLE|VIEW|INDEX|DATABASE|SCHEMA|SEQUENCE|TYPE|USER|ROLE|RULE|DOMAIN|EXTENSION)$/;

/** After these comes a name or a value, so BEGIN or END there is a column. */
const WANTS_NAME = /^([^\w);:'"`\u0080-\uffff]|SET|SELECT|DISTINCT|FROM|INTO|UPDATE|WHERE|HAVING|ON|BY|OF|AND|OR|XOR|NOT|IN|LIKE|BETWEEN)$/;

export function statementRanges(engine: Engine, sql: string): [number, number][] {
  const mysql = engine === 'mysql';
  const postgres = engine === 'postgres';
  const ranges: [number, number][] = [];
  let start = 0;
  let i = 0;
  /** Something to run was seen since `start`. */
  let filled = false;
  let words = 0;
  let body: 'unknown' | 'plain' | 'routine' = 'unknown';
  /** The word, or the sign, before this one (`'` after a string). */
  let previous = '';
  let blocks: ('begin' | 'case')[] = [];
  /** What the last END closed. */
  let closed: 'begin' | 'case' | undefined;
  let parens = 0;

  const end = (at: number) => {
    if (filled) ranges.push([start, at]);
    start = at;
    [filled, words, body, previous, blocks, closed, parens] = [false, 0, 'unknown', '', [], undefined, 0];
  };
  const word = (raw: string) => {
    words += 1;
    const text = raw.toUpperCase();
    if (words === 1 && text !== 'CREATE') body = 'plain';
    if (body === 'plain') return;
    if (body === 'unknown') {
      if (ROUTINES.test(text) && !(postgres && text === 'TRIGGER') && (mysql || text !== 'EVENT')) body = 'routine';
      else if (OTHERS.test(text) || text === 'TRIGGER') body = 'plain';
    } else if (text === 'BEGIN') {
      if (parens <= 0 && !WANTS_NAME.test(previous)) blocks.push('begin');
    } else if (text === 'CASE') {
      if (blocks.length > 0 && previous !== '.' && previous !== 'END') blocks.push('case');
    } else if (text === 'END') {
      const top = blocks.at(-1);
      const ends = top === 'begin' ? /^(;|BEGIN|ATOMIC)$/.test(previous) : top === 'case' && !WANTS_NAME.test(previous) && !/^(CASE|WHEN|THEN|ELSE)$/.test(previous);
      closed = ends ? blocks.pop() : undefined;
    } else if (previous === 'END' && closed && /^(IF|LOOP|WHILE|REPEAT|FOR)$/.test(text)) {
      // `END IF` closes something that was not counted.
      blocks.push(closed);
      closed = undefined;
    }
    previous = text;
  };

  while (i < sql.length) {
    const c = sql[i]!;
    const next = sql[i + 1];
    if (c === "'" || c === '"' || c === '`') {
      const escapes = (mysql && c !== '`') || (postgres && c === "'" && /(^|[^\w])e$/i.test(sql.slice(Math.max(0, i - 2), i)));
      i++;
      // Doubled, a quote stands for itself and the string goes on.
      while (i < sql.length && (sql[i] !== c || sql[i + 1] === c)) i += sql[i] === c || (escapes && sql[i] === '\\') ? 2 : 1;
      i++;
      filled = true;
      previous = "'";
    } else if ((c === '-' && next === '-' && (!mysql || /^\s?$/.test(sql[i + 2] ?? ''))) || (c === '#' && mysql)) {
      while (i < sql.length && sql[i] !== '\n') i++;
    } else if (c === '/' && next === '*') {
      if (mysql && /^\/\*M?!/.test(sql.slice(i, i + 4))) filled = true;
      let open = 1;
      i += 2;
      while (i < sql.length && open > 0) {
        if (sql.startsWith('*/', i)) [open, i] = [open - 1, i + 2];
        else if (postgres && sql.startsWith('/*', i)) [open, i] = [open + 1, i + 2];
        else i++;
      }
    } else if (c === '$' && postgres && /^\$([A-Za-z_]\w*)?\$/.test(sql.slice(i, i + 70))) {
      const tag = sql.slice(i, sql.indexOf('$', i + 1) + 1);
      const close = sql.indexOf(tag, i + tag.length);
      i = close < 0 ? sql.length : close + tag.length;
      filled = true;
      previous = "'";
    } else if (c === ';' && blocks.length === 0 && (parens <= 0 || !postgres)) {
      i++;
      end(i);
    } else if (/[\w\u0080-\uffff]/.test(c)) {
      const from = i;
      while (i < sql.length && /[\w$\u0080-\uffff]/.test(sql[i]!)) i++;
      word(sql.slice(from, i));
      filled = true;
    } else {
      if (c === '(') parens += 1;
      if (c === ')') parens -= 1;
      if (!/\s/.test(c)) {
        if (c !== ';') filled = true;
        previous = c;
      }
      i++;
    }
  }
  if (filled) ranges.push([start, sql.length]);
  return ranges;
}
