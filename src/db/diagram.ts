/** A picture of the tables and how they refer to each other: to look at, not to change. */
import { api, asAppError, type Relation, type TableColumns } from '../api.ts';
import { t } from '../i18n.ts';
import { sessionId, tables } from './session.ts';
import { openTable } from './tableTab.ts';
import { activate, addTab, openTabs } from './tabs.ts';
import { currentDatabase, tableKey, tableTitle } from './tree.ts';
import { button, checkField, el, errorText } from './ui.ts';

const WIDTH = 210;
const HEAD = 28;
const LINE = 18;
const GAP_X = 90;
const GAP_Y = 28;
/** Columns shown in a box; keys come first. */
const SHOWN = 14;

interface Box {
  key: string;
  title: string;
  lines: { name: string; mark: string }[];
  more: number;
  x: number;
  y: number;
  height: number;
  node?: SVGGElement;
}

function svg<K extends keyof SVGElementTagNameMap>(tag: K, attributes: Record<string, string | number> = {}, text?: string): SVGElementTagNameMap[K] {
  const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, String(value));
  if (text !== undefined) node.textContent = text;
  return node;
}

const short = (text: string, length: number) => (text.length > length ? `${text.slice(0, length - 1)}…` : text);

/** Put what is referred to left of what refers to it, and tables without relations below. */
function place(boxes: Box[], links: [string, string][]): void {
  const byKey = new Map(boxes.map((box) => [box.key, box]));
  const linked = new Set(links.flat());
  const level = new Map<string, number>();
  const parents = new Map<string, string[]>();
  for (const [from, to] of links) if (from !== to) parents.set(from, [...(parents.get(from) ?? []), to]);
  const depth = (key: string, above: Set<string>): number => {
    const known = level.get(key);
    if (known !== undefined) return known;
    if (above.has(key)) return 0; // a circle
    above.add(key);
    const found = Math.max(-1, ...(parents.get(key) ?? []).map((parent) => depth(parent, above))) + 1;
    above.delete(key);
    level.set(key, found);
    return found;
  };
  const columns: Box[][] = [];
  for (const box of boxes) if (linked.has(box.key)) (columns[depth(box.key, new Set())] ??= []).push(box);
  let x = 0;
  let bottom = 0;
  for (const column of columns.filter(Boolean)) {
    // Near what they refer to.
    const middle = (box: Box) => {
      const ys = (parents.get(box.key) ?? []).map((key) => byKey.get(key)!).filter((other) => other.x < x).map((other) => other.y + other.height / 2);
      return ys.length ? ys.reduce((a, b) => a + b, 0) / ys.length : Infinity;
    };
    const order = x === 0 ? column : column.map((box): [number, Box] => [middle(box), box]).sort(([a], [b]) => (a === b ? 0 : a - b)).map(([, box]) => box);
    let y = 0;
    let side = x;
    for (const box of order) {
      // A long level goes on in a second column.
      if (y > 1600) [side, y] = [side + WIDTH + 30, 0];
      [box.x, box.y] = [side, y];
      y += box.height + GAP_Y;
      bottom = Math.max(bottom, y);
    }
    x = side + WIDTH + GAP_X;
  }
  // The rest in rows as wide as the picture above.
  const across = Math.max(4, Math.round(x / (WIDTH + 30)));
  let y = bottom ? bottom + 30 : 0;
  const alone = boxes.filter((box) => !linked.has(box.key));
  for (let i = 0; i < alone.length; i += across) {
    const row = alone.slice(i, i + across);
    row.forEach((box, index) => ([box.x, box.y] = [index * (WIDTH + 30), y]));
    y += Math.max(...row.map((box) => box.height)) + GAP_Y;
  }
}

