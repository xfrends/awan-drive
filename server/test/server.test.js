/** The server as Cloudflare runs it, on this computer (`wrangler dev`). */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { after, before, test } from 'node:test';

const KEY = 'only for this test run';
const ROOM = 'a'.repeat(64);
let worker;
let port;

async function freePort() {
  const probe = createServer().listen(0, '127.0.0.1');
  await once(probe, 'listening');
  const { port } = probe.address();
  probe.close();
  return port;
}

before(async () => {
  port = await freePort();
  const args = ['dev', '--ip', '127.0.0.1', '--port', String(port), '--inspector-port', '0', '--var', `SERVER_KEY:${KEY}`];
  // Its own process group, so that the runtime it starts ends with it.
  worker = spawn('node_modules/.bin/wrangler', args, { cwd: new URL('..', import.meta.url), stdio: 'ignore', detached: true, env: { ...process.env, WRANGLER_SEND_METRICS: 'false', CI: '1' } });
  for (let tries = 0; ; tries++) {
    const up = await fetch(`http://127.0.0.1:${port}/`).then((answer) => answer.ok, () => false);
    if (up) return;
    assert.ok(tries < 100, 'the server did not start');
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
});

after(() => process.kill(-worker.pid, 'SIGTERM'));

async function join(room) {
  const socket = new WebSocket(`ws://127.0.0.1:${port}/v1/room/${room}`, { headers: { Authorization: `Bearer ${KEY}` } });
  socket.inbox = [];
  socket.addEventListener('message', (event) => socket.inbox.push(event.data));
  await once(socket, 'open');
  return socket;
}

async function until(check) {
  for (let tries = 0; !check(); tries++) {
    assert.ok(tries < 100, 'nothing came');
    await new Promise((resolve) => setTimeout(resolve, 30));
  }
}

test('passes messages to the others in the room only', async () => {
  const [a, b, c, other] = await Promise.all([join(ROOM), join(ROOM), join(ROOM), join('b'.repeat(64))]);
  a.send('hello');
  await until(() => b.inbox.length && c.inbox.length);
  a.send('ping');
  await until(() => a.inbox.length);
  assert.deepEqual([a.inbox, b.inbox, c.inbox, other.inbox], [['pong'], ['hello'], ['hello'], []]);
  for (const socket of [a, b, c, other]) socket.close();
});

test('refuses other keys and other addresses', async () => {
  const status = (path, headers) => fetch(`http://127.0.0.1:${port}${path}`, { headers }).then((answer) => answer.status);
  assert.equal(await status(`/v1/room/${ROOM}`, {}), 401);
  assert.equal(await status(`/v1/room/${ROOM}`, { Authorization: 'Bearer something else' }), 401);
  assert.equal(await status(`/v1/room/${ROOM}`, { Authorization: `Bearer ${KEY}` }), 426);
  assert.equal(await status('/v1/room/short', { Authorization: `Bearer ${KEY}` }), 404);
});

test('hangs up on too much', async () => {
  const large = await join('c'.repeat(64));
  large.send('x'.repeat(5000));
  assert.equal((await once(large, 'close'))[0].code, 1009);
  const busy = await join('c'.repeat(64));
  // Twice the limit, so that it is passed even when a minute ends in between.
  for (let i = 0; i < 130; i++) busy.send('x');
  assert.equal((await once(busy, 'close'))[0].code, 1008);
});
