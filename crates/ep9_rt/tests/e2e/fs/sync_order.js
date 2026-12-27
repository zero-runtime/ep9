// What a program sees of the order in which the sync functions of node:fs work: a getter of an option that goes to
// another folder, each read of `byteLength`, a setter on the prototypes of the results, and the functions of other
// modules that a program replaced.
// node: 24.22.1
// stress-every: 300
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const url = require('node:url');
const buffer = require('node:buffer');
const home = process.cwd();
const top = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-order-')));
const short = (text) => String(text).replaceAll(top, 'TOP').replaceAll('\\', '/');
let log = [];
const attempt = (run) => { try { return run(); } catch (err) { return `${err.name} ${err.code} ${short(err.message)}`; } };

// The first view of all: `byteLength` has only a setter there, or is a value, also one that is the getter itself.
{
  const fd = fs.openSync(path.join(top, 'first'), 'w');
  const view = Buffer.from('abc');
  const home = Object.getPrototypeOf(Uint8Array.prototype);
  const old = Object.getOwnPropertyDescriptor(home, 'byteLength');
  const { get } = old;
  for (const prototype of [Uint8Array.prototype, home]) {
    for (const how of [{ set() {} }, { value: undefined }, { value: get }, { value: 2 }, { get }, { get: () => 1 }]) {
      delete prototype.byteLength;
      Object.defineProperty(prototype, 'byteLength', { configurable: true, ...how });
      const results = [attempt(() => fs.writeSync(fd, view)), attempt(() => fs.writeSync(fd, new Uint8Array(3)))];
      delete prototype.byteLength;
      if (prototype === home) Object.defineProperty(home, 'byteLength', old);
      console.log(prototype === home, Object.keys(how).join(), typeof how.value, ...results, fs.writeSync(fd, view));
    }
  }
  fs.closeSync(fd);
}

// Writes of many lengths in turn, also one that fails: each writes its own bytes.
{
  const file = path.join(top, 'lengths');
  const fd = fs.openSync(file, 'w');
  const all = [];
  for (const [i, n] of [5, 3, 0, 20000, 2, 16384, 16385, 1, 300].entries()) {
    const view = Buffer.alloc(n, 97 + i);
    all.push(view);
    const results = [attempt(() => fs.writeSync(-1, view)), attempt(() => fs.writeSync(1e6, view)), fs.writeSync(fd, view)];
    console.log(n, ...results);
  }
  fs.closeSync(fd);
  console.log(fs.readFileSync(file).equals(Buffer.concat(all)));
}

