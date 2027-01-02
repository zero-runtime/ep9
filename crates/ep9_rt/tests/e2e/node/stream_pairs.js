// node: 24.22.1
// stress-every: 100
// stream.duplexPair, Duplex.from and node:stream/consumers.
const s = require('stream');
const { Readable, Writable, Duplex, Transform, PassThrough, compose, duplexPair, pipeline, finished } = s;
const { text, json, arrayBuffer, buffer, blob, bytes } = require('stream/consumers');
const ps = require('stream/promises');
const log = (...a) => console.log(...a);
const E = (e) => (e instanceof SyntaxError ? e.name : `${e?.name} ${e?.code} ${e?.message}`);
const A = async (n, f) => {
  try {
    log(n, await f());
  } catch (e) {
    log(n, E(e), e?.cause && E(e.cause));
  }
};
const R = (a = [1, 2, 3, 4]) => Readable.from(a);
const sleep = (n) => new Promise((ok) => setTimeout(ok, n));
const list = async (r) => {
  const o = [];
  for await (const x of r) o.push(Buffer.isBuffer(x) ? 'B' + x : x);
  return o;
};
const turn = () => new Promise((ok) => setImmediate(() => setImmediate(ok)));
(async () => {
  // duplexPair
  {
    const [a, b] = duplexPair({ highWaterMark: 4 });
    log(a instanceof Duplex, a.readableHighWaterMark, b.writableHighWaterMark, a.constructor.name);
    const ev = [];
    for (const [n, x] of [['a', a], ['b', b]]) {
      x.setEncoding('utf8');
      for (const e of ['data', 'end', 'finish', 'close', 'drain', 'error']) {
        x.on(e, (v) => ev.push(n + e + (typeof v === 'string' ? v : v ? E(v) : '')));
      }
    }
    log(a.write('hello'), b.write('yo'), a.write(''));
    a.end('bye', () => ev.push('acb'));
    await turn();
    log(ev.join());
    b.end();
    await turn();
    log(ev.join(), a.destroyed, b.destroyed);
    const [c, d] = duplexPair();
    d.on('close', () => log('d close')).on('error', (e) => log(E(e)));
    c.on('error', (e) => log('c', E(e)));
    c.destroy(new Error('x'));
    await turn();
    log(d.destroyed, c.destroyed);
    const [g, h] = duplexPair({ objectMode: true });
    h.on('data', (v) => log(v));
    g.write({ a: 1 });
    g.write(5);
    g.end();
    await turn();
  }
  // Duplex.from
  for (
    const v of [
      null,
      undefined,
      1,
      'abc',
      Buffer.from('xy'),
      [1, 2],
      {},
      { readable: R([1]) },
      {
        writable: new Writable({
          write(b, e, cb) {
            cb();
          },
        }),
      },
      { readable: 1, writable: 2 },
      R([7]),
      Promise.resolve('p'),
      Promise.reject(new Error('pr')),
      async function* () {
        yield 1;
      },
      async () => {},
      () => 1,
      new Map([[1, 2]]),
      new Set([5]),
      (async function* () {
        yield 9;
      })(),
    ]
  ) {
    await A(
      'from ' + require('util').inspect(v, { depth: 0, breakLength: Infinity }).slice(0, 60).replace(/\n.*/s, ''),
      async () => {
        const d = Duplex.from(v);
        d.on('error', () => {});
        const o = [d.readable, d.writable, d.readableObjectMode, d.writableObjectMode, d.allowHalfOpen];
        if (d.writable) d.end();
        return [...o, d.readable ? await Promise.race([list(d), sleep(200).then(() => 'waits')]) : '-'];
      },
    );
  }
  // consumers
  const C = { text, json, arrayBuffer, buffer, bytes };
  for (const k in C) {
    for (
      const v of [
        R(['{"a"', ':1}']),
        R([Buffer.from('é').subarray(0, 1), Buffer.from('é').subarray(1)]),
        R([1]),
        R([]),
        R([{}]),
        ['x', 'y'],
        'abc',
        null,
        R([new Uint8Array([65, 66])]),
        R([new Uint16Array([65])]),
      ]
    ) {
      if (!C[k]) {
        log(k, 'none');
        break;
      }
      await A(k, async () => {
        const r = await C[k](v);
        return r?.arrayBuffer ? [r.constructor.name, r.size, r.type, await r.text()] : r;
      });
    }
  }
})();
