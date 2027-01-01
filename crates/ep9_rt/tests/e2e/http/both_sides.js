// node: 24.22.1
// stress-every: 7
// The server and the client in one program: the async context and the hooks of a connection whose bytes go straight to
// the parser, of one that the program looks at, and of a used socket. A handle that closes with no callback has no event.
'use strict';
const http = require('http'), net = require('net'), { AsyncLocalStorage, createHook } = require('async_hooks'), { once } = require('events');
const als = new AsyncLocalStorage(), host = '127.0.0.1', kinds = new Map(); let port, seen = [], events = null;
const say = (...a) => seen.push(a.join(' ')), is = /^(TCP|HTTP|Queued)/;
const note = (what) => (id, type) => { if (what === 'init' && is.test(type)) kinds.set(id, type); if (events && kinds.has(id)) events.push(`${what} ${kinds.get(id)}`); };
const hook = createHook({ init: note('init'), before: note('before'), after: note('after') });
// (sorted: the two sides are two sockets, and which one is first depends on time)
const show = (title) => { console.log(title); for (const s of seen.sort()) console.log(' ', s); seen = []; };

const ask = (agent, name, body) => als.run(name, () => new Promise((ok, no) => {
  const req = http.request({ host, port, agent, path: '/' + name, method: body ? 'POST' : 'GET' }, (res) => {
    say(name, 'response:', als.getStore()); let n = 0; res.on('data', (d) => n += d.length);
    res.on('end', () => say(name, 'end:', als.getStore(), n)); res.on('close', ok);
  });
  req.on('socket', () => say(name, 'socket:', als.getStore(), req.reusedSocket)); req.on('finish', () => say(name, 'finish:', als.getStore())); req.on('error', no); req.end(body);
}));

async function run(way) {
  const server = http.createServer((req, res) => {
    const name = req.url.slice(1), data = new Set(); say(name, 'request:', als.getStore(), !!req.socket._handle._consumed);
    req.on('data', () => data.add(als.getStore())); req.on('end', () => { say(name, 'body:', [...data], als.getStore()); setImmediate(() => { res.write('a'); res.end('b'.repeat(name === 'big' ? 300000 : 3)); }); });
  });
  server.on('connection', (s) => { say('connection:', als.getStore()); if (way === 'looks') s.on('data', () => {}); });
  await als.run('listen', () => once(server.listen(0, host), 'listening')); port = server.address().port;
  const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
  await ask(agent, 'one'); show(`${way}: a new socket`); await ask(agent, 'two', 'x'.repeat(100000)); show(`${way}: a used socket and a body`);
  await Promise.all([ask(agent, 'big'), ask(agent, 'queued')]); show(`${way}: a request waits in the queue`);
  if (way === 'straight') { events = []; hook.enable(); await ask(new http.Agent({ keepAlive: false }), 'hooks'); hook.disable(); console.log([...new Set(events)].sort().join('\n')); events = null; seen = []; }
  agent.destroy(); server.close(); await once(server, 'close');
}
(async () => {
  await run('straight'); await run('looks');
  events = []; hook.enable(); const bare = net.createServer().listen(0, host); await once(bare, 'listening'); events.length = 0; bare._handle.close();
  await new Promise((r) => setTimeout(r, 5)); hook.disable(); console.log('closed with no callback:', events.length);
})();
