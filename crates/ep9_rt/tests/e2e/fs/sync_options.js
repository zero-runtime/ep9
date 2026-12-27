// The order in which the sync functions of node:fs read their options, and what they read: a Proxy that logs.
// node: 24.22.1
// stress-every: 60
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-order-'));
const file = path.join(dir, 'a');
fs.writeFileSync(file, 'abc');
let log;
const watch = (target) => new Proxy(target, {
  get(t, k, r) { log.push(`get ${String(k)}`); return Reflect.get(t, k, r); },
  has(t, k) { log.push(`has ${String(k)}`); return Reflect.has(t, k); },
  ownKeys(t) { log.push('ownKeys'); return Reflect.ownKeys(t); },
  getOwnPropertyDescriptor(t, k) { log.push(`own ${String(k)}`); return Reflect.getOwnPropertyDescriptor(t, k); },
  getPrototypeOf(t) { log.push('proto'); return Reflect.getPrototypeOf(t); },
});
function show(name, options, run) {
  log = [];
  let result;
  try {
    result = run(watch(options));
    if (Buffer.isBuffer(result)) result = `Buffer ${result.toString('latin1')}`;
    if (result instanceof Object) result = Array.isArray(result) ? result.length : typeof result.size;
  } catch (err) {
    result = `${err.name} ${err.code} ${err.message.split('\n')[0].replaceAll(dir, 'DIR').replaceAll('\\', '/')}`;
  }
  console.log(name, JSON.stringify(options, (k, v) => typeof v === 'bigint' ? `${v}n` : v), '=>', result);
  console.log('   ', log.filter((l) => !l.includes('realpathCacheKey')).join(', '));
}

for (const o of [{}, { encoding: 'utf8' }, { encoding: 'utf-8' }, { encoding: 'hex' }, { encoding: 'no' }, { flag: 'r' }, { flag: 'no' },
                 { encoding: 'latin1', flag: 'r+' }, { encoding: 'buffer' }, { signal: 1 }, { signal: AbortSignal.abort() }])
  show('readFileSync', o, (p) => fs.readFileSync(file, p));
for (const o of [{}, { flag: 'w', mode: 0o600 }, { encoding: 'hex' }, { flush: 1 }, { flush: true }, { flag: 'no' }, { mode: 'x' }, { mode: '644' }]) {
  show('writeFileSync', o, (p) => fs.writeFileSync(file, 'abcd', p));
  show('writeFileSync view', o, (p) => fs.writeFileSync(file, Buffer.from('ab'), p));
  show('appendFileSync', o, (p) => fs.appendFileSync(file, 'cd', p));
}
for (const o of [{}, { bigint: true }, { bigint: 1 }, { throwIfNoEntry: false }, { throwIfNoEntry: 0 }]) {
  show('statSync', o, (p) => fs.statSync(file, p));
  show('lstatSync', o, (p) => fs.lstatSync(file, p));
  show('statSync none', o, (p) => fs.statSync(file + 'x', p));
  const fd = fs.openSync(file);
  show('fstatSync', o, (p) => fs.fstatSync(fd, p));
  fs.closeSync(fd);
}
for (const o of [{}, { withFileTypes: true }, { withFileTypes: 1 }, { recursive: true }, { recursive: null }, { recursive: 1 }, { encoding: 'hex' },
                 { encoding: 'buffer', withFileTypes: true }])
  show('readdirSync', o, (p) => fs.readdirSync(dir, p));
for (const o of [{}, { recursive: true }, { recursive: 1 }, { recursive: true, mode: '755' }, { mode: null }, { recursive: null }, { mode: 'z' }])
  show('mkdirSync', o, (p) => { const d = path.join(dir, 'd'); const r = fs.mkdirSync(d, p); fs.rmdirSync(d); return r && path.basename(r); });
for (const o of [{}, { force: true }, { force: 1 }, { recursive: true, force: true }, { recursive: true }, { recursive: 1 }, { maxRetries: -1 }, { retryDelay: 1.5 }, { retryDelay: 1, maxRetries: 2 }]) {
  show('rmSync none', o, (p) => fs.rmSync(path.join(dir, 'none'), p));
  show('rmSync folder', o, (p) => { fs.mkdirSync(path.join(dir, 'e'), { recursive: true }); return fs.rmSync(path.join(dir, 'e'), p); });
}
for (const o of [{}, { encoding: 'utf8' }, { encoding: 'hex' }, { encoding: 'buffer' }, { encoding: 'x' }]) {
  show('realpathSync', o, (p) => typeof fs.realpathSync(file, p));
  show('realpathSync.native', o, (p) => typeof fs.realpathSync.native(file, p));
}
{
  const fd = fs.openSync(file, 'w+');
  const b = Buffer.from('0123456789');
  for (const o of [{}, { offset: 1 }, { offset: 1, length: 2 }, { offset: 1, length: 2, position: 0 }, { position: 3n }, { position: null }, { offset: 'a' }, { length: 11 }, { length: -1 }, { length: 1.5 }, { position: 'a' }, { offset: 11 }, { length: null }, { offset: null }]) {
    show('writeSync', o, (p) => fs.writeSync(fd, b, p));
    show('readSync', o, (p) => fs.readSync(fd, Buffer.alloc(10), p));
  }
  fs.closeSync(fd);
}
// Getters, and what the prototype of the options gives.
{
  const o = Object.create({ get encoding() { console.log('encoding'); return 'latin1'; } });
  console.log(fs.readFileSync(file, o));
}
{
  // (an option of the default object of the function comes from Object.prototype, as in node)
  Object.prototype.encoding = 'hex';
  try { console.log(typeof fs.readFileSync(file), fs.readdirSync(dir)); } finally { delete Object.prototype.encoding; }
}
// A path of another kind: node asks `path === (path | 0)` first, and `fs.realpathSync` takes the text of each value.
{
  const paths = [Symbol('s'), 5n, 1.5, true, { valueOf() { console.log('valueOf'); return 1; } }];
  const runs = {
    readFileSync: (v) => fs.readFileSync(v), 'readFileSync utf8': (v) => fs.readFileSync(v, 'utf8'), writeFileSync: (v) => fs.writeFileSync(v, 'x'),
    'writeFileSync view': (v) => fs.writeFileSync(v, Buffer.from('x')), appendFileSync: (v) => fs.appendFileSync(v, 'x', {}),
    'writeFileSync null': (v) => fs.writeFileSync(v, null), 'appendFileSync null': (v) => fs.appendFileSync(v, null), realpathSync: (v) => fs.realpathSync(v),
  };
  for (const [name, run] of Object.entries(runs)) {
    for (const v of name === 'realpathSync' ? [...paths, Buffer.from('a'), new Uint8Array([97]), undefined] : paths) {
      try { console.log(name, run(v)); } catch (err) { console.log(name, err.name, err.code, err.message.replace(/'.*'/, "'..'")); }
    }
  }
}
fs.rmSync(dir, { recursive: true });
