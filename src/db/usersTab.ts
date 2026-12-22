/** Users and their privileges (MariaDB, MySQL and PostgreSQL). */
import { api, asAppError, type Grant, type GrantScope, type UserFlags, type UserInfo, type UserRef } from '../api.ts';
import { t } from '../i18n.ts';
import { applyChange, selectField, textField } from './change.ts';
import { engine, sessionId, tables } from './session.ts';
import { activate, addTab, openTabs } from './tabs.ts';
import { currentDatabase, databaseNames, tableKey, tableTitle } from './tree.ts';
import { ask, button, checkField, el, errorText, fail } from './ui.ts';

const PRIVILEGES = {
  mysql: {
    server: ['ALL PRIVILEGES', 'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'CREATE', 'ALTER', 'DROP', 'INDEX', 'CREATE USER', 'PROCESS', 'RELOAD', 'SHOW DATABASES'],
    database: ['ALL PRIVILEGES', 'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'CREATE', 'ALTER', 'DROP', 'INDEX', 'REFERENCES', 'CREATE VIEW', 'SHOW VIEW', 'TRIGGER', 'EVENT', 'CREATE ROUTINE', 'ALTER ROUTINE', 'EXECUTE', 'LOCK TABLES', 'CREATE TEMPORARY TABLES'],
    table: ['ALL PRIVILEGES', 'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'CREATE', 'ALTER', 'DROP', 'INDEX', 'REFERENCES', 'TRIGGER'],
    schema: [],
    allTables: [],
  },
  postgres: {
    server: [],
    database: ['ALL PRIVILEGES', 'CONNECT', 'CREATE', 'TEMPORARY'],
    schema: ['ALL PRIVILEGES', 'USAGE', 'CREATE'],
    table: ['ALL PRIVILEGES', 'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER'],
    allTables: ['ALL PRIVILEGES', 'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER'],
  },
} satisfies Record<'mysql' | 'postgres', Record<GrantScope['on'], string[]>>;

const userTitle = (user: UserRef) => (user.host ? `${user.name}@${user.host}` : user.name);
const refOf = ({ name, host }: UserRef): UserRef => ({ name, host });

function scopeTitle(scope: GrantScope): string {
  switch (scope.on) {
    case 'server':
      return t('dbw.onServer');
    case 'database':
      return t('dbw.onDatabase', { name: scope.pattern ? scope.name.replace(/\\([_%])/g, '$1') : scope.name });
    case 'schema':
      return t('dbw.onSchema', { name: scope.name });
    case 'table':
      return t('dbw.onTable', { name: `${scope.schema}.${scope.name}` });
    case 'allTables':
      return t('dbw.onAllTables', { name: scope.schema });
  }
}

export function openUsers(): void {
  const existing = openTabs.find((tab) => tab.kind === 'users');
  if (existing) return activate(existing);
  if (engine === 'sqlite') return;
  const words = PRIVILEGES[engine];
  const page = el('div', 'page');
  const bar = el('div', 'page-bar');
  const list = el('ul', 'tables users-list');
  const detail = el('div', 'user-detail');
  const body = el('div', 'users');
  body.append(list, detail);
  bar.append(button(t('dbw.newUser'), 'btn small primary', () => void createUser()), button(t('dbw.refresh'), 'btn small', () => void load()));
  page.append(bar, body);

  let users: UserInfo[] = [];
  let chosen: UserInfo | null = null;

  async function load(): Promise<void> {
    if (!sessionId) return;
    try {
      users = await api.dbUsers(sessionId);
      const same = users.find((user) => chosen && userTitle(user) === userTitle(chosen));
      await choose(same ?? users[0] ?? null);
    } catch (err) {
      list.replaceChildren();
      detail.replaceChildren(el('p', 'error pad', errorText(asAppError(err))));
    }
  }

  async function choose(user: UserInfo | null): Promise<void> {
    chosen = user;
    list.replaceChildren(
      ...users.map((each) => {
        const item = el('li', 'table-item');
        item.classList.toggle('active', each === chosen);
        item.append(el('span', 'table-name', userTitle(each) || t('dbw.anyUser')));
        item.addEventListener('click', () => void choose(each));
        return item;
      }),
    );
    if (!user || !sessionId) return detail.replaceChildren();
    const grants = await api.dbGrants(sessionId, refOf(user)).catch((err) => {
      fail(err);
      return [] as Grant[];
    });
    if (chosen !== user) return; // another was clicked meanwhile
    const head = el('div', 'user-head');
    head.append(
      el('h3', '', userTitle(user)),
      button(engine === 'postgres' ? t('dbw.editUser') : t('dbw.changePassword'), 'btn small', () => void editUser(user)),
      button(t('dbw.addPrivileges'), 'btn small', () => void grant(user)),
      button(t('dbw.dropItem'), 'btn small danger-text', () => void dropUser(user)),
    );
    const flags = Object.entries(FLAGS).filter(([flag]) => user.flags[flag as keyof UserFlags]).map(([, label]) => label());
    const rows = grants.map((each) => {
      const row = el('div', 'grant');
      const words = el('span', 'grant-words', each.privileges.join(', ') + (each.grantable ? ` (${t('dbw.grantable')})` : ''));
      row.append(el('strong', '', scopeTitle(each.scope)), words, button(t('dbw.revoke'), 'btn small', () => void revoke(user, each)));
      return row;
    });
    detail.replaceChildren(
      head,
      ...(engine === 'postgres' ? [el('p', 'muted', flags.join(' · ') || t('dbw.noFlags'))] : []),
      el('h4', '', t('dbw.privileges')),
      ...(rows.length ? rows : [el('p', 'muted', t('dbw.noPrivileges'))]),
      ...(engine === 'postgres' ? [el('p', 'muted', t('dbw.privilegesHere'))] : []),
    );
  }

  const FLAGS: Record<keyof UserFlags, () => string> = {
    login: () => t('dbw.flagLogin'),
    superuser: () => 'Superuser',
    createDb: () => t('dbw.flagCreateDb'),
    createRole: () => t('dbw.flagCreateRole'),
  };

  function flagFields(flags: UserFlags): { nodes: HTMLElement[]; read: () => UserFlags } {
    const fields = (Object.keys(FLAGS) as (keyof UserFlags)[]).map((flag) => ({ flag, ...checkField(FLAGS[flag](), flags[flag]) }));
    return {
      nodes: engine === 'postgres' ? fields.map((field) => field.node) : [],
      read: () => Object.fromEntries(fields.map((field) => [field.flag, field.input.checked])) as unknown as UserFlags,
    };
  }

  async function createUser(): Promise<void> {
    const name = textField(t('dbw.name'));
    const host = textField(t('dbw.userHost'), '%');
    const password = textField('Password');
    password.input.type = 'password';
    const flags = flagFields({ login: true, superuser: false, createDb: false, createRole: false });
    const title = t('dbw.newUser');
    const fields = [name.node, ...(engine === 'mysql' ? [host.node] : []), password.node, ...flags.nodes];
    const check = () => (!name.input.value.trim() || (engine === 'mysql' && !host.input.value.trim()) ? t('dbw.needName') : null);
    if (!(await ask({ title, confirm: t('dbw.next'), fields, check }))) return;
    const user = { name: name.input.value.trim(), host: engine === 'mysql' ? host.input.value.trim() : '' };
    const secret = password.input.value || null;
    const text = secret ? undefined : t('dbw.noPassword');
    const done = await applyChange({ kind: 'createUser', user, password: secret !== null, flags: flags.read() }, { title, text, confirm: t('dbw.create'), password: secret });
    if (!done) return;
    chosen = { ...user, flags: flags.read() };
    await load();
  }

  async function editUser(user: UserInfo): Promise<void> {
    const password = textField(t('dbw.newPassword'));
    password.input.type = 'password';
    const flags = flagFields(user.flags);
    const title = t('dbw.editDatabase', { name: userTitle(user) });
    const check = () => (engine === 'mysql' && !password.input.value ? t('dbw.needPassword') : null);
    if (engine === 'postgres') password.input.placeholder = t('dbw.keepPassword');
    if (!(await ask({ title, confirm: t('dbw.next'), fields: [password.node, ...flags.nodes], check }))) return;
    const secret = password.input.value || null;
    const next = flags.read();
    const changed = engine === 'postgres' && JSON.stringify(next) !== JSON.stringify(user.flags);
    const change = { kind: 'alterUser' as const, user: refOf(user), password: secret !== null, flags: changed ? next : null };
    if (await applyChange(change, { title, confirm: t('common.save'), password: secret })) await load();
  }

  async function dropUser(user: UserInfo): Promise<void> {
    const name = userTitle(user);
    if (await applyChange({ kind: 'dropUser', user: refOf(user) }, { title: t('dbw.dropObjectTitle', { name }), confirm: t('dbw.drop'), danger: true })) await load();
  }

  async function revoke(user: UserInfo, each: Grant): Promise<void> {
    const change = { kind: 'revoke' as const, user: refOf(user), scope: each.scope, privileges: each.privileges, grantable: each.grantable };
    if (await applyChange(change, { title: t('dbw.revokeTitle', { name: userTitle(user) }), text: scopeTitle(each.scope), confirm: t('dbw.revoke'), danger: true })) await load();
  }

  async function grant(user: UserInfo): Promise<void> {
    if (!sessionId) return;
    const kinds = (Object.keys(words) as GrantScope['on'][]).filter((kind) => words[kind].length > 0);
    const labels: Record<GrantScope['on'], string> = {
      server: t('dbw.onServer'),
      database: 'Database',
      schema: 'Schema',
      table: t('dbw.table'),
      allTables: t('dbw.allTables'),
    };
    const kind = selectField(t('dbw.scope'), [], '');
    kind.input.append(...kinds.map((each) => new Option(labels[each], each)));
    kind.input.value = 'database';
    const target = selectField(t('dbw.name'), [], '');
    const box = el('div', 'privileges');
    const pass = checkField(t('dbw.grantable'), false);
    const schemas = await api.dbSchemas(sessionId).catch(() => [] as string[]);
    const fill = () => {
      const on = kind.input.value as GrantScope['on'];
      target.node.hidden = on === 'server';
      const options =
        on === 'database'
          ? databaseNames().map((name) => new Option(name, name))
          : on === 'table'
            ? tables.map((table) => new Option(tableTitle(table), tableKey(table)))
            : schemas.map((name) => new Option(name, name));
      target.input.replaceChildren(...options);
      if (on === 'database') target.input.value = currentDatabase();
      box.replaceChildren(
        ...words[on].map((word) => {
          const field = checkField(word, false);
          field.input.value = word;
          // "All" stands for the others, and cannot be granted together with them.
          field.input.addEventListener('change', () => {
            for (const other of box.querySelectorAll('input')) if ((other.value === 'ALL PRIVILEGES') !== (word === 'ALL PRIVILEGES')) other.checked = false;
          });
          return field.node;
        }),
      );
    };
    fill();
    kind.input.addEventListener('change', fill);
    const picked = () => [...box.querySelectorAll<HTMLInputElement>('input:checked')].map((input) => input.value);
    const title = t('dbw.grantTitle', { name: userTitle(user) });
    const check = () => (picked().length === 0 ? t('dbw.needPrivilege') : kind.input.value !== 'server' && !target.input.value ? t('dbw.needName') : null);
    if (!(await ask({ title, confirm: t('dbw.next'), fields: [kind.node, target.node, box, pass.node], check }))) return;
    const on = kind.input.value as GrantScope['on'];
    const name = target.input.value;
    const [schema = '', table = ''] = name.split('\u0000');
    const scope: GrantScope =
      on === 'server' ? { on } : on === 'table' ? { on, schema, name: table } : on === 'allTables' ? { on, schema: name } : { on, name };
    const change = { kind: 'grant' as const, user: refOf(user), scope, privileges: picked(), grantable: pass.input.checked };
    if (await applyChange(change, { title, confirm: t('dbw.grant') })) await load();
  }

  addTab({ kind: 'users', key: 'users', page, title: t('dbw.users'), reload: load }, '☺');
  void load();
}
