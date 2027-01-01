// stress-every: 900
// node: 24.22.1
// The streams of node:zlib: pieces, flushes, params, reset, close, errors, and what other libraries do with `_handle`.
const zlib = require('node:zlib');
const { pipeline, Readable, Writable } = require('node:stream');
const { finished } = require('node:stream/promises');
const c = zlib.constants;
const NAMES = ['Deflate Inflate', 'Gzip Gunzip', 'DeflateRaw InflateRaw', 'Gzip Unzip', 'Deflate Unzip', 'BrotliCompress BrotliDecompress', 'ZstdCompress ZstdDecompress'].map((x) => x.split(' '));
const err = (e) => `${e?.name} ${e?.code} ${e?.errno} ${e?.message}`;
const text = Buffer.alloc(60000, 'the quick brown fox jumps over the lazy dog, 0123456789 ');
const opts = (name) => (name === 'BrotliCompress' ? { params: { [c.BROTLI_PARAM_QUALITY]: 3 } } : {});
const all = async (s) => { const list = []; for await (const x of s) list.push(x); return Buffer.concat(list); };
const feed = (s, data, size) => { for (let i = 0; i < data.length; i += size) s.write(data.subarray(i, i + size)); s.end(); return s; };
const t = (what, f) => { try { print(what, f()); } catch (e) { print(what, err(e)); } };