// A relative path belongs to the folder in which the call of the system runs.
const [a, b] = [path.join(top, 'a'), path.join(top, 'b')];
function tree(dir) {
  return fs.readdirSync(dir, { recursive: true }).sort().map((name) => {
    const full = path.join(dir, name);
    return fs.statSync(full).isDirectory() ? `${short(name)}/` : `${short(name)}=${fs.readFileSync(full, 'latin1')}`;
  }).join(' ');
}
const moving = (name, value, more) => Object.defineProperty({ ...more }, name, { enumerable: true, get() { process.chdir(b); return value; } });
const text = (v) => short(Array.isArray(v) ? v.map((x) => x.name ?? x).sort() : typeof v === 'object' ? (v.size ?? v) : v);
const moves = {
  'rmSync force': () => fs.rmSync('x', moving('force', false)),
  'rmSync recursive': () => fs.rmSync('d', moving('recursive', true)),
  'rmSync file': () => fs.rmSync('x', moving('recursive', true, { force: true })),
  'writeFileSync flag': () => fs.writeFileSync('x', 'new', moving('flag', 'w')),
  'writeFileSync mode': () => fs.writeFileSync('x', 'new', moving('mode', 0o600)),
  'writeFileSync flush': () => fs.writeFileSync('x', 'new', moving('flush', false)),
  'writeFileSync encoding': () => fs.writeFileSync('x', 'new', moving('encoding', 'latin1')),
  'writeFileSync view': () => fs.writeFileSync('x', Buffer.from('new'), moving('mode', 0o600)),
  'writeFileSync view signal': () => fs.writeFileSync('x', Buffer.from('new'), moving('signal', undefined)),
  'appendFileSync flag': () => fs.appendFileSync('x', 'new', moving('flag', 'a')),
  'appendFileSync mode': () => fs.appendFileSync('x', Buffer.from('new'), moving('mode', 0o600)),
  'mkdirSync mode': () => fs.mkdirSync('n', moving('mode', 0o700)),
  'mkdirSync recursive': () => fs.mkdirSync('n/n', moving('recursive', true)) !== undefined,
  'readFileSync flag': () => fs.readFileSync('x', moving('flag', 'r', { encoding: 'utf8' })),
  'readFileSync encoding': () => fs.readFileSync('x', moving('encoding', 'latin1')),
  'readFileSync buffer': () => fs.readFileSync('x', moving('flag', 'r')).toString(),
  'readdirSync encoding': () => fs.readdirSync('d', moving('encoding', 'utf8')),
  'readdirSync types': () => fs.readdirSync('d', moving('withFileTypes', true)),
  'readdirSync all': () => fs.readdirSync('d', moving('encoding', 'utf8', { recursive: true })),
  'statSync bigint': () => fs.statSync('x', moving('bigint', true)),
  'statSync throwIfNoEntry': () => fs.statSync('x', moving('throwIfNoEntry', false)),
  'lstatSync bigint': () => fs.lstatSync('x', moving('bigint', false)),
  'realpathSync': () => fs.realpathSync('x', moving('encoding', 'utf8')),
  'realpathSync.native': () => fs.realpathSync.native('x', moving('encoding', 'utf8')),
};
for (const [name, run] of Object.entries(moves)) {
  for (const [dir, x] of [[a, 'a'], [b, 'bb']]) {
    fs.rmSync(dir, { recursive: true, force: true });
    fs.mkdirSync(path.join(dir, 'd'), { recursive: true });
    fs.writeFileSync(path.join(dir, 'x'), x);
    fs.writeFileSync(path.join(dir, 'd', x), '');
  }
  process.chdir(a);
  const result = text(attempt(run));
  process.chdir(home);
  console.log(`${name}: ${result} | ${tree(a)} | ${tree(b)}`);
}

// A getter of an option that puts another function in the place of the one that is called with the option.
{
  const file = path.join(top, 'getter');
  const { openSync, closeSync, readSync, writeSync } = fs;
  const { from } = Buffer;
  const late = (key, value, change) => ({ get [key]() { change(); return value; } });
  const put = (name) => () => { fs[name] = (...args) => { log.push(name); return Reflect.apply({ openSync, closeSync, readSync, writeSync }[name], fs, args); }; };
  const putFrom = () => { Buffer.from = (...args) => { log.push('from'); return Reflect.apply(from, Buffer, args); }; };
  for (const name of ['openSync', 'closeSync', 'readSync', 'writeSync']) {
    const runs = {
      'read, flag': () => fs.readFileSync(file, late('flag', 'r', put(name))).toString(),
      'read, encoding': () => fs.readFileSync(file, late('encoding', 'latin1', put(name))),
      'write, mode': () => fs.writeFileSync(file, Buffer.from('b'), late('mode', 0o600, put(name))),
      'write, flag': () => fs.writeFileSync(file, Buffer.from('b'), late('flag', 'w', put(name))),
      'write a text, encoding': () => fs.writeFileSync(file, 'b', late('encoding', 'latin1', put(name))),
      'append, mode': () => fs.appendFileSync(file, Buffer.from('b'), late('mode', 0o600, put(name))),
    };
    for (const [title, run] of Object.entries(runs)) {
      fs.writeFileSync(file, 'abc');
      log = [];
      const result = attempt(run);
      Object.assign(fs, { openSync, closeSync, readSync, writeSync });
      console.log(`${name} by a getter, ${title}: ${result} ${fs.readFileSync(file, 'utf8')} [${log.join()}]`);
    }
  }
  log = [];
  fs.writeFileSync(file, 'b', late('encoding', 'latin1', putFrom));
  Buffer.from = from;
  console.log(`from by a getter: ${fs.readFileSync(file, 'utf8')} [${log.join()}]`);
}

