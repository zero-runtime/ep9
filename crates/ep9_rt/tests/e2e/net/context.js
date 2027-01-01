// stress-every: 7
// The async context of the parts of a socket: its connect, a write and an end that must wait each have the context of
// their call, and all other events that of the socket. Also the names of the resources for a hook.
'use strict';
const net = require('net'), { AsyncLocalStorage, createHook } = require('async_hooks'), { once } = require('events');
const als = new AsyncLocalStorage(), host = '127.0.0.1';
const types = new Set(), called = new Set(), gone = new Set(), names = new Map(), wrap = /^(TCP|WRITE|SHUTDOWN)/;
const hook = createHook({ init(id, type) { if (wrap.test(type)) { types.add(type); names.set(id, type); } }, after(id) { if (names.has(id)) called.add(names.get(id)); }, destroy(id) { if (names.has(id)) gone.add(names.get(id)); } }).enable();

// What Windows says, and the line of the other systems for it.
const LINUX = { 'end callback: end': 'end callback: write', 'finish: end': 'finish: write', 'write 2 callback null: write 2': 'write 2 callback null: write' };
const LATE = { 'write 2 callback null: write 2': 'write 2 callback ECANCELED: write', 'write callback null: write': 'write callback ECANCELED: write' };

async function run(how) {
  const seen = []; const say = (what) => seen.push(`${what}: ${als.getStore()}`);
  // The server does not read for some time, so the big write waits.
  const server = als.run('listen', () => net.createServer((c) => {
    say('connection'); c.on('error', () => {}); c.pause();
    c.once('end', () => c.end());
    if (how === 'read') setTimeout(() => { c.write('hello'); c.resume(); }, 20);
  }));
  await als.run('listen', () => once(server.listen(0, host), 'listening'));
  const socket = als.run('new', () => new net.Socket()), closed = new Promise((r) => socket.on('close', r));
  for (const event of ['connect', 'data', 'end', 'finish', 'close', 'error']) socket.on(event, () => say(event));
  als.run('connect', () => socket.connect(server.address().port, host, () => say('connect callback')));
  await once(socket, 'connect');
  als.run('write', () => socket.write('a'.repeat(9e6), (e) => say(`write callback ${e && e.code}`)));
  als.run('write 2', () => socket.write(Buffer.alloc(3e6), (e) => say(`write 2 callback ${e && e.code}`)));
  if (how === 'read') als.run('end', () => socket.end('z', () => say('end callback')));
  else als.run('destroy', () => setTimeout(() => socket.destroy(), 20));
  await closed; server.close();
  // Windows takes a write of any size at once: no write waits, so each callback has the context of its own call.
  const lines = seen.sort();
  if (process.platform === 'win32') lines.splice(0, lines.length, ...lines.map((l) => (how === 'read' ? LINUX : LATE)[l] ?? l));
  console.log(how); for (const line of lines) console.log(' ', line);
}

(async () => {
  await run('read');
  await run('destroy');
  // Nobody listens on port 1.
  const socket = als.run('new', () => new net.Socket()), seen = [];
  socket.on('error', (e) => seen.push(`${e.code}: ${als.getStore()}`));
  als.run('refused', () => socket.connect(1, host)); await new Promise((r) => socket.on('close', r)); console.log(seen.join());
  await new Promise((r) => setTimeout(r, 5)); hook.disable();
  for (const set of [types, called, gone]) console.log([...set].sort().join());
})();
