// FileHandle of node:fs/promises, its streams and lines.
// node: 24.22.1
// stress-every: 30
'use strict';
const fs = require('fs'), P = fs.promises;
const { p, pr, say } = require('./lib/kit')('fs handle');
const id = process.platform === 'win32' ? 0 : -1;
(async () => {
  fs.writeFileSync(p('a'), 'hello world\nline two\r\nthree');
  const h = await P.open(p('a'), 'r+'); say(h.constructor.name, typeof h.fd, Object.getOwnPropertyNames(Object.getPrototypeOf(h)).sort().join());
  await pr('read', async () => { const r = await h.read(Buffer.alloc(5), 0, 5, 0); return [r.bytesRead, r.buffer, Object.keys(r).join()]; }); await pr('read all', async () => { const r = await h.read(); return [r.bytesRead, r.buffer.length]; }); await pr('read options', async () => { const r = await h.read({ buffer: Buffer.alloc(3), position: 1 }); return [r.bytesRead, r.buffer]; }); await pr('read offset', () => h.read(Buffer.alloc(3), 9)); await pr('read empty', () => h.read(Buffer.alloc(0)));
  await pr('readv', async () => { const r = await h.readv([Buffer.alloc(2), Buffer.alloc(2)], 0); return [r.bytesRead, r.buffers]; }); await pr('write', async () => { const r = await h.write('XY', 0); return [r.bytesWritten, r.buffer]; }); await pr('write Buffer', async () => { const r = await h.write(Buffer.from('abcd'), 1, 2, 2); return [r.bytesWritten, Object.keys(r).join()]; }); await pr('writev', async () => { const r = await h.writev([Buffer.from('q'), Buffer.from('r')], 4); return [r.bytesWritten, r.buffers.length]; });
  await pr('readFile', () => h.readFile('utf8')); await pr('stat', async () => (await h.stat()).size); await pr('stat bigint', async () => (await h.stat({ bigint: true })).size); await pr('truncate', () => h.truncate(4)); await pr('chmod', () => h.chmod(0o600)); await pr('chown', () => h.chown(id, id)); await pr('utimes', () => h.utimes(1, 2)); await pr('sync', () => h.sync()); await pr('datasync', () => h.datasync()); await pr('writeFile', () => h.writeFile('zz')); await pr('appendFile', () => h.appendFile('++'));
  say(JSON.stringify(fs.readFileSync(p('a'), 'latin1'))); h.on('close', () => say('the event close')); await pr('close', () => h.close()); await pr('close again', () => h.close()); await pr('read closed', () => h.read(Buffer.alloc(1))); say(h.fd);
  await pr('open flag', () => P.open(p('a'), 'zz')); await pr('open none', () => P.open(p('zz'))); { await using g = await P.open(p('a')); say(typeof g.fd); }
  fs.writeFileSync(p('l'), 'one\ntwo\r\nthree\n\nfive');
  { const g = await P.open(p('l')), out = []; for await (const x of g.readLines()) out.push(x); say(JSON.stringify(out), g.fd); }
  { const g = await P.open(p('l')), s = g.createReadStream({ encoding: 'utf8', start: 2, end: 8 }); let v = ''; for await (const c of s) v += c; say(JSON.stringify(v), g.fd); }
  { const g = await P.open(p('o'), 'w'), s = g.createWriteStream(); s.write('a'); s.end('b'); await new Promise((r) => s.on('finish', () => say('finish')).on('close', r)); say(fs.readFileSync(p('o'), 'utf8'), g.fd); }
  { const g = await P.open(p('l')); say(await P.readFile(g, 'utf8') === fs.readFileSync(p('l'), 'utf8')); await g.close(); } { const g = await P.open(p('o'), 'a'); await P.writeFile(g, 'W'); await P.appendFile(g, 'A'); await g.close(); say(fs.readFileSync(p('o'), 'utf8')); }
  { const ac = new AbortController(); ac.abort(); await pr('aborted', () => P.readFile(p('l'), { signal: ac.signal })); const g = await P.open(p('l')); await pr('aborted', () => g.readFile({ signal: ac.signal })); await g.close(); }
})();
