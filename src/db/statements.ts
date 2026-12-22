/**
 * Where each statement of a text starts and ends, the way the core splits them (db/split.rs):
 * quotes, comments, PostgreSQL's `$tag$` strings, and the bodies of routines and triggers.
 */
import type { Engine } from '../api.ts';

const ROUTINES = /^(FUNCTION|PROCEDURE|TRIGGER|EVENT)$/;
const OTHERS = /^(TABLE|VIEW|INDEX|DATABASE|SCHEMA|SEQUENCE|TYPE|USER|ROLE|RULE|DOMAIN|EXTENSION)$/;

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
  let previous = '';
  let depth = 0;
  let parens = 0;

  const end = (at: number) => {
    if (filled) ranges.push([start, at]);
    start = at;
    [filled, words, body, previous, depth, parens] = [false, 0, 'unknown', '', 0, 0];
  };
  const word = (raw: string) => {
    words += 1;
    const text = raw.toUpperCase();
    if (words === 1 && text !== 'CREATE') body = 'plain';
    if (body === 'plain') return;
    if (body === 'unknown') {
      if (ROUTINES.test(text) && !(postgres && text === 'TRIGGER') && (mysql || text !== 'EVENT')) body = 'routine';
      else if (OTHERS.test(text) || text === 'TRIGGER') body = 'plain';
    } else if (text === 'BEGIN' || (text === 'CASE' && depth > 0 && previous !== 'END')) depth += 1;
    else if (text === 'END') depth -= 1;
    else if (previous === 'END' && /^(IF|LOOP|WHILE|REPEAT|FOR)$/.test(text)) depth += 1;
    previous = text;
  };

  while (i < sql.length) {
    const c = sql[i]!;
    const next = sql[i + 1];
    if (c === "'" || c === '"' || c === '`') {
      const escapes = (mysql && c !== '`') || (postgres && c === "'" && /(^|[^\w])e$/i.test(sql.slice(Math.max(0, i - 2), i)));
      i++;
      while (i < sql.length && sql[i] !== c) i += escapes && sql[i] === '\\' ? 2 : 1;
      i++;
      filled = true;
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
    } else if (c === ';' && depth <= 0 && (parens <= 0 || !postgres)) {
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
      if (c !== ';' && !/\s/.test(c)) filled = true;
      i++;
    }
  }
  if (filled) ranges.push([start, sql.length]);
  return ranges;
}
