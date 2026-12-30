// A program puts its own function in the place of one of node:fs: which calls see it, with which arguments.
// node: 24.22.1
// stress-every: 40
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-replaced-'));
const file = path.join(dir, 'a');
fs.writeFileSync(file, 'abc');
fs.writeFileSync(path.join(dir, 'empty'), '');
const show = (v) => {
  if (Buffer.isBuffer(v)) return `Buffer(${v.length})`;
  if (typeof v === 'string') return JSON.stringify(v.replaceAll(dir, 'DIR').replaceAll('\\', '/'));
  if (v === null || typeof v !== 'object') return String(v);
  if (v instanceof Error) return `${v.name} ${v.code} ${v.message.replaceAll(dir, 'DIR').replaceAll('\\', '/')}`;
  return `{ ${Object.entries(v).map(([k, x]) => `${k}: ${show(x)}`).join(', ')} }`;
};
const calls = {
  'readFileSync': () => fs.readFileSync(file),
  'readFileSync latin1': () => fs.readFileSync(file, { encoding: 'latin1', flag: 'r+' }),
  'readFileSync utf8': () => fs.readFileSync(file, 'utf8'),
  'readFileSync empty': () => fs.readFileSync(path.join(dir, 'empty')),
  'readFileSync none': () => fs.readFileSync(path.join(dir, 'none')),
  'readFileSync fd': () => { const fd = open(file); try { return fs.readFileSync(fd); } finally { close(fd); } },
  'writeFileSync text': () => fs.writeFileSync(file, 'abcd'),
  'writeFileSync view': () => fs.writeFileSync(file, Buffer.from('abcde'), { mode: 0o600 }),
  'writeFileSync latin1': () => fs.writeFileSync(file, 'abcd', 'latin1'),
  'writeFileSync flush': () => fs.writeFileSync(file, Buffer.from('ab'), { flush: true }),
  'writeFileSync none': () => fs.writeFileSync(path.join(dir, 'none', 'a'), Buffer.from('ab')),
  'writeFileSync empty': () => fs.writeFileSync(file, Buffer.alloc(0)),
  'appendFileSync': () => fs.appendFileSync(file, 'x'),
  'appendFileSync view': () => fs.appendFileSync(file, Buffer.from('y'), { mode: '600', other: 1 }),
  'appendFileSync latin1': () => fs.appendFileSync(file, 'z', 'latin1'),
  'rmSync': () => { fs.mkdirSync(path.join(dir, 'd')); fs.rmSync(path.join(dir, 'd'), { recursive: true }); },
  'rmSync force': () => fs.rmSync(path.join(dir, 'none'), { force: true }),
  'rmSync all': () => fs.rmSync(path.join(dir, 'none'), { force: true, recursive: true }),
  'readdirSync': () => fs.readdirSync(dir, { withFileTypes: true }).length,
  'existsSync': () => fs.existsSync(file),
  'realpathSync': () => typeof fs.realpathSync(file),
};
const { openSync: open, closeSync: close } = fs;
const names = ['openSync', 'readSync', 'writeSync', 'closeSync', 'fsyncSync', 'writeFileSync', 'lstatSync', 'statSync', 'fstatSync', 'existsSync', 'mkdirSync'];
for (const name of names) {
  const own = fs[name];
  console.log(`== ${name}`);
  for (const [what, call] of Object.entries(calls)) {
    const log = [];
    fs[name] = function(...args) {
      // (the number of a file is another one in each program)
      const shown = args.map((v, i) => (i === 0 && typeof v === 'number' ? 'fd' : show(v)));
      log.push(`${this === fs} ${shown.join(', ')}`);
      return Reflect.apply(own, this, args);
    };
    let result;
    try { result = show(call()); } catch (err) { result = show(err); } finally { fs[name] = own; }
    if (log.length > 0) console.log(what, '=>', result, '|', log.join(' | '));
  }
}
// What the own function gives, and what it throws.
function put(name, f, run) {
  const own = fs[name];
  fs[name] = f;
  const closed = [];
  const { closeSync } = fs;
  if (name !== 'closeSync') fs.closeSync = (fd) => { closed.push(typeof fd); return Reflect.apply(closeSync, fs, [fd]); };
  try { console.log(name, show(run()), closed.join()); } catch (err) { console.log(name, show(err), closed.join()); } finally { fs[name] = own; if (name !== 'closeSync') fs.closeSync = closeSync; }
}
fs.writeFileSync(file, 'abc');
put('readSync', () => { throw new Error('mine'); }, () => fs.readFileSync(file));
put('readSync', () => 0, () => fs.readFileSync(file));
put('readSync', (fd, b, at) => { b[at] = 65; return 1; }, () => fs.readFileSync(file).toString());
put('openSync', () => 'x', () => fs.readFileSync(file));
put('openSync', null, () => fs.readFileSync(file));
put('openSync', () => 1e6, () => fs.readFileSync(file));
put('writeSync', () => { throw new Error('mine'); }, () => fs.writeFileSync(file, Buffer.from('ab')));
put('writeSync', () => 1, () => fs.writeFileSync(file, Buffer.from('ab')));
put('closeSync', () => { throw new Error('mine'); }, () => fs.writeFileSync(file, Buffer.from('ab')));
put('lstatSync', () => undefined, () => fs.rmSync(file));
put('lstatSync', () => ({ isDirectory: () => 1 }), () => fs.rmSync(file));
put('writeFileSync', () => 5, () => fs.appendFileSync(file, 'x'));
// The method that asks for the mode of a file.
{
  const stats = fs.statSync(dir);
  const proto = Object.getPrototypeOf(stats);
  const own = proto._checkModeProperty;
  proto._checkModeProperty = function(kind) { return `${this === stats} ${kind.toString(8)}`; };
  console.log(stats.isFile(), stats.isDirectory(), stats.isSymbolicLink());
  proto._checkModeProperty = own;
  console.log(stats.isFile(), stats.isDirectory());
  stats._checkModeProperty = () => 7;
  console.log(stats.isFile());
  delete stats._checkModeProperty;
  stats.mode = 0o100644;
  console.log(stats.isFile(), stats.isDirectory());
  stats.mode = { valueOf: () => 0o40000 };
  console.log(stats.isFile(), stats.isDirectory());
  delete stats.mode;
  console.log(stats.isFile(), stats.isDirectory());
  proto._checkModeProperty = 1;
  try { stats.isFile(); } catch (err) { console.log(err.name, err.message); }
  proto._checkModeProperty = own;
  const { isDirectory } = Object.getPrototypeOf(proto);
  Object.getPrototypeOf(proto).isDirectory = () => true;
  try { fs.rmSync(file); } catch (err) { console.log(show(err)); }
  Object.getPrototypeOf(proto).isDirectory = isDirectory;
}
// The answer of a program's own lstatSync decides only about the first error of rmSync: the path itself says what is
// there, and a folder never goes away without `recursive`.
{
  const { lstatSync } = fs;
  const there = path.join(dir, 'there');
  const answers = {
    'nothing': () => undefined,
    'a file': () => ({ isDirectory: () => false }),
    'a folder': () => ({ isDirectory: () => true }),
    'swapped': (p) => { const s = lstatSync(p); fs.unlinkSync(p); fs.mkdirSync(p); return s; },
  };
  for (const [name, answer] of Object.entries(answers)) {
    for (const folder of [false, true]) {
      for (const options of [undefined, { force: true }, { recursive: true }]) {
        if (folder) { if (name === 'swapped') continue; fs.mkdirSync(there); fs.writeFileSync(path.join(there, 'x'), ''); } else fs.writeFileSync(there, '');
        fs.lstatSync = answer;
        let result = 'gone';
        try { fs.rmSync(there, options); } catch (err) { result = `${Object.keys(err)} ${show(err)}`.replace('//?/', ''); } finally { fs.lstatSync = lstatSync; }
        console.log(name, folder, JSON.stringify(options), result, fs.existsSync(there));
        fs.rmSync(there, { recursive: true, force: true });
      }
    }
  }
  put('lstatSync', null, () => fs.rmSync(there));
}
// readdirSync asks for the option withFileTypes again after the call of the system.
{
  let count = 0;
  const options = { get withFileTypes() { if (++count > 1) throw new Error('mine'); return true; } };
  try { fs.readdirSync(path.join(dir, 'none'), options); } catch (err) { console.log(show(err), count); }
}
// BigInt(property) of an object that gives a number.
console.log(fs.statSync(dir, { bigint: true })._checkModeProperty({ valueOf: () => 0o40000 }));
// The warning of existsSync comes once.
{
  const { emitWarning } = process;
  process.emitWarning = (...args) => console.log('warning', ...args);
  console.log(fs.existsSync('a\0'), fs.existsSync(), fs.existsSync(1), fs.existsSync(null));
  process.emitWarning = emitWarning;
}
fs.rmSync(dir, { recursive: true });
