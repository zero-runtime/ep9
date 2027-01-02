// stress-every: 1000
// node:tls: somebody between the two sides who cuts records, adds some, changes a bit, or ends the connection.
'use strict';
const tls = require('tls'), net = require('net'), { file, pair, once, code, listen } = require('./lib/help.js');
const record = (type, body, like = Buffer.from([0, 3, 3])) => { const head = Buffer.from([type, like[1], like[2], 0, 0]); head.writeUInt16BE(body.length, 3); return Buffer.concat([head, body]); };
const cut = (r, n) => { const out = []; for (let i = 5; i < r.length; i += n) out.push(record(r[0], r.subarray(i, i + n), r)); return out; };
/** A server that hands each record to `change(record, is it from the client, its number)` and sends what that gives on. `END` in it: both connections go
 * when the bytes before it are out. */
const END = Symbol('end');
const between = (port, change) => net.createServer((a) => {
  const b = net.connect(port, '127.0.0.1'); const go = (from, to, up) => { let rest = Buffer.alloc(0), count = 0; from.on('data', (d) => { rest = Buffer.concat([rest, d]); for (let n; rest.length >= 5 && rest.length >= (n = 5 + rest.readUInt16BE(3)); rest = rest.subarray(n)) { const out = change(rest.subarray(0, n), up, count++); for (const r of out) if (r === END) to.write('', () => { a.destroy(); b.destroy(); }); else to.write(r); } }); from.on('end', () => to.end()); from.on('error', () => to.destroy()); }; go(a, b, true); go(b, a, false);
});
/** What the programs of both sides got, and whether the server had an error. The client sends after it got all of the server: so no byte of one side depends on
 * how far the other one was. */
