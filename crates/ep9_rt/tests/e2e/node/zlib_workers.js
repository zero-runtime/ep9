// stress-every: 300
// node: 24.22.1
// node:zlib in two threads at the same time, a worker that ends in the middle of its work, streams that nobody closes,
// and the end of the program with work that nobody waits for.
const zlib = require('node:zlib');
const { Worker } = require('node:worker_threads');
const text = Buffer.alloc(200000, 'one thread and another one ');
const PAIRS = { gzip: 'gunzip', deflateRaw: 'inflateRaw', zstdCompress: 'zstdDecompress' };
const pair = (p, data) => new Promise((ok, no) => zlib[p](data, (e, x) => (e ? no(e) : zlib[PAIRS[p]](x, (e2, y) => (e2 ? no(e2) : ok(y.equals(data)))))));
const code = `
  const zlib = require('node:zlib'); const { parentPort, workerData } = require('node:worker_threads');
  const text = Buffer.from(workerData.text);
  if (workerData.ends) { for (const p of ['Gzip', 'ZstdCompress', 'BrotliCompress']) for (let i = 0; i < 4; i++) { const s = zlib['create' + p](); s.resume(); s.write(text); zlib.gzip(text, () => {}); } parentPort.postMessage('works'); setInterval(() => {}, 1000); } else {
    let n = 0; const all = Object.entries(${JSON.stringify(PAIRS)});
    for (const [p, u] of all) zlib[p](text, (e, x) => zlib[u](x, (e2, y) => { n += y.equals(text); if (n === all.length) parentPort.postMessage(n); }));
  }`;
const run = (ends) => new Promise((ok) => {
  const w = new Worker(code, { eval: true, workerData: { text, ends } });
  w.on('message', (m) => { if (ends) w.terminate().then((c) => ok(`${m} ${c}`)); else ok(m); });
});
(async () => {
  const here = Object.keys(PAIRS).map((p) => pair(p, text));
  print(await run(false), (await Promise.all(here)).join());
  print(await run(true));
  // Nobody closes these; the collector takes them, also with a codec that has a thread of its own.
  let n = 0;
  const once = (type) => new Promise((ok) => { const s = zlib[`create${type}`](); s.on('data', () => {}); s.write('abc', () => { n++; ok(); }); });
  for (let i = 0; i < 30; i++) { await Promise.all([once('Gzip'), once('ZstdCompress'), once('Deflate')]); if (i % 10 === 0) gc(); }
  print(n, zlib.gunzipSync(zlib.gzipSync('still works')).toString());
  // The same after a time with many streams: the memory of the dead ones does not stay.
  const many = Array.from({ length: 600 }, () => zlib.createDeflate());
  await Promise.all(many.map((s) => new Promise((ok) => s.write('abc', ok))));
  for (const s of many.splice(0)) s.destroy();
  const before = process.memoryUsage().external;
  for (let i = 0; i < 400; i++) { await once('Deflate'); if (i % 40 === 0) gc(); }
  gc();
  print(process.memoryUsage().external - before < 60e6);
  // A stream that closes while a thread works and whose callback throws then: the codec ends too.
  {
    let thrown = 0;
    const count = () => { thrown++; };
    process.on('uncaughtException', count);
    const handles = [];
    const before = process.memoryUsage().external;
    for (let i = 0; i < 200; i++) {
      const s = zlib.createDeflate();
      handles.push(s._handle);
      s.write('abc', () => { throw new Error('mine'); });
      s.close();
      await new Promise((ok) => setTimeout(ok, 1));
    }
    while (thrown < 200) await new Promise((ok) => setTimeout(ok, 1));
    process.off('uncaughtException', count);
    gc();
    print(thrown, handles.length, process.memoryUsage().external - before < 20e6);
  }
  // Many calls at once: more than there are threads.
  print((await Promise.all(Array.from({ length: 40 }, (_, i) => pair('gzip', Buffer.alloc(1000 + i, 'x'))))).every((x) => x));
  process.on('exit', (c) => print('exit', c));
  zlib.gzip(text, () => print('never'));
  zlib.createZstdCompress().write(text, () => print('never'));
  process.exit(0);
})();
