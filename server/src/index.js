/**
 * Where the devices of one Awan Drive user find each other. A room is a computer and the devices
 * paired with it; what one of them says is passed to the others, and nothing is kept.
 *
 * The messages are encrypted with a key this server never sees. They only carry addresses: the
 * devices then connect to each other directly, so no terminal, file or web page passes here.
 */
import { DurableObject } from 'cloudflare:workers';

const MIN_KEY = 16;
const MAX_MESSAGE = 4096;
const MAX_DEVICES = 32;
/** Messages one connection may send per minute. */
const MAX_RATE = 60;

/** Compares digests, so the time taken says nothing about the key. */
async function sameKey(given, expected) {
  const digest = (text) => crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  const [a, b] = await Promise.all([digest(given), digest(expected)]);
  return crypto.subtle.timingSafeEqual(a, b);
}

export default {
  async fetch(request, env) {
    const room = /^\/v1\/room\/([0-9a-f]{64})$/.exec(new URL(request.url).pathname)?.[1];
    if (!room) return new Response('Awan Drive server\n', { status: request.url.endsWith('/') ? 200 : 404 });
    if ((env.SERVER_KEY ?? '').length < MIN_KEY) {
      return new Response(`SERVER_KEY is not set, or shorter than ${MIN_KEY} characters\n`, { status: 503 });
    }
    const key = /^Bearer (.+)$/.exec(request.headers.get('Authorization') ?? '')?.[1] ?? '';
    if (!(await sameKey(key, env.SERVER_KEY))) return new Response('wrong key\n', { status: 401 });
    if (request.headers.get('Upgrade') !== 'websocket') return new Response('expected a WebSocket\n', { status: 426 });
    return env.ROOMS.get(env.ROOMS.idFromName(room)).fetch(request);
  },
};

export class Room extends DurableObject {
  constructor(state, env) {
    super(state, env);
    // Answered without waking the room, so a quiet connection costs nothing.
    state.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
  }

  async fetch() {
    if (this.ctx.getWebSockets().length >= MAX_DEVICES) return new Response('the room is full\n', { status: 429 });
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server);
    return new Response(null, { status: 101, webSocket: client });
  }

  webSocketMessage(from, message) {
    if ((message.byteLength ?? message.length) > MAX_MESSAGE) return from.close(1009, 'too large');
    const minute = Math.floor(Date.now() / 60_000);
    const seen = from.deserializeAttachment();
    const count = seen?.minute === minute ? seen.count + 1 : 1;
    if (count > MAX_RATE) return from.close(1008, 'too many messages');
    from.serializeAttachment({ minute, count });
    for (const socket of this.ctx.getWebSockets()) {
      if (socket === from) continue;
      try {
        socket.send(message);
      } catch {
        // It is closing; the device connects again by itself.
      }
    }
  }

  webSocketClose(socket, code) {
    // 1005 and 1006 only report that no code was given; they cannot be sent.
    socket.close(code === 1005 || code === 1006 ? 1000 : code);
  }
}