// Each read of `byteLength`: a class of the program, an own property, a getter on the prototypes of all.
const file = path.join(top, 'bytes');
const fd = fs.openSync(file, 'w+');
class View extends Uint8Array { get byteLength() { log.push('get'); return super.byteLength; } }
const counted = (view, value) => Object.defineProperty(view, 'byteLength', { configurable: true, get() { log.push('own'); return value; } });
const writes = {
  'writeSync': (v) => fs.writeSync(fd, v),
  'writeSync position': (v) => fs.writeSync(fd, v, undefined, undefined, 0),
  'writeSync null': (v) => fs.writeSync(fd, v, null),
  'writeSync offset': (v) => fs.writeSync(fd, v, 1),
  'writeSync length': (v) => fs.writeSync(fd, v, 1, 2),
  'writeSync options': (v) => fs.writeSync(fd, v, { offset: 1 }),
  'writeSync far': (v) => fs.writeSync(fd, v, 5),
  'writeSync long': (v) => fs.writeSync(fd, v, 0, 5),
  'readSync': (v) => fs.readSync(fd, v),
  'readSync all': (v) => fs.readSync(fd, v, 0, 4, 0),
  'readSync options': (v) => fs.readSync(fd, v, { offset: 1, position: 0 }),
  'readSync long': (v) => fs.readSync(fd, v, 0, 5, 0),
  'readSync nothing': (v) => fs.readSync(fd, v, 0, 0, 0),
  'writeFileSync': (v) => fs.writeFileSync(file, v),
  'writeFileSync flush': (v) => fs.writeFileSync(file, v, { flush: true }),
  'writeFileSync fd': (v) => fs.writeFileSync(fd, v),
  'appendFileSync': (v) => fs.appendFileSync(file, v),
  'appendFileSync flag': (v) => fs.appendFileSync(file, v, { flag: 'a' }),
};
const bytes = [65, 66, 67, 68];
const views = {
  'a Buffer': () => Buffer.from(bytes),
  'a Uint8Array': () => new Uint8Array(bytes),
  'an empty one': () => new Uint8Array(0),
  'a DataView': () => new DataView(new Uint8Array(bytes).buffer),
  'a Uint16Array': () => new Uint16Array(new Uint8Array(bytes).buffer),
  'a class': () => new View(bytes),
  'a class with nothing': () => new View(0),
  'an own getter': () => counted(Buffer.from(bytes), 4),
  'an own shorter one': () => counted(Buffer.from(bytes), 3),
  'an own zero': () => counted(new Uint8Array(bytes), 0),
  'an own text': () => counted(new Uint8Array(bytes), '2'),
  'a view with no buffer': () => { const v = new Uint8Array(bytes); structuredClone(v, { transfer: [v.buffer] }); return v; },
};
function each(title, only = Object.keys(views)) {
  return only.map((kind) => {
    const results = Object.entries(writes).map(([name, run]) => {
      fs.writeFileSync(file, '01234567');
      const view = views[kind]();
      log = [];
      const got = attempt(() => run(view));
      const reads = log.length > 0 ? ` ${log.length} ${log[0]}` : '';
      const result = String(got ?? fs.readFileSync(file, 'utf8')).replace(/\0+/, '..').replace(/^RangeError ERR_OUT_OF_RANGE The value of (".*") is out of range. It must be/, '$1');
      return `${name}=${result}${reads}`;
    });
    return `${title}${kind}: ${results.join('; ')}`;
  }).join('\n');
}
console.log(each(''));
const usual = ['a Uint8Array', 'a Buffer', 'a class', 'a Uint8Array', 'a Buffer'];
const { get } = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), 'byteLength');
for (const [name, proto] of Object.entries({ 'Buffer': Buffer.prototype, 'Uint8Array': Uint8Array.prototype, 'TypedArray': Object.getPrototypeOf(Uint8Array.prototype) })) {
  const before = Object.getOwnPropertyDescriptor(proto, 'byteLength');
  const put = (change) => Object.defineProperty(proto, 'byteLength', { configurable: true, enumerable: false, ...change });
  put({ get() { log.push(name); return Reflect.apply(get, this, []); } });
  const lines = [each(`${name}.prototype, `, usual)];
  put({ get() { log.push(name); return 1; } });
  lines.push(each(`${name}.prototype gives 1, `, usual));
  if (before) Object.defineProperty(proto, 'byteLength', before); else delete proto.byteLength;
  // (a write of the console asks for the length too)
  console.log(lines.join('\n'));
  console.log(each(`${name}.prototype again, `, usual));
}
{
  // The prototype of one view, then of a prototype.
  const view = Object.setPrototypeOf(new Uint8Array(bytes), { get byteLength() { log.push('mine'); return 2; } });
  const odd = Object.setPrototypeOf(new Uint8Array(bytes), null);
  const proxy = Object.setPrototypeOf(new Uint8Array(bytes), new Proxy(Uint8Array.prototype, { get(o, key, r) { log.push(String(key)); return Reflect.get(o, key, r); } }));
  for (const v of [view, odd, proxy]) { log = []; console.log(attempt(() => fs.writeSync(fd, v)), attempt(() => fs.readSync(fd, v, 0, 1, 0)), log.join()); }
}
fs.closeSync(fd);

