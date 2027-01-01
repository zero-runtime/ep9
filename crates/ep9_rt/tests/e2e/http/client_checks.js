// stress-every: 7
// What the client and the agent of node:http check: the list of headers of a request that goes through a proxy, the
// hint of Keep-Alive with a buffer that is no number; and the methods of a child class of Agent that must be called.
'use strict';
const http = require('http'), net = require('net'), { Agent } = http, { AsyncLocalStorage } = require('async_hooks'), { once } = require('events');
const host = '127.0.0.1', wait = (ms) => new Promise((r) => setTimeout(r, ms));
const tryIt = (f) => { try { return f(); } catch (e) { return `${e.name} ${e.code} ${e.message}`; } };
const answer = (more = '') => `HTTP/1.1 200 OK\r\nContent-Length: 1\r\n${more}\r\nx`;
const get = (o) => new Promise((done) => { const r = http.get(o, (res) => { res.resume(); res.on('end', () => done(r)); }); r.on('error', (e) => done(e.code)); });

const heads = []; const server = net.createServer((c) => { c.on('error', () => {}); c.on('data', (d) => {
  heads.push(String(d)); c.write(answer(/x-close/.test(d) ? 'Connection: close\r\n' : 'Keep-Alive: timeout=1\r\n')); if (/x-close/.test(d)) c.end();
}); }).listen(0, host);
server.on('listening', async () => {
  const port = server.address().port;
  { // Two Host in a list are an error: the proxy could take one, and the server behind it the other.
    const agent = new Agent({ proxyEnv: { http_proxy: `http://${host}:${port}` } }), good = 'some.test:8080';
    const lists = [
      ['Host', good, 'host', 'evil.test'], ['Host', good, 'X-A', '1', 'HOST', good], [['Host', good], ['host', 'evil.test']],
      ['Host', 'evil.test'], [['X-A', '1'], 'Host'], [['X-A', '1'], { 0: 'Host', 1: 'evil.test' }], [['X-A', '1'], null],
    ];
    for (const headers of lists) console.log(tryIt(() => http.get({ agent, host: 'some.test', port: 8080, headers }).path));
    for (const headers of [['Host', good], ['Host', [good]], ['X-A', '1'], [['X-A', '1'], ['Host', good]]]) {
      heads.length = 0; await get({ agent, host: 'some.test', port: 8080, headers }); console.log(JSON.stringify(heads));
    }
    for (const bad of [true, ' ', '0x1ffff', 1.5]) console.log(tryIt(() => http.get({ agent, host: 'some.test', port: bad }).path));
    heads.length = 0; await get({ agent, host: 'some.test', port: '0x50' }); console.log(JSON.stringify(heads));
  }
  { // The hint says 1 s. With the buffer of 1 s, or with none that is a number, no socket stays.
    for (const buffer of [1000, 999, 0, undefined, NaN, 'x', null]) {
      const agent = new Agent({ keepAlive: true }); agent.agentKeepAliveTimeoutBuffer = buffer; await get({ agent, host, port }); await wait(2);
      console.log(String(buffer), Object.values(agent.freeSockets).length, agent.totalSocketCount); agent.destroy();
    }
  }
  { // removeSocket of a child class hears of each socket that goes: one that is free, one that closes, an upgrade.
    const seen = []; class Mine extends Agent { removeSocket(s, o) { seen.push(`${s.destroyed} ${o.host}`); super.removeSocket(s, o); } }
    const agent = new Mine({ keepAlive: true }); agent.agentKeepAliveTimeoutBuffer = 0; const r = await get({ agent, host, port }); await wait(2); console.log('free', seen.splice(0).join());
    r.socket.destroy(); await once(r.socket, 'close'); console.log('closed', seen.splice(0).join(), agent.totalSocketCount);
    const q = await get({ agent, host, port }); q.socket.emit('agentRemove'); console.log('removed', seen.splice(0).join(), agent.totalSocketCount); await wait(2); q.socket.destroy();
  }
  { // A request that waits gets a new socket when the one before it closes: the connect belongs to that close.
    const als = new AsyncLocalStorage(), agent = new Agent({ maxSockets: 1 }), seen = [];
    const go = (id) => als.run(id, () => { const r = http.get({ agent, host, port, headers: { 'x-close': 1 } }); const say = (what) => seen.push(`${id} ${what} ${als.getStore()}`);
      r.on('socket', (s) => { say('socket'); s.on('connect', () => say('connect')); }); r.on('response', (res) => { say('response'); res.resume(); res.on('end', () => say('end')); }); return once(r, 'close'); });
    await Promise.all([go('one'), go('two')]); console.log(seen.join('; '));
  }
  { // What `createConnection` gives is no socket: node hides the error of the first use.
    console.log(tryIt(() => typeof http.request({ host, port, createConnection: () => 5 })));
    console.log(tryIt(() => typeof http.request({ host, port, createConnection: () => { throw new Error('mine'); } }).on('error', (e) => console.log(e.message))));
  }
  server.close();
});