(async () => {
  for (const [p, u] of NAMES) {
    for (const [size, chunkSize] of [[60000, 16384], [1000, 64], [70, 1000]]) {
      const data = size === 70 ? text.subarray(0, 700) : text;
      const packer = feed(new zlib[p]({ ...opts(p), chunkSize }), data, size);
      const packed = await all(packer);
      const unpacker = feed(new zlib[u]({ chunkSize }), packed, size === 70 ? 1 : size);
      const plain = await all(unpacker);
      print(p, u, size, chunkSize, plain.equals(data), packer.bytesWritten, unpacker.bytesWritten === packed.length, packer._closed, unpacker.destroyed);
    }
    // A pipeline into a slow reader: the outputs wait for it.
    let n = 0;
    const slow = new Writable({ highWaterMark: 1, write(x, e, cb) { n += x.length; setImmediate(cb); } });
    await new Promise((ok) => pipeline(Readable.from([text, text]), zlib[`create${p}`](opts(p)), zlib[`create${u}`]({ chunkSize: 4096 }), slow, (e) => ok(print(p, 'pipeline', e, n))));
    // A flush gives all bytes so far.
    const packer = zlib[`create${p}`](opts(p));
    const unpacker = zlib[`create${u}`]();
    packer.on('data', (x) => unpacker.write(x));
    const got = [];
    unpacker.on('data', (x) => got.push(x));
    for (const word of ['one', 'two', 'three']) {
      packer.write(word);
      await new Promise((ok) => packer.flush(ok));
      while (Buffer.concat(got).length < word.length) await new Promise(setImmediate);
      print(p, 'flush', Buffer.concat(got.splice(0)).toString());
    }
    packer.end();
    await finished(packer);
    await new Promise((ok) => packer.flush(ok));
    // reset() starts a new stream of bytes.
    const again = zlib[`create${u}`]();
    const good = zlib[p[0].toLowerCase() + p.slice(1) + 'Sync'](text.subarray(0, 100), opts(p));
    const out = [];
    again.on('data', (x) => out.push(x));
    await new Promise((ok) => again.write(good.subarray(0, 20), ok));
    again.reset();
    out.length = 0;
    again.end(good);
    await finished(again);
    print(p, 'reset', Buffer.concat(out).equals(text.subarray(0, 100)));
    // Errors.
    const bad = zlib[`create${u}`]();
    const events = [];
    for (const e of ['error', 'close', 'end', 'finish', 'data']) bad.on(e, (x) => events.push(e === 'error' ? err(x) : e));
    bad.end(Buffer.from('not packed at all, no'));
    await new Promise((ok) => bad.on('close', ok));
    print(u, events.join(' | '), bad.destroyed, bad._handle);
    const cut = zlib[`create${u}`]();
    cut.end(good.subarray(0, good.length - 1));
    print(u, 'cut', await all(cut).then((x) => x.length, err));
    // Bytes behind the end.
    for (const rejectGarbageAfterEnd of [false, true]) {
      const tail = zlib[`create${u}`]({ rejectGarbageAfterEnd });
      tail.write(good);
      tail.end(Buffer.alloc(9));
      print(u, 'tail', rejectGarbageAfterEnd, await all(tail).then((x) => x.length, err));
    }
    // close() while a thread works, twice, with a callback.
    const closing = zlib[`create${p}`](opts(p));
    closing.on('error', (e) => print('error', err(e)));
    const written = new Promise((ok) => closing.write(text, (e) => ok(print(p, 'written', err(e)))));
    await new Promise((ok) => closing.close((e) => ok(print(p, 'closed', err(e), closing._closed))));
    closing.close();
    t('write after close', () => closing.write('x'));
    t('reset after close', () => closing.reset());
    await written;
  }

  // params(): other levels in the middle.
  const deflate = zlib.createDeflate({ level: 9 });
  const parts = [];
  deflate.on('data', (x) => parts.push(x));
  deflate.write(text);
  await new Promise((ok) => deflate.params(0, c.Z_DEFAULT_STRATEGY, (e) => ok(print('params', e, deflate._level, deflate._strategy))));
  deflate.write(text);
  await new Promise((ok) => deflate.params(0, c.Z_DEFAULT_STRATEGY, ok));
  await new Promise((ok) => deflate.params(5, c.Z_FILTERED, ok));
  deflate.end(text);
  await finished(deflate);
  const packed = Buffer.concat(parts);
  print(packed.length > 60000, zlib.inflateSync(packed).equals(Buffer.concat([text, text, text])), deflate._level, deflate._strategy);
  for (const args of [[10, 0], [1, 9], ['x', 0], [undefined, 'x'], [1]]) t(`params ${args}`, () => zlib.createGzip().params(...args));
  for (const k of [9, -1, 'x', 2.5]) t(`flush ${k}`, () => zlib.createGzip().flush(k));
  t('flush 3 of zstd', () => zlib.createZstdCompress().flush(3));

  // `_handle` and `_processChunk`, as minizlib and pngjs use them.
  const gzip = new zlib.Gzip();
  const handle = gzip._handle;
  const { close } = handle;
  let closes = 0;
  handle.close = () => { closes++; };
  const { concat } = Buffer;
  Buffer.concat = (list) => list;
  // (the next call writes over the output buffer: a copy)
  const copy = (x) => (Array.isArray(x) ? x.map((y) => Buffer.from(y)) : Buffer.from(x));
  const first = copy(gzip._processChunk(text, c.Z_SYNC_FLUSH));
  gzip._handle = handle;
  const second = copy(gzip._processChunk(Buffer.alloc(0), c.Z_FINISH));
  gzip._handle = handle;
  Buffer.concat = concat;
  handle.close = close;
  const joined = Buffer.concat([first, second].flat());
  print('sync', Array.isArray(first), closes, zlib.gunzipSync(joined).equals(text), gzip.bytesWritten);
  gzip.close();
  const own = new zlib.Inflate({ chunkSize: 1000 });
  own.on('error', () => {});
  const source = zlib.deflateSync(text);
  let off = 0; let total = 0;
  for (;;) {
    const r = own._handle.writeSync(c.Z_FINISH, source, off, source.length - off, own._outBuffer, 0, 1000);
    const [room, rest] = own._writeState;
    total += 1000 - room;
    off = source.length - rest;
    if (room) { print('writeSync', r, total, rest); break; }
  }
  own.close();
  for (const args of [[0, source, 5, source.length, own._outBuffer, 0, 1000], [0, source, 0, 5, own._outBuffer, 900, 101], [0, null, 0, 0, own._outBuffer, 0, 1000]]) t('bounds', () => zlib.createInflate()._handle.writeSync(...args));
  // The size of the outputs changes in the middle of a chunk, and calls of writeSync come between two answers: no byte is
  // lost or comes twice (ep9: a thread has made the next outputs already).
  for (const [p, u] of NAMES) {
    const packed = zlib[p[0].toLowerCase() + p.slice(1) + 'Sync'](text, opts(p));
    for (const size of [64, 999, 1001, 5000, 70000]) {
      const s = zlib[`create${u}`]({ chunkSize: 1000 });
      const list = [];
      s.on('data', (x) => {
        // (only behind a full output: the next one gets a new buffer then)
        if (list.push(x) % 3 === 0 && x.length === s._chunkSize) s._chunkSize = list.length % 2 ? size : 1000;
      });
      s.end(packed);
      await finished(s);
      print(u, 'chunkSize', size, Buffer.concat(list).equals(text), s.bytesWritten === packed.length);
    }
    for (const room of [1, 10, 3000]) {
      const s = zlib[`create${u}`]({ chunkSize: 1000 });
      const between = [];
      let n = 0;
      const list = [];
      s.on('data', (x) => {
        list.push(x);
        if (++n !== 2 && n !== 5) return;
        const b = Buffer.alloc(room);
        s._handle.writeSync(0, Buffer.alloc(0), 0, 0, b, 0, room);
        between.push(room - s._writeState[0]);
        list.push(b.subarray(0, room - s._writeState[0]));
      });
      // (a cut chunk: more input comes behind it)
      s.write(packed.subarray(0, packed.length - 9));
      s.end(packed.subarray(packed.length - 9));
      await finished(s);
      print(u, 'writeSync between', room, Buffer.concat(list).equals(text), between.length);
    }
  }
  {
    // reset() with outputs that wait: the rest of the input is a new stream of bytes, which it cannot be.
    const s = zlib.createInflate({ chunkSize: 1000 });
    s.once('data', () => s.reset());
    s.end(zlib.deflateSync(text));
    print('reset between', await all(s).then((x) => x.length, err));
  }
  // A class below one of these, in the old form and in the new one.
  function Old(o) { zlib.Inflate.call(this, o); this.mine = 1; }
  Object.setPrototypeOf(Old.prototype, zlib.Inflate.prototype);
  class New extends zlib.Unzip { constructor() { super({ chunkSize: 128 }); } _transform(x, e, cb) { this.seen = (this.seen ?? 0) + x.length; super._transform(x, e, cb); } }
  for (const s of [new Old({}), new New()]) { s.end(source); print(s.constructor.name, (await all(s)).equals(text), s.seen === source.length, s.mine); }
  // A handle of the program's own.
  const other = new zlib.Deflate();
  other._handle = { write(...args) { print('own write', args.length, args[0]); other._writeState.set([5, 0]); setImmediate(() => this.cb()); }, close() { print('own close'); } };
  other.end('abc');
  other.resume();
  await finished(other);
  print(zlib.createGzip(null)._chunkSize, zlib.createGzip({ encoding: 'utf8', objectMode: true }).readableObjectMode);
  const warned = new Promise((ok) => process.once('warning', (w) => ok(print(w.name, w.code, w.message))));
  print(zlib.Gzip({ level: 3 })._level, zlib.Inflate() instanceof zlib.Inflate);
  await warned;
})();
