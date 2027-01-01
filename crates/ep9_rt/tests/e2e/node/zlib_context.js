// stress-every: 20
// node: 24.22.1
// The async context of node:zlib: the events of a stream and its callbacks run in the context that made the stream (its
// `_handle` is the resource ZLIB), a function that takes all data at once in the context of the call.
const zlib = require('node:zlib');
const { AsyncLocalStorage, createHook, executionAsyncResource } = require('node:async_hooks');
const als = new AsyncLocalStorage();
const kinds = [];
const hook = createHook({ init(id, type, trigger, resource) { if (type === 'ZLIB') kinds.push(resource); } }).enable();
const text = Buffer.alloc(50000, 'some words and other words ');
const PAIRS = { Deflate: 'Inflate', Gzip: 'Gunzip', BrotliCompress: 'BrotliDecompress', ZstdCompress: 'ZstdDecompress' };
const FAST = { params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 3 } };
const small = (name) => name[0].toLowerCase() + name.slice(1);

(async () => {
  for (const [p, u] of Object.entries(PAIRS)) {
    const packed = zlib[`${small(p)}Sync`](text, p[0] === 'B' ? FAST : {});
    kinds.length = 0;
    const seen = {};
    const note = (what) => () => { (seen[what] ??= new Set()).add(als.getStore()); };
    const s = als.run('make', () => zlib[`create${u}`]({ chunkSize: 1000 }));
    let handles = 0;
    als.run('listen', () => {
      s.on('data', note('data'));
      s.on('data', () => { handles += executionAsyncResource() === s._handle; });
      for (const e of ['end', 'finish', 'close']) s.on(e, note(e));
    });
    als.run('write', () => s.write(packed.subarray(0, 20), note('write')));
    als.run('flush', () => s.flush(note('flush')));
    als.run('end', () => s.end(packed.subarray(20), note('ended')));
    await new Promise((ok) => s.on('close', ok));
    print(u, Object.entries(seen).map(([k, v]) => `${k}=${[...v]}`).sort().join(' '), kinds.length, kinds[0]?.constructor.name, handles > 1);
    const bad = als.run('make', () => zlib[`create${u}`]());
    bad.write('no such data');
    await new Promise((ok) => als.run('listen', () => bad.on('error', () => ok(print(u, 'error', als.getStore())))));
    await new Promise((ok) => als.run('call', () => zlib[small(p)](text, FAST[p] ?? {}, () => ok(print(p, 'callback', als.getStore())))));
    await new Promise((ok) => als.run('call', () => zlib[small(u)]('no such data', () => ok(print(u, 'callback with an error', als.getStore())))));
  }
  const d = als.run('make', () => zlib.createDeflate().resume());
  await new Promise((ok) => als.run('params', () => d.params(1, 1, () => ok(print('params', als.getStore())))));
  await new Promise((ok) => als.run('close', () => d.close(() => ok(print('close', als.getStore())))));
  hook.disable();
})();