// appendFileSync works with a copy of the options.
{
  const file = path.join(top, 'append');
  const { prototype } = Object;
  const append = (title, data, options, change = () => {}) => {
    fs.writeFileSync(file, '-');
    log = [];
    const undo = change();
    let result;
    try { result = attempt(() => fs.appendFileSync(file, data, options)); } finally { undo?.(); }
    console.log(`${title}: ${result ?? fs.readFileSync(file, 'utf8')} [${log.join()}]`);
  };
  const on = (key, how) => () => { Object.defineProperty(prototype, key, { configurable: true, ...how }); return () => delete prototype[key]; };
  const seen = (o) => new Proxy(o, { ownKeys(t) { log.push('ownKeys'); return Reflect.ownKeys(t); }, get(t, key) { log.push(`get ${String(key)}`); return t[key]; }, has(t, key) { log.push(`has ${String(key)}`); return key in t; } });
  for (let i = 0; i < 2; i++) {
    append('hex', '41', { encoding: 'hex' });
    append('the flag w', 'a', { flag: 'w' });
    append('no flag', 'a', { flag: '' });
    append('the flag 0', 'a', { flag: 0, mode: 0o600 });
    append('a bad flag', 'a', { flag: 'q' });
    append('a bad mode', 'a', { mode: '9' });
    append('a bad encoding', 'a', { encoding: 'q' });
    append('a bad flush', 'a', { flush: 1 });
    append('flush', 'a', { flush: true, other: 1 });
    append('a signal', 'a', { signal: seen({ aborted: true }) });
    append('a bad signal', 'a', { signal: 1 });
    append('no prototype', 'a', Object.assign(Object.create(null), { flag: 'w' }));
    append('inherited', 'a', Object.create({ flag: 'w' }));
    append('not enumerable', 'a', Object.defineProperty({}, 'flag', { value: 'w' }));
    append('a getter', 'a', { get flag() { log.push('flag'); return 'w'; } });
    append('a proxy', 'a', seen({ flag: 'w' }));
    append('__proto__', 'a', JSON.parse('{"__proto__":{"flag":"w"}}'));
    append('Object.prototype.flag', 'a', { mode: 0o600 }, on('flag', { value: 'w', enumerable: true }));
    append('Object.prototype.flag, hidden', 'a', { mode: 0o600 }, on('flag', { value: 'w' }));
    append('Object.prototype.flag, a setter', 'a', { flag: 'w' }, on('flag', { set(v) { log.push(v); } }));
    append('Object.prototype.other, a setter', 'a', { other: 'w' }, on('other', { set(v) { log.push(v); } }));
    append('Object.prototype.other', 'a', { flag: 'w' }, on('other', { enumerable: true, get() { log.push('other'); } }));
    append('no prototype, a setter', 'a', Object.assign(Object.create(null), { flag: 'w' }), on('flag', { set(v) { log.push(v); } }));
    const options = { encoding: 'hex' };
    append('changed by Buffer.from', '41', options, () => { const { from } = Buffer; Buffer.from = function(...args) { log.push('from'); options.mode = 'x'; return Reflect.apply(from, this, args); }; return () => { Buffer.from = from; }; });
    const twice = { mode: 0o600, flag: 'a' };
    append('changed by a setter', 'a', twice, on('mode', { set(v) { log.push(v); twice.flag = 'w'; } }));
  }
}

