// fs.createReadStream and fs.createWriteStream: the events and their order, ranges, errors, the classes.
// node: 24.22.1
// stress-every: 60
'use strict';
const fs = require('fs'), { Readable } = require('stream');
const { p, say, t } = require('./lib/kit')('fs streams');
const events = (s, ...names) => new Promise((r) => { for (const n of names) s.on(n, (...a) => { say('  event', n, ...a.map((x) => (typeof x === 'number' ? 'number' : x))); if (n === 'close') r(); }); });
(async () => {
  fs.writeFileSync(p('l'), 'one\ntwo\r\nthree\n\nfive');
  { const s = fs.createReadStream(p('l'), { highWaterMark: 6 }); say(s.path === p('l'), s.pending, s.fd, s.flags, s.mode, s.bytesRead, s.start, s.end); let n = 0; s.on('data', () => { n++; }); await events(s, 'open', 'ready', 'end', 'close'); say(n, s.bytesRead, s.pending); }
  { const s = fs.createReadStream(p('zz')); await events(s, 'open', 'error', 'close'); }
  { const s = fs.createWriteStream(p('w'), { flags: 'wx', encoding: 'latin1' }); say(s.pending, s.bytesWritten); for (let i = 0; i < 5; i++) s.write('\u00e9' + i); s.end(); await events(s, 'open', 'ready', 'finish', 'close'); say(s.bytesWritten, fs.readFileSync(p('w')).length); }
  { const s = fs.createWriteStream(p('w'), { flags: 'r+', start: 2 }); s.end('__'); await events(s, 'finish', 'close'); say(JSON.stringify(fs.readFileSync(p('w'), 'latin1'))); } { const s = fs.createWriteStream(p('w'), { flags: 'wx' }); await events(s, 'error', 'close'); }
  { const s = fs.createWriteStream(p('zz', 'x')); s.write('a', (e) => say('the callback of write', e)); await events(s, 'error', 'close'); }
  for (const [k, f] of Object.entries({ start: () => fs.createReadStream(p('l'), { start: '1' }), 'end before start': () => fs.createReadStream(p('l'), { start: 5, end: 2 }), end: () => fs.createReadStream(p('l'), { end: -1 }), 'no path': () => fs.createReadStream(), 'write start': () => fs.createWriteStream(p('x'), { start: -1 }), fs: () => fs.createReadStream(p('l'), { fs: {} }), 'options 7': () => fs.createReadStream(p('l'), 7), encoding: () => fs.createReadStream(p('l'), { encoding: 'zz' }) })) t(k, f);
  { const s = fs.createReadStream(p('l')); s.close((e) => say('closed', e)); await events(s, 'close'); } { const ac = new AbortController(), s = fs.createReadStream(p('l'), { signal: ac.signal }); ac.abort(); await events(s, 'error', 'close'); }
  { const big = Buffer.alloc(300000, 'ab'); fs.writeFileSync(p('big'), big); const sizes = []; for await (const x of fs.createReadStream(p('big'))) sizes.push(x.length); say(sizes); await new Promise((r) => fs.createReadStream(p('big')).pipe(fs.createWriteStream(p('big2'))).on('close', r)); say(fs.readFileSync(p('big2')).equals(big)); }
  { const fd = fs.openSync(p('l')), s = fs.createReadStream(null, { fd, autoClose: false, encoding: 'utf8', start: 4, end: 7 }); let v = ''; for await (const x of s) v += x; say(JSON.stringify(v), s.fd === fd); fs.closeSync(fd); }
  { const s = new fs.ReadStream(p('l')); say(s instanceof fs.ReadStream, s instanceof Readable, fs.ReadStream === fs.FileReadStream, fs.ReadStream.name, fs.ReadStream.length, fs.WriteStream.length); s.destroy(); await events(s, 'close'); }
  { class Mine extends fs.ReadStream { get mine() { return true; } } const old = fs.ReadStream; fs.ReadStream = Mine; const s = fs.createReadStream(p('l')); say(s.mine, s instanceof old); fs.ReadStream = old; s.destroy(); await events(s, 'close'); }
  t('windowsHandle', () => fs.createReadStream(null, { windowsHandle: 1n, fd: 2 }));
  // The classes: one value for each name, before and after their first use; the ways to make one.
  { const { ReadStream, WriteStream, Dir } = fs; say(ReadStream === fs.ReadStream, Object.getPrototypeOf(ReadStream) === Readable, Object.getPrototypeOf(ReadStream.prototype) === Readable.prototype, typeof WriteStream.prototype.write, Dir.name, Dir.length, ReadStream.prototype.constructor === ReadStream, 'prototype' in ReadStream, Object.keys(ReadStream)); t('Dir()', () => { try { Dir(); } catch (e) { return e.name; } }); }
  { function Old(...a) { fs.ReadStream.apply(this, a); } Old.prototype = Object.create(fs.ReadStream.prototype); Object.setPrototypeOf(Old, fs.ReadStream); const s = new Old(p('l')); let n = 0; s.on('data', (b) => { n += b.length; }); await events(s, 'close'); say(n, s instanceof Old, s instanceof fs.ReadStream); }
  { const s = fs.createReadStream(p('l')); say(s.constructor === fs.ReadStream, s.constructor.name); s.destroy(); await events(s, 'close'); }
  { const s = new fs.createReadStream(p('l'), { end: 2 }), w = new fs.createWriteStream(p('w')); say(s instanceof fs.ReadStream, w instanceof fs.WriteStream, typeof fs.createReadStream.prototype); let v = ''; for await (const x of s) v += x; say(v); w.end(); await events(w, 'close'); }
  { const calls = [], own = { open: (...a) => { calls.push('open'); fs.open(...a); }, read: (...a) => { calls.push('read'); fs.read(...a); }, close: (...a) => { calls.push('close'); fs.close(...a); } }; for await (const _ of fs.createReadStream(p('l'), { fs: own })); say(calls); }
})();