const run = async (name, version, change) => {
  const got = { server: 0, client: 0 }; let bad = '-'; let secure = 0, sides = 0, over; const done = new Promise((ok) => { over = ok; }), side = () => { if (++sides === 2) over(); };
  const server = tls.createServer({ ...pair('rsa') }, (c) => { secure++; c.on('data', (d) => { got.server += d.length; }); c.on('error', () => { bad = 'error'; }); c.on('end', () => c.end()); c.on('close', side); c.write(Buffer.alloc(3000, 65)); }); server.on('tlsClientError', (e, c) => { bad = 'refused'; if (c.destroyed) side(); else c.on('close', side); });
  const middle = between(await listen(server), change()), c = tls.connect({ port: await listen(middle), host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt'), minVersion: version, maxVersion: version }, () => { secure++; });
  let asked = false; c.on('data', (d) => { got.client += d.length; if (got.client >= 3000 && !asked) { asked = true; c.end(Buffer.alloc(2000, 66)); } }); c.on('error', () => {}); c.on('close', side);
  await done; console.log(`${version} ${name}: server ${got.server} ${bad}, client ${got.client}${secure === 0 ? ', no handshake' : ''}`); middle.close(); server.close(); await Promise.all([once(middle, 'close'), once(server, 'close')]);
};
const first = (test, f) => () => { let n = 0; return (r, up, i) => (test(r, up, i) && n++ === 0 ? f(r) : [r]); }, flip = (at) => (r) => { const b = Buffer.from(r); b[at < 0 ? b.length + at : at] ^= 1; return [b]; };
const data = (r, up) => up && r[0] === 23 && r.length > 2000, open = (n) => () => { const on = [true, true]; return (r, up) => { if (r[0] === 20) on[+up] = false; return r[0] === 22 && on[+up] ? cut(r, n) : [r]; }; };
(async () => {
  for (const v of ['TLSv1.2', 'TLSv1.3']) {
    await run('nothing', v, () => (r) => [r]); for (const n of [1, 7, 60]) await run(`records of ${n} bytes`, v, open(n));
    await run('a bit of the server hello', v, first((r, up) => !up, flip(20))); await run('a fatal alert', v, first((r, up) => !up, (r) => [record(21, Buffer.from([2, 40])), r])); await run('data in front', v, first((r, up) => !up, (r) => [record(23, Buffer.from('hello')), r]));
    await run('a bit of the data', v, first(data, flip(30))); await run('a bit of the tag', v, first(data, flip(-1))); await run('data without the end of its tag', v, first(data, (r) => [record(23, r.subarray(5, -1))])); await run('data twice', v, first(data, (r) => [r, r])); await run('a record with no tag', v, first(data, (r) => [record(23, r.subarray(5, 15))])); await run('an empty record', v, first(data, () => [record(23, Buffer.alloc(0))])); await run('a long record', v, first(data, () => [record(23, Buffer.alloc(16384 + 300))])); await run('an unknown record', v, first(data, (r) => [Buffer.from([99, ...r.subarray(1)])]));
    await run('the end behind the client hello', v, first((r, up) => up, (r) => [r, END])); await run('the end in the server hello', v, first((r, up) => !up, (r) => [r.subarray(0, 40), END]));
  }
  { // the end of the handshake, good data and a broken record in one piece: the program hears of all three, also if it writes at once
    const server = tls.createServer(pair('rsa')), held = []; const middle = between(await listen(server), (r, up, i) => { if (!up || i === 0) return [r]; held.push(r); return r.length > 2000 ? [Buffer.concat([...held.splice(0), record(23, Buffer.alloc(200))])] : []; });
    const c = tls.connect({ port: await listen(middle), host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt'), minVersion: 'TLSv1.3' }, () => c.write(Buffer.alloc(2000, 67))); c.on('error', () => {}); c.resume();
    const [s] = await once(server, 'secureConnection'); let n = 0; s.on('data', (d) => { n += d.length; }); s.write('hello'); const e = await new Promise((ok) => { s.on('error', ok); }); console.log('all at once', s.authorized, s.getProtocol(), n, code(e)); if (!s.destroyed) await once(s, 'close'); middle.close(); server.close(); await once(server, 'close');
  }
  // in front of the handshake, and while the program of the server thinks
  const answers = async (name, options, bytes) => { const server = tls.createServer({ ...pair('rsa'), ...options }), c = net.connect(await listen(server), '127.0.0.1'), got = []; c.on('data', (d) => got.push(d)); c.on('error', () => {}); c.write(bytes); const [e, s] = await once(server, 'tlsClientError'); s.destroy(); if (!c.destroyed) await once(c, 'close'); server.close(); await once(server, 'close'); console.log(name, code(e).replace('BAD_RECORD_TYPE', 'WRONG_VERSION_NUMBER')); };
  const empty = Buffer.from([22, 3, 1, 0, 0]); await answers('empty records', {}, Buffer.concat(Array(1000).fill(empty)));
  const hello = await new Promise((ok) => { const s = net.createServer((c) => { c.once('data', (d) => { ok(d); c.destroy(); s.close(); }); }); s.listen(0, '127.0.0.1', () => tls.connect({ port: s.address().port, host: '127.0.0.1', servername: 'localhost' }).on('error', () => {})); });
  // a protocol that the server does not have, in every form
  for (const name of ['x', '\0', '\0'.repeat(255)]) { const server = tls.createServer({ ...pair('rsa'), ALPNProtocols: ['h2'] }), c = tls.connect({ port: await listen(server), host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt'), ALPNProtocols: [name] }); c.on('error', () => {}); const [e] = await Promise.race([once(server, 'tlsClientError'), once(server, 'secureConnection')]); console.log('a protocol with', name.length, 'bytes', e instanceof Error ? code(e) : `in ${JSON.stringify(e.alpnProtocol)}`); c.destroy(); server.close(); await once(server, 'close'); }
  await answers('bytes while the program thinks', { SNICallback: (n, cb) => setImmediate(() => setImmediate(cb, null, null)) }, Buffer.concat([hello, Buffer.alloc(300000, 120)]));
})();
