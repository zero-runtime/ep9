// fs.Dir: opendir in its three forms, read, the iterator, close, recursive.
// node: 24.22.1
// stress-every: 12
'use strict';
const fs = require('fs'), P = fs.promises, path = require('path');
const { dir, p, pr, say, t } = require('./lib/kit')('fs dir');
const entry = (e) => e && [e.name, path.relative(dir, e.parentPath).replaceAll('\\', '/'), e.isFile(), e.isDirectory()].join(':');
(async () => {
  fs.mkdirSync(p('d', 's', 't'), { recursive: true }); fs.writeFileSync(p('d', 'f'), ''); fs.writeFileSync(p('d', 's', 'g'), '');
  { const d = fs.opendirSync(p('d')), out = []; let e; while ((e = d.readSync())) out.push(entry(e)); say(out.sort(), d.path, d.constructor.name, d instanceof fs.Dir); t('end', () => d.readSync()); t('close', () => d.closeSync()); t('close again', () => d.closeSync()); t('read closed', () => d.readSync()); await pr('read closed', () => d.read()); await pr('close closed', () => d.close()); }
  { const out = []; for await (const e of await P.opendir(p('d'), { recursive: true })) out.push(entry(e)); say(out.sort()); } { const out = [], d = fs.opendirSync(p('d'), { recursive: true }); let e; while ((e = d.readSync())) out.push(entry(e)); d.closeSync(); say(out.sort()); }
  { const out = []; for await (const e of fs.opendirSync(p('d'), { encoding: 'buffer', bufferSize: 1 })) out.push(Buffer.isBuffer(e.name)); say(out); } { const d = await P.opendir(p('d')); for await (const e of d) { say(typeof e.name); break; } await pr('closed by break', () => d.close()); }
  await pr('encoding', () => P.opendir(p('d'), 'xx')); await pr('none', () => P.opendir(p('zz'))); t('bufferSize', () => fs.opendirSync(p('d'), { bufferSize: 0 })); t('none', () => { try { fs.opendirSync(p('zz')); } catch (e) { return [e.code, e.syscall]; } });
  { const d = await P.opendir(p('d')); const all = [d.read(), d.read(), d.read()]; t('readSync beside', () => d.readSync()); say((await Promise.all(all)).map((x) => x && x.name).sort()); await d.close(); }
  await new Promise((r) => fs.opendir(p('d'), (e, d) => { say('opendir', e, d); d.read((e, x) => { say('read', e, typeof x.name); d.close((e) => { say('close', e); d.close((e) => { say('close', e); r(); }); }); }); })); t('new Dir', () => new fs.Dir()); { using d = fs.opendirSync(p('d')); say(d); } { await using d = await P.opendir(p('d')); say(d); }
})();
