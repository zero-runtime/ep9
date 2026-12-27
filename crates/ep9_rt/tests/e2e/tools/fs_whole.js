// Whole files above 512 KB come in pieces: the bytes are right, the loop runs between two pieces, and an
// abort in the middle ends the read. A buffer that is detached before its write, the error of a write,
// names that no file can have on Windows, a read into shared memory.
// node: 24.22.1
// stress-every: 40
'use strict';
const fs = require('fs'), fsp = require('fs/promises'), path = require('path'), os = require('os');
const dir = path.join(fs.realpathSync(os.tmpdir()), `ep9 fs_whole ${process.pid}`);
fs.rmSync(dir, { recursive: true, force: true }); fs.mkdirSync(dir);
const p = (name) => path.join(dir, name);
const cb = (k, ...a) => new Promise((done) => fs[k](...a, (e, v) => done(e ?? v)));
const err = (e) => [e.name, e.code, e.cause === undefined ? '-' : String(e.cause), e.message, Object.keys(e).join()].join(' | ');
const text = (v) => (typeof v === 'string' ? 'text ' : `${v.constructor.name} `) + v.length;
const K = 1024;
(async () => {
  // Characters of 1, 2, 3 and 4 bytes stand on the borders of the pieces.
  const line = 'a\u00e9\u20ac\u{1f600}z'; const long = 'x' + line.repeat(120_000); const bytes = Buffer.from(long);
  fs.writeFileSync(p('long'), long); console.log(bytes.length > 2 * 512 * K, fs.statSync(p('long')).size === bytes.length);
  for (const enc of [undefined, 'utf8', 'utf-8', 'UTF8', 'latin1', 'utf16le', 'base64', 'hex']) {
    const want = enc === undefined ? bytes : bytes.toString(enc); const same = (v) => typeof v === typeof want && (enc === undefined ? want.equals(v) : want === v);
    const all = [await cb('readFile', p('long'), enc), await fsp.readFile(p('long'), enc), fs.readFileSync(p('long'), enc)];
    console.log(enc, text(all[0]), all.map(same).join());
  }
  // The sizes at the borders.
  for (const size of [0, 1, 512 * K - 1, 512 * K, 512 * K + 1, K * K]) {
    const data = Buffer.alloc(size, 'ab\u00e9'); fs.writeFileSync(p('border'), data); const fd = fs.openSync(p('border'), 'r');
    const all = [await cb('readFile', p('border')), await fsp.readFile(p('border')), fs.readFileSync(p('border')), await cb('readFile', fd), fs.readFileSync(fd)];
    console.log(size, all.map((v) => v.equals(data) || v.length).join(), (await fsp.readFile(p('border'), 'utf8')) === data.toString(), all[0].buffer.byteLength === size); fs.closeSync(fd);
  }
  // A read from the place of the file on: the size of the file is more than what is left.
  { const fd = fs.openSync(p('long'), 'r'); fs.readSync(fd, Buffer.alloc(700_000)); const rest = await cb('readFile', fd); console.log(rest.equals(bytes.subarray(700_000)), (await cb('readFile', fd, 'utf8')) === ''); fs.closeSync(fd); }
  // The loop runs between two pieces, and an abort ends the read.
  fs.writeFileSync(p('big'), Buffer.alloc(8 * K * K, 1));
  const turns = async (f) => { let n = 0, on = true; const turn = () => { n++; if (on) setImmediate(turn); }; setImmediate(turn); await f(); on = false; return n; };
  console.log((await turns(() => cb('readFile', p('big')))) >= 16, (await turns(() => fsp.readFile(p('big'), 'latin1'))) >= 16, (await turns(() => fsp.readFile(p('big'), 'utf8'))) >= 16);
  for (const encoding of [undefined, 'utf8']) for (const f of ['readFile', 'promise']) {
    const ac = new AbortController(); let n = 0; const turn = () => { if (++n === 6) ac.abort('in the middle'); else setImmediate(turn); }; setImmediate(turn);
    const o = { signal: ac.signal, encoding }; const v = f === 'promise' ? await fsp.readFile(p('big'), o).catch((e) => e) : await cb(f, p('big'), o); console.log(encoding, f, v instanceof Error ? err(v) : text(v));
  }
  // A buffer that is detached after the call.
  for (const size of [10, 2_000_000]) {
    const data = new Uint8Array(size); const written = fsp.writeFile(p('gone'), data); data.buffer.transfer();
    console.log(size, await written.catch(err), fs.statSync(p('gone')).size);
  }
  // The list of the buffers is taken at the call.
  { const h = await fsp.open(p('gone'), 'w+'); const { fd } = h; const parts = () => [Buffer.from('first,'), Buffer.from(new ArrayBuffer(3)).fill('b'), Buffer.from(',last')];
    const calls = { writev: (l) => cb('writev', fd, l, 0), 'h.writev': (l) => h.writev(l, 0) };
    for (const k in calls) { fs.ftruncateSync(fd); const l = parts(); const made = calls[k](l); l.length = 1; const v = await made; console.log(k, v.bytesWritten ?? v, fs.statSync(p('gone')).size); }
    const into = [Buffer.alloc(2), Buffer.alloc(3)]; const [a, b] = into; const read = cb('readv', fd, into, 0); into.length = 0; console.log('readv', await read, `${a}${b}`);
    const more = [Buffer.alloc(2), Buffer.alloc(3)]; const [c, d] = more; const reads = h.readv(more, 0); more.length = 0; console.log('h.readv', (await reads).bytesRead, `${c}${d}`); await h.close(); }
  console.log(await fsp.writeFile(p('parts'), [new Uint8Array(0), 'a', Buffer.alloc(600_000, 'b'), '', 'c']), fs.statSync(p('parts')).size);
  // An abort while a chunk of an iterable becomes bytes: node asks the signal after the write of the chunk.
  { const ac = new AbortController(); const chunks = ['a', 'b', 'c'].map((v, i) => ({ [Symbol.toPrimitive]() { if (i === 1) ac.abort('at b'); return v; } }));
    console.log(await fsp.writeFile(p('parts'), chunks, { signal: ac.signal }).catch(err), fs.readFileSync(p('parts'), 'utf8')); }
  // The error of a write names no file.
  for (const [data, o] of [['abc', { flag: 'r' }], ['abc', { flag: 'r', encoding: 'utf8' }], ['abc', { flag: 'r', encoding: 'latin1' }], [Buffer.from('abc'), { flag: 'r' }]]) {
    try { fs.writeFileSync(p('long'), data, o); console.log('written'); } catch (e) { console.log(err(e)); }
  }
  // `force`: a name that no file can have is a file that is not there.
  for (const name of ['a*', 'a?b', 'a<b', 'a|b', 'a"b', '*']) for (const o of [{ force: true }, { force: true, recursive: true }]) console.log(name, fs.rmSync(p(name), o));
  // Memory that threads share, a part of a view, the end of the file.
  const fd = fs.openSync(p('long'), 'r'); const shared = new Uint8Array(new SharedArrayBuffer(8)); const part = new Uint8Array(new ArrayBuffer(8, { maxByteLength: 16 }), 2, 4);
  console.log(fs.readSync(fd, shared, 2, 4, 0), shared.join(), fs.readSync(fd, part, 1, 3, 0), new Uint8Array(part.buffer).join(), fs.readSync(fd, part, 0, 4, bytes.length - 1), fs.readSync(fd, part, 0, 4, bytes.length), part.join());
  fs.closeSync(fd); fs.rmSync(dir, { recursive: true }); console.log(fs.existsSync(dir));
})();
