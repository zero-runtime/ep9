// node: 24.22.1
// stress-every: 50
// stream.compose and readable.compose: the forms of a stage, an error in the middle, an end by a signal.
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
  // compose
  const up = new Transform({
    transform(b, e, cb) {
      cb(null, String(b).toUpperCase());
    },
  });
  await A('compose', () =>
    list(
      compose(async function* (src) {
        for await (const x of src) yield String(x) + '!';
      }, up).end('hej'),
    ));
  await A('compose one', async () => {
    const p = new PassThrough();
    return compose(p) === p;
  });
  for (
    const a of [
      [],
      [1],
      [null],
      [() => 1],
      [() => {}],
      [async function () {}],
      [R(), R()],
      [new Writable({ write() {} }), R()],
      [R(), 5],
      [() => R(), new PassThrough()],
      [{}],
      ['abc'],
      [[1, 2]],
      [Promise.resolve(3)],
    ]
  ) {
    await A('compose ' + a.map((x) => x?.constructor?.name ?? x), async () => {
      const c = compose(...a);
      c.on('error', (e) => log('ev', E(e)));
      const o = [c.constructor.name, c.readable, c.writable];
      const v = c.readable
        ? await Promise.race([
          list(c).catch(E),
          new Promise((ok) => process.nextTick(() => setTimeout(ok, 200, 'waits'))),
        ])
        : 'w';
      return [...o, v];
    });
  }
  {
    const c = compose(async function* (src) {
      for await (const x of src) {
        if (String(x) === 'b') throw new Error('mid');
        yield x;
      }
    }, new PassThrough());
    c.write('a');
    c.write('b');
    c.on('error', (e) => log('compose error', E(e)));
    c.on('data', (d) => log('data', String(d)));
    c.on('close', () => log('compose close'));
    await new Promise((ok) => c.destroyed && c.closed ? ok() : c.once('close', () => setImmediate(ok)));
  }
  {
    const c = compose(new PassThrough(), new PassThrough());
    c.on('close', () => log('cl'));
    c.on('error', (e) => log('er', E(e)));
    c.destroy(new Error('gone'));
    await new Promise((ok) => c.destroyed && c.closed ? ok() : c.once('close', () => setImmediate(ok)));
    log(c.destroyed);
  }
  {
    const r = R(['a', 'b']).compose(async function* (x) {
      for await (const y of x) yield y + y;
    });
    log(await r.toArray());
    await A('compose signal', () => {
      const ac = new AbortController();
      const r = R(['a']).compose(async function* (x, { signal }) {
        for await (const y of x) {
          await new Promise((ok) => signal.addEventListener('abort', ok));
          yield y;
        }
      }, { signal: ac.signal });
      turn().then(() => ac.abort());
      return r.toArray();
    });
  }
})();