// The fields of a stat and of an entry are written one by one.
const folder = path.join(top, 'entries');
fs.mkdirSync(path.join(folder, 'in'), { recursive: true });
fs.writeFileSync(path.join(folder, 'x'), 'abc');
const made = {
  'statSync': () => fs.statSync(path.join(folder, 'x')),
  'fstatSync': () => { const n = fs.openSync(path.join(folder, 'x')); try { return fs.fstatSync(n); } finally { fs.closeSync(n); } },
  'bigint': () => fs.lstatSync(path.join(folder, 'x'), { bigint: true }),
  'entry': () => fs.readdirSync(folder, { withFileTypes: true }).find((e) => e.name !== 'in' && e.isFile()),
  'entry of all': () => fs.readdirSync(folder, { withFileTypes: true, recursive: true })[1],
};
const { Stats, Dirent } = fs;
const big = Object.getPrototypeOf(made.bigint());
const places = { 'Stats.prototype': [Stats.prototype, 'size'], 'the base': [Object.getPrototypeOf(Stats.prototype), 'nlink'], 'BigIntStats.prototype': [big, 'mtimeNs'], 'Dirent.prototype': [Dirent.prototype, 'parentPath'], 'Object.prototype': [Object.prototype, 'size'], 'Object.prototype name': [Object.prototype, 'name'] };
const all = {};
const look = (title) => {
  const lines = Object.entries(made).map(([name, run]) => {
    log = [];
    const v = attempt(run);
    if (typeof v !== 'object') return `${name}: ${v}`;
    const keys = Object.keys(v);
    all[name] ??= keys;
    const left = all[name].filter((key) => !keys.includes(key));
    const ordered = all[name].filter((key) => !left.includes(key)).join() === keys.join();
    const { prototype } = name.startsWith('entry') ? Dirent : name === 'bigint' ? { prototype: big } : Stats;
    return `${name}: ${keys.length}${left.length > 0 ? ` no ${left}` : ''} ${ordered} ${Object.getPrototypeOf(v) === prototype} [${log.map(short).join()}]`;
  });
  return `${title}: ${lines.join('; ')}`;
};
console.log(look('nothing'), all.statSync.join(), all.bigint.join());
for (const [name, [proto, key]] of Object.entries(places)) {
  const forms = {
    'setter': { configurable: true, set(v) { if (Object.hasOwn(this, 'dev') || Object.hasOwn(this, 'name') || Object.getPrototypeOf(this) === Dirent.prototype) log.push(typeof v === 'string' ? v : typeof v); } },
    'read only': { configurable: true, value: 1, writable: false },
    'a value': { configurable: true, value: 1, writable: true },
  };
  for (const [form, how] of Object.entries(forms)) {
    Object.defineProperty(proto, key, how);
    let line;
    try { line = look(`${name} ${form}`); } finally { delete proto[key]; }
    console.log(line);
  }
}
console.log(look('nothing again'));

// The functions of other modules are node's own.
{
  const { Buffer: own } = buffer;
  const { fileURLToPath } = url;
  const x = path.join(top, 'x');
  fs.writeFileSync(x, 'x');
  fs.writeFileSync(path.join(top, 'y'), 'y');
  buffer.Buffer = { from: () => 1, alloc: () => 2, allocUnsafe: () => 3, isEncoding: () => false };
  url.fileURLToPath = () => path.join(top, 'y');
  try {
    console.log(attempt(() => fs.readFileSync(x) instanceof own), attempt(() => fs.readFileSync(x, 'latin1')), attempt(() => fs.readdirSync(folder, 'buffer').every((v) => v instanceof own)));
    fs.appendFileSync(x, '41', 'hex');
    const there = url.pathToFileURL(x);
    console.log(fs.readFileSync(there, 'utf8'), fs.existsSync(there), fs.statSync(there).size, fs.realpathSync(there) === fs.realpathSync(x));
    fs.rmSync(there);
  } finally {
    buffer.Buffer = own;
    url.fileURLToPath = fileURLToPath;
  }
  console.log(fs.existsSync(x), fs.existsSync(path.join(top, 'y')));
}
fs.rmSync(top, { recursive: true });
