// stress-every: 150
// node: 24.22.1
// The functions of node:zlib that take all the data at once: the short way with no stream, and each way out of it.
const zlib = require('node:zlib');
const PAIRS = [['deflate', 'inflate'], ['gzip', 'gunzip'], ['deflateRaw', 'inflateRaw'], ['deflate', 'unzip'], ['gzip', 'unzip'], ['brotliCompress', 'brotliDecompress'], ['zstdCompress', 'zstdDecompress']];
const text = 'the quick brown fox jumps over the lazy dog, '.repeat(9);
const err = (e) => `${e.name} ${e.code} ${e.errno} ${e.message} [${Object.keys(e)}]`;
const t = (what, f) => { try { print(what, f()); } catch (e) { print(what, err(e)); } };
const later = (name, ...args) => new Promise((ok) => {
  try { zlib[name](...args, function(e, r) { ok(e ? `later ${err(e)} ${arguments.length}` : r); }); } catch (e) { ok(`now ${err(e)}`); }
});
const FAST = { params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 4 } };
const pack = (p, data, o) => zlib[p + 'Sync'](data, p === 'brotliCompress' ? { ...FAST, ...o } : o);

(async () => {
  // All kinds of data.
  const values = { string: 'h\u00e9 \u4e2d \ud83d\ude00', empty: '', buffer: Buffer.from(text), part: Buffer.from(text).subarray(5, 99), u16: new Uint16Array([1, 2, 3]), view: new DataView(new ArrayBuffer(9), 2, 5), array: new ArrayBuffer(7), shared: new Uint8Array(new SharedArrayBuffer(4)) };
  for (const [p, u] of PAIRS) {
    for (const [name, v] of Object.entries(values)) {
      const packed = pack(p, v);
      const plain = zlib[u + 'Sync'](packed);
      const two = await later(u, packed);
      const three = await later(u, await later(p, v, p === 'brotliCompress' ? FAST : {}));
      const same = plain.equals(two) && plain.equals(three);
      print(p, u, name, Buffer.isBuffer(packed), Buffer.isBuffer(plain), Buffer.isBuffer(two), same, plain.length, plain.toString('hex').slice(0, 24));
    }
    for (const v of [undefined, null, 5, {}, [1], Symbol('s')]) {
      t(`${p} ${String(v?.toString?.() ?? v)}`, () => zlib[p + 'Sync'](v));
      print(' ', String(await later(u, v).then((r) => (Buffer.isBuffer(r) ? r.toString('hex') : r))));
    }
  }

  // Wrong and short data.
  for (const [p, u] of PAIRS) {
    const packed = pack(p, text);
    for (const [name, bytes] of [['cut', packed.subarray(0, packed.length - 5)], ['junk', Buffer.from('this is no packed data at all')], ['empty', Buffer.alloc(0)], ['tail', Buffer.concat([packed, Buffer.from([1, 2, 3, 4, 5, 6, 7, 8, 9])])], ['zeros', Buffer.concat([packed, Buffer.alloc(20)])], ['twice', Buffer.concat([packed, packed])]]) {
      for (const o of [undefined, { rejectGarbageAfterEnd: true }, { finishFlush: p.startsWith('b') || p.startsWith('z') ? 1 : 2 }]) {
        // (how much comes of cut data depends on the packer, which is not the one of node)
        const shown = (r) => (typeof r === 'string' ? r : name === 'cut' ? text.startsWith(r.toString()) && r.length > 50 : r.length);
        t(`${u} ${name} ${JSON.stringify(o)}`, () => shown(zlib[u + 'Sync'](bytes, o)));
        print(' ', shown(await later(u, bytes, o ?? {})));
      }
    }
  }

  // Options that are wrong, and the order of the checks.
  const wrong = [{ chunkSize: 63 }, { chunkSize: '64' }, { chunkSize: Infinity }, { chunkSize: NaN }, { chunkSize: 64.5 }, { flush: 9 }, { flush: 'x' }, { finishFlush: -1 }, { finishFlush: 5.5 }, { windowBits: 7 }, { windowBits: 16 }, { windowBits: 0 }, { windowBits: null }, { windowBits: 8 }, { level: 10 }, { level: -2 }, { level: '5' }, { memLevel: 0 }, { memLevel: 10 },
    { strategy: 5 }, { strategy: -1 }, { dictionary: 'abc' }, { dictionary: null }, { dictionary: [1] }, { maxOutputLength: 0 }, { maxOutputLength: 'x' }, { maxOutputLength: 2 ** 53 }, { rejectGarbageAfterEnd: 1 }, { level: 11, chunkSize: 1 }, { params: 5 }, { params: { 1: 'x' } }, { params: { x: 1 } }, { params: { 999: 1 } }, { params: { 1.5: 1 } }, { params: { '-1': 1 } }, { params: null }, { pledgedSrcSize: 'x' }, { pledgedSrcSize: 1.5 }, { pledgedSrcSize: -1 }, null, 0, 'abc', 5];
  for (const [p, u] of PAIRS) {
    for (const o of wrong) {
      if (p === 'brotliCompress' && !(o?.params)) continue;
      const shown = o && typeof o === 'object' ? JSON.stringify(o) + (o.chunkSize ?? '') : String(o);
      t(`${p} ${shown}`, () => zlib[p + 'Sync'](text, o && typeof o === 'object' ? { ...o } : o).length > 0);
      const packed = pack(p, text);
      t(`${u} ${shown}`, () => zlib[u + 'Sync'](packed, o && typeof o === 'object' ? { ...o } : o).length);
    }
  }
  print(await later('gzip', text, { level: 99 }), '|', await later('gzip', text, 5).then((r) => r.length > 9));
  for (const f of [() => zlib.gzip(text), () => zlib.gzip(text, {}), () => zlib.gzip(text, {}, 5), () => zlib.gzip(5, {}, undefined), () => zlib.gzip(text, { level: 99 }, 5)]) t('callback', f);

  // `flush` beside `finishFlush`: a call with a callback writes the data with the first one, as a stream does; one with Sync
  // knows the last one alone.
  for (const [p, u] of PAIRS.filter(([, u]) => u !== 'unzip')) {
    const most = p.startsWith('b') ? 3 : p.startsWith('z') ? 2 : 5;
    for (let flush = 0; flush <= most; flush++) {
      const row = [];
      for (let finishFlush = 0; finishFlush <= most; finishFlush++) {
        const o = { flush, finishFlush };
        const plain = (x) => { try { return zlib[u + 'Sync'](x).length; } catch (e) { return e.code; } };
        const x = await later(p, text, p.startsWith('b') ? { ...FAST, ...o } : o);
        let now; try { now = plain(pack(p, text, o)); } catch (e) { now = e.code; }
        row.push(`${typeof x === 'string' ? x : plain(x)}/${now}`);
      }
      print(p, 'flush', flush, row.join(' '));
    }
  }

  // More output than allowed.
  for (const [p, u] of PAIRS) {
    const packed = pack(p, 'a'.repeat(100000));
    for (const n of [1, 99999, 100000, 100001]) {
      t(`${u} most ${n}`, () => zlib[u + 'Sync'](packed, { maxOutputLength: n }).length);
      const r = await later(u, packed, { maxOutputLength: n });
      print(' ', typeof r === 'string' ? r : r.length);
    }
  }

  // Each way out of the short way: what node's way shows of the options and of the stream.
  const packed = zlib.gzipSync(text);
  for (const [name, f] of [['gunzipSync', async (d, o) => zlib.gunzipSync(d, o)], ['gunzip', (d, o) => later('gunzip', d, o)]]) {
    const both = await f(packed, { info: true });
    print(name, 'info', Object.keys(both), both.buffer.toString() === text, both.engine instanceof zlib.Gunzip, both.engine.bytesWritten === packed.length, both.engine._closed);
    print(name, 'info of 0', (await f(packed, { info: 0 })).toString() === text);
    const reads = [];
    const o = { get level() { reads.push('level'); return 1; }, get info() { reads.push('info'); return false; }, get chunkSize() { reads.push('chunkSize'); return 64; }, get params() { reads.push('params'); } };
    print(name, 'getters', (await f(packed, o)).toString() === text, reads.join());
    const asked = new Set();
    print(name, 'proxy', (await f(packed, new Proxy({ chunkSize: 100 }, { get(x, k) { asked.add(String(k)); return x[k]; } }))).toString() === text, [...asked].slice(0, 9).join());
    print(name, 'above', String(await f(packed, Object.create({ maxOutputLength: 3 })).catch(err)));
    print(name, 'not known', (await f(packed, { highWaterMark: 1, transform: 5 })).toString() === text, (await f(packed, { [Symbol('x')]: 1 })).toString() === text);
  }
  // A view that says more bytes than it has.
  const spoofed = Object.defineProperty(new Uint8Array(9), 'byteLength', { get: () => 5000 });
  for (const [p] of PAIRS) t(`${p} spoofed`, () => zlib[p + 'Sync'](spoofed));
  const raw = { windowBits: 8 };
  zlib.deflateRawSync('x', raw);
  print(raw.windowBits);
  // A dictionary.
  const dictionary = Buffer.from(text.slice(0, 100));
  for (const [p, u] of PAIRS) {
    const packed = pack(p, text, { dictionary });
    for (const d of [dictionary, new Uint8Array(dictionary).buffer, undefined, Buffer.from('another one')]) {
      if (p !== 'deflate' && !(d && d.byteLength === 100)) continue;
      t(`${u} dictionary ${d?.byteLength}`, () => zlib[u + 'Sync'](packed, { dictionary: d }).toString() === text);
    }
  }
  // zstd: the size that was said before, a checksum, a window.
  const c = zlib.constants;
  for (const o of [{ pledgedSrcSize: text.length }, { pledgedSrcSize: 3 }, { params: { [c.ZSTD_c_checksumFlag]: 1, [c.ZSTD_c_compressionLevel]: 9 } }, { params: { [c.ZSTD_c_windowLog]: 99 } }, { params: { [c.ZSTD_c_checksumFlag]: true } }]) t(JSON.stringify(o), () => zlib.zstdDecompressSync(zlib.zstdCompressSync(text, o)).toString() === text);
  t('window', () => zlib.zstdDecompressSync(zlib.zstdCompressSync(text), { params: { [c.ZSTD_d_windowLogMax]: 5 } }));
  // A last flush that is not the end: with a callback there is one more step, so all of the text comes.
  for (const [p, u] of [['gzip', 'gunzip'], ['deflate', 'inflate'], ['gzip', 'unzip']]) {
    const packed = zlib[p + 'Sync'](text);
    for (const finishFlush of [c.Z_BLOCK, c.Z_SYNC_FLUSH, c.Z_NO_FLUSH]) print(u, finishFlush, await later(u, packed, { finishFlush }).then((b) => b.toString() === text, (e) => e.code));
  }
  // Large data with many outputs, and calls side by side that end in any order.
  const large = Buffer.alloc(300000, text);
  const all = await Promise.all(PAIRS.map(async ([p, u]) => (await later(u, await later(p, large, p[0] === 'b' ? FAST : {}))).equals(large)));
  print(all.join());
})();