export function openDiagram(): void {
  const existing = openTabs.find((tab) => tab.kind === 'diagram');
  if (existing) return activate(existing);
  const page = el('div', 'page');
  const bar = el('div', 'page-bar');
  const related = checkField(t('dbw.relatedOnly'), false);
  related.input.addEventListener('change', () => draw(true));
  const status = el('span', 'muted');
  bar.append(
    button(t('dbw.refresh'), 'btn small', () => void load()),
    button(t('dbw.fit'), 'btn small', () => fit()),
    button('−', 'btn small', () => zoom(1 / 1.25)),
    button('+', 'btn small', () => zoom(1.25)),
    related.node,
    el('span', 'spacer'),
    status,
  );
  const body = el('div', 'page-body diagram');
  page.append(bar, body);

  let columns: TableColumns[] = [];
  let relations: Relation[] = [];
  let boxes: Box[] = [];
  let canvas = svg('svg');
  let scene = svg('g');
  const view = { x: 0, y: 0, scale: 1 };

  const paint = () => scene.setAttribute('transform', `translate(${view.x} ${view.y}) scale(${view.scale})`);

  function zoom(by: number, atX = body.clientWidth / 2, atY = body.clientHeight / 2): void {
    const scale = Math.min(3, Math.max(0.05, view.scale * by));
    const ratio = scale / view.scale;
    [view.x, view.y, view.scale] = [atX - (atX - view.x) * ratio, atY - (atY - view.y) * ratio, scale];
    paint();
  }

  function fit(): void {
    if (boxes.length === 0) return;
    const right = Math.max(...boxes.map((box) => box.x + WIDTH));
    const bottom = Math.max(...boxes.map((box) => box.y + box.height));
    const left = Math.min(...boxes.map((box) => box.x));
    const top = Math.min(...boxes.map((box) => box.y));
    view.scale = Math.min(1, (body.clientWidth - 40) / (right - left), (body.clientHeight - 40) / (bottom - top));
    if (!(view.scale > 0)) view.scale = 1; // not on screen
    [view.x, view.y] = [20 - left * view.scale, 20 - top * view.scale];
    paint();
  }

  function draw(fresh: boolean): void {
    const known = new Set(columns.map(tableKey));
    const links = relations.filter((each) => known.has(tableKey(each.table)) && known.has(tableKey(each.refTable)));
    const linked = new Set(links.flatMap((each) => [tableKey(each.table), tableKey(each.refTable)]));
    const views = new Set(tables.filter((table) => table.isView).map(tableKey));
    const moved = new Map(fresh ? [] : boxes.map((box) => [box.key, [box.x, box.y] as const]));
    boxes = columns
      .filter((table) => !views.has(tableKey(table)) && (!related.input.checked || linked.has(tableKey(table))))
      .map((table) => {
        const key = tableKey(table);
        const foreign = new Set(links.filter((each) => tableKey(each.table) === key).flatMap((each) => each.columns));
        const lines = table.columns.map((name) => ({ name, mark: [table.keys.includes(name) ? 'PK' : '', foreign.has(name) ? 'FK' : ''].filter(Boolean).join(' ') }));
        const marked = lines.filter((line) => line.mark);
        const all = lines.length <= SHOWN ? lines : [...marked, ...lines.filter((line) => !line.mark)].slice(0, Math.max(SHOWN, marked.length));
        const more = lines.length - all.length;
        return { key, title: tableTitle(table), lines: all, more, x: 0, y: 0, height: HEAD + (all.length + (more ? 1 : 0)) * LINE + 8 };
      });
    place(boxes, links.map((each) => [tableKey(each.table), tableKey(each.refTable)]));
    for (const box of boxes) {
      const at = moved.get(box.key);
      if (at) [box.x, box.y] = at;
    }
    status.textContent = t('dbw.diagramCount', { tables: boxes.length, relations: links.length });

    canvas = svg('svg', { role: 'img', 'aria-label': t('dbw.diagram') });
    scene = svg('g');
    const arrows = svg('g', { class: 'links' });
    scene.append(arrows);
    canvas.append(scene);
    const byKey = new Map(boxes.map((box) => [box.key, box]));
    const lines = links.map((link) => {
      const path = svg('path');
      path.append(svg('title', {}, `${tableTitle(link.table)} (${link.columns.join(', ')}) → ${tableTitle(link.refTable)} (${link.refColumns.join(', ')})`));
      arrows.append(path);
      return { link, path };
    });
    const lineY = (box: Box, column: string) => {
      const index = box.lines.findIndex((line) => line.name === column);
      return box.y + HEAD + (Math.max(0, index) + 0.5) * LINE + 4;
    };
    const connect = () => {
      for (const { link, path } of lines) {
        const from = byKey.get(tableKey(link.table));
        const to = byKey.get(tableKey(link.refTable));
        if (!from || !to) continue;
        const [y1, y2] = [lineY(from, link.columns[0]!), lineY(to, link.refColumns[0]!)];
        // Out of the side that faces the other box; both on the right when one is above the other.
        const above = Math.abs(from.x - to.x) < WIDTH;
        const leftwards = from.x > to.x;
        const x1 = above || !leftwards ? from.x + WIDTH : from.x;
        const x2 = above || leftwards ? to.x + WIDTH : to.x;
        const bend = Math.max(30, Math.abs(x1 - x2) / 2);
        const c1 = x1 + (above || !leftwards ? bend : -bend);
        const c2 = x2 + (above || leftwards ? bend : -bend);
        const tip = above || leftwards ? 7 : -7;
        path.setAttribute('d', `M${x1} ${y1} C${c1} ${y1} ${c2} ${y2} ${x2} ${y2} M${x2 + tip} ${y2 - 4} L${x2} ${y2} L${x2 + tip} ${y2 + 4}`);
      }
    };
    for (const box of boxes) {
      const node = svg('g', { class: 'box', transform: `translate(${box.x} ${box.y})` });
      node.append(svg('title', {}, box.title), svg('rect', { width: WIDTH, height: box.height, rx: 8 }));
      node.append(svg('text', { x: 10, y: 19, class: 'name' }, short(box.title, 27)), svg('line', { x1: 0, x2: WIDTH, y1: HEAD, y2: HEAD }));
      box.lines.forEach((line, index) => {
        const y = HEAD + (index + 0.5) * LINE + 8;
        node.append(svg('text', { x: 10, y }, short(line.name, line.mark ? 22 : 28)));
        if (line.mark) node.append(svg('text', { x: WIDTH - 10, y, class: 'mark' }, line.mark));
      });
      if (box.more) node.append(svg('text', { x: 10, y: HEAD + (box.lines.length + 0.5) * LINE + 8, class: 'mark-more' }, t('dbw.moreColumns', { count: box.more })));
      box.node = node;
      scene.append(node);
    }
    connect();

    canvas.addEventListener('wheel', (event) => {
      event.preventDefault();
      const { left, top } = canvas.getBoundingClientRect();
      zoom(Math.exp(-event.deltaY / 500), event.clientX - left, event.clientY - top);
    });
    canvas.addEventListener('pointerdown', (event) => {
      if (event.button !== 0) return;
      const target = (event.target as Element).closest('g.box');
      const box = boxes.find((each) => each.node === target);
      const start = { x: event.clientX, y: event.clientY, fromX: box ? box.x : view.x, fromY: box ? box.y : view.y };
      canvas.setPointerCapture(event.pointerId);
      const move = (now: PointerEvent) => {
        const [dx, dy] = [now.clientX - start.x, now.clientY - start.y];
        if (box) {
          [box.x, box.y] = [start.fromX + dx / view.scale, start.fromY + dy / view.scale];
          box.node!.setAttribute('transform', `translate(${box.x} ${box.y})`);
          connect();
        } else {
          [view.x, view.y] = [start.fromX + dx, start.fromY + dy];
          paint();
        }
      };
      canvas.addEventListener('pointermove', move);
      canvas.addEventListener('lostpointercapture', () => canvas.removeEventListener('pointermove', move), { once: true });
    });
    // The pointer is captured by the canvas, so ask what is under it.
    canvas.addEventListener('dblclick', (event) => {
      const target = document.elementFromPoint(event.clientX, event.clientY)?.closest('g.box');
      const box = boxes.find((each) => each.node === target);
      const table = box && tables.find((each) => tableKey(each) === box.key);
      if (table) openTable(table);
    });
    body.replaceChildren(boxes.length ? canvas : el('p', 'muted pad', t('dbw.noTables')));
    if (fresh) fit();
    else paint();
  }

  async function load(): Promise<void> {
    if (!sessionId) return;
    try {
      const fresh = columns.length === 0;
      const database = currentDatabase();
      [columns, relations] = await Promise.all([api.dbColumns(sessionId, database), api.dbRelations(sessionId, database)]);
      draw(fresh);
    } catch (err) {
      body.replaceChildren(el('p', 'error pad', errorText(asAppError(err))));
    }
  }

  addTab({ kind: 'diagram', key: '', page, title: t('dbw.diagram'), reload: load }, '⧉');
  void load();
}
