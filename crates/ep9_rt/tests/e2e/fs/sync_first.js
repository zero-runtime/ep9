// A write, a cut or a removal comes after each step of node that can throw or run code of the program: what is on the
// disk after a call in which such a step throws, or changes the data, the path or the functions of `fs`.
// node: 24.22.1
// stress-every: 500
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const top = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-first-')));
const [a, b, d] = ['a', 'b', 'd'].map((name) => path.join(top, name));
const own = Object.fromEntries(['openSync', 'readSync', 'writeSync', 'closeSync', 'writeFileSync', 'lstatSync'].map((name) => [name, fs[name]]));
const { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } = fs;
let log = [];

const mine = () => { throw new Error('mine'); };
// (first of all: nothing has read a property of a text yet)
{
  mkdirSync(d);
  writeFileSync(a, 'old');
  Object.defineProperty(String.prototype, 'href', { configurable: true, get: mine });
  let result = 'written';
  try { writeFileSync(a, 'new'); } catch (err) { result = err.message; }
  delete String.prototype.href;
  console.log(`String.prototype.href throws, the second write: ${result} | a=${readFileSync(a, 'latin1')}`);
}

const tree = (dir) => readdirSync(dir, { withFileTypes: true }).map((e) => {
  const full = path.join(dir, e.name);
  return e.isDirectory() ? `${e.name}(${tree(full)})` : `${e.name}=${readFileSync(full, 'latin1')}`;
}).sort().join(' ');
// Runs each call on the same files; `change` is there only for the call, and gives the function that takes it back.
function each(title, calls, change = () => {}) {
  for (const [name, call] of Object.entries(calls)) {
    rmSync(top, { recursive: true });
    mkdirSync(d, { recursive: true });
    writeFileSync(a, 'old');
    writeFileSync(b, 'other');
    writeFileSync(path.join(d, 'x'), '');
    log = [];
    let result;
    const undo = change();
    try {
      result = call();
      if (Buffer.isBuffer(result)) result = result.toString('latin1');
      else if (typeof result === 'object') result = 'an object';
    } catch (err) {
      result = `${err?.name} ${err?.code ?? (err?.message === 'mine' ? 'mine' : '')}`;
    } finally {
      undo?.();
    }
    console.log(`${title}, ${name}: ${result} | ${tree(top)}${log.length > 0 ? ` [${log.join()}]` : ''}`);
  }
}
const hidden = (o, key, value) => Object.defineProperty(o, key, { value });
const put = (o, key, how) => () => {
  const before = Object.getOwnPropertyDescriptor(o, key);
  Object.defineProperty(o, key, { configurable: true, ...how });
  return () => { if (before) Object.defineProperty(o, key, before); else delete o[key]; };
};
// (its own ArrayBuffer: the program can transfer it)
const bytes = (text) => { const v = Buffer.alloc(text.length); v.write(text); return v; };
const detach = (v) => { structuredClone(v.buffer, { transfer: [v.buffer] }); };

// ---- options that a copy does not have ----

const odd = {
  'a hidden signal': () => hidden({ flag: 'w' }, 'signal', 1),
  'a hidden good signal': () => hidden({ flag: 'w' }, 'signal', new AbortController().signal),
  'a hidden encoding': () => hidden({ flag: 'w' }, 'encoding', 'q'),
  'a hidden flag': () => hidden({ signal: undefined }, 'flag', 'w'),
  'a hidden flush': () => hidden({ flag: 'w' }, 'flush', 1),
  'a hidden other': () => hidden({ flag: 'w' }, 'other', 1),
  'a getter that throws': () => ({ flag: 'w', get signal() { return mine(); } }),
  'a hidden getter': () => Object.defineProperty({ flag: 'w' }, 'signal', { get: mine }),
  'a signal above': () => Object.setPrototypeOf({ flag: 'w' }, { signal: 1 }),
  'many names': () => hidden({ flag: 'w', a: 1, b: 1, c: 1, d: 1, e: 1, f: 1 }, 'signal', 1),
};
for (const [name, options] of Object.entries(odd)) {
  each(name, {
    'append': () => fs.appendFileSync(a, 'new', options()),
    'append a view': () => fs.appendFileSync(a, Buffer.from('new'), options()),
    'write': () => fs.writeFileSync(a, 'new', options()),
    'write a view': () => fs.writeFileSync(a, Buffer.from('new'), options()),
  });
}
const more = {
  'append': () => fs.appendFileSync(a, 'new'),
  'append utf8': () => fs.appendFileSync(a, 'new', 'utf8'),
  'append {}': () => fs.appendFileSync(a, 'new', {}),
  'append w': () => fs.appendFileSync(a, 'new', { flag: 'w' }),
  'append a function': () => fs.appendFileSync(a, 'new', mine),
  'append a view': () => fs.appendFileSync(a, Buffer.from('new')),
  'write': () => fs.writeFileSync(a, 'new'),
  'write utf8': () => fs.writeFileSync(a, 'new', 'utf8'),
  'write {}': () => fs.writeFileSync(a, 'new', {}),
  'write a view': () => fs.writeFileSync(a, Buffer.from('new')),
  'read w+': () => fs.readFileSync(a, { flag: 'w+' }),
  'read w+ utf8': () => fs.readFileSync(a, { flag: 'w+', encoding: 'utf8' }),
};
{
  const { prototype } = Object;
  each('Object.prototype.signal', more, put(prototype, 'signal', { value: 1, enumerable: true }));
  each('nothing', more);
  each('Object.prototype.signal, hidden', more, put(prototype, 'signal', { value: 1 }));
  each('Object.prototype.flush', more, put(prototype, 'flush', { value: 1, enumerable: true }));
  each('a setter for each flag', more, put(prototype, 'flag', { set: mine }));
  each('a getter for each other', more, put(prototype, 'other', { get: mine, enumerable: true }));
}

// ---- a path that is asked for its number, or its parts ----

const change = {
  'throws': () => mine,
  'writes the data': (data) => () => { data.fill('z'); },
  'cuts the data': (data) => () => { detach(data); },
  'counts the data': (data) => () => { Object.defineProperty(data, 'byteLength', { get() { log.push('length'); return 2; } }); },
  'puts openSync': () => () => { fs.openSync = (...args) => { log.push('open'); return Reflect.apply(own.openSync, fs, args); }; },
  'puts readSync': () => () => { fs.readSync = mine; },
  'puts writeSync': () => () => { fs.writeSync = mine; },
  'puts closeSync': () => () => { fs.closeSync = (fd) => { log.push('close'); own.closeSync(fd); }; },
  'puts writeFileSync': () => () => { fs.writeFileSync = mine; },
  'puts Object.prototype.signal': () => () => { Object.prototype.signal = 1; },
  'throws for the mode': () => () => { Object.defineProperty(Object.prototype, 'mode', { configurable: true, get: mine }); },
};
const back = () => () => { Object.assign(fs, own); delete Object.prototype.signal; delete Object.prototype.mode; };
const url = (f) => {
  const u = pathToFileURL(a);
  const { pathname } = u;
  return Object.defineProperty(u, 'pathname', { get() { f(); return pathname; } });
};
const number = (f, value = NaN) => Object.defineProperty(bytes(a), Symbol.toPrimitive, { value() { f(); return value; } });
const href = (f) => Object.defineProperty(bytes(a), 'href', { get() { f(); } });
for (const [form, make] of Object.entries({ 'a URL': url, 'a Buffer': number, 'a Buffer with href': href })) {
  for (const [name, f] of Object.entries(change).slice(0, make === href ? 3 : undefined)) {
    const data = bytes('new');
    const late = () => { const data = bytes('new'); return [make(f(data)), data]; };
    each(`${form} ${name}`, {
      'write a view': () => fs.writeFileSync(...late()),
      'write latin1': () => fs.writeFileSync(make(f(data)), 'new', 'latin1'),
      'write a text': () => fs.writeFileSync(make(f(bytes('new'))), 'new'),
      'append w': () => fs.appendFileSync(...late(), { flag: 'w' }),
      'append a text': () => fs.appendFileSync(make(f(bytes('new'))), 'new'),
      'read': () => fs.readFileSync(make(f(bytes('new')))),
      'read w+': () => fs.readFileSync(make(f(bytes('new'))), { flag: 'w+' }),
      'read w+ utf8': () => fs.readFileSync(make(f(bytes('new'))), { flag: 'w+', encoding: 'utf8' }),
      'open w': () => fs.closeSync(fs.openSync(make(f(bytes('new'))), 'w')),
      'unlink': () => fs.unlinkSync(make(f(bytes('new')))),
      'rm': () => fs.rmSync(make(f(bytes('new')))),
    }, back);
  }
}
const files = (file) => ({
  'write': () => fs.writeFileSync(file(), 'new'),
  'write a view': () => fs.writeFileSync(file(), Buffer.from('new')),
  'append': () => fs.appendFileSync(file(), 'new'),
  'append w': () => fs.appendFileSync(file(), 'new', { flag: 'w' }),
  'read w+': () => fs.readFileSync(file(), { flag: 'w+' }),
  'open w': () => fs.closeSync(fs.openSync(file(), 'w')),
  'unlink': () => fs.unlinkSync(file()),
  'rm': () => fs.rmSync(file()),
  'mkdir': () => fs.mkdirSync(file(), { recursive: true }),
});
each('a Buffer that gives a BigInt', files(() => number(() => {}, 1n)));
each('a Buffer that gives a number', files(() => number(() => {}, 1)));
each('a Buffer that gives an object', files(() => number(() => {}, {})));
each('a Buffer with valueOf', files(() => Object.assign(bytes(a), { valueOf: mine })));
each('a Buffer with toString', files(() => Object.assign(bytes(a), { toString: mine })));
each('Buffer.prototype.toString', files(() => bytes(a)), put(Buffer.prototype, 'toString', { value: mine }));
each('a Uint8Array with join', files(() => new Uint8Array(bytes(a))), put(Object.getPrototypeOf(Uint8Array.prototype), 'join', { value: mine }));
each('a usual Buffer', files(() => bytes(a)));

// A text is asked for its `href` too.
for (const [name, proto] of Object.entries({ String: String.prototype, Object: Object.prototype })) {
  each(`${name}.prototype.href throws`, files(() => a), put(proto, 'href', { get: mine }));
  each('a usual text', files(() => a));
  // (which TypeError: a path of Windows is a URL with the scheme `c:`)
  const calls = Object.entries(files(() => a)).map(([call, f]) => [call, () => {
    try { return f(); } catch (err) { return `refused, ${err.name}`; }
  }]);
  each(`${name}.prototype.href and protocol`, Object.fromEntries(calls), () => {
    const undo = [put(proto, 'href', { value: 'x' })(), put(proto, 'protocol', { value: 'file:' })()];
    return () => undo.forEach((f) => f());
  });
}
each('String.prototype.href is a text', files(() => a), put(String.prototype, 'href', { value: 'x' }));

// The system gets the bytes that a Buffer has at the call, after the getters of the options.
{
  const last = (v, unit) => { v[v.length - 1] = unit; };
  const renames = { 'to b': (v) => last(v, 98), 'to a NUL': (v) => last(v, 0), 'to nothing': (v) => detach(v), 'and throws': (v) => { last(v, 98); mine(); } };
  for (const [name, rename] of Object.entries(renames)) {
    const late = (key, value) => { const v = bytes(a); return [v, { get [key]() { rename(v); return value; } }]; };
    const write = (key, value, data) => () => { const [v, options] = late(key, value); return fs.writeFileSync(v, data, options); };
    const call = (f, key, value) => () => { const [v, options] = late(key, value); return f(v, options); };
    each(`the path ${name}`, {
      'write, mode': write('mode', 0o600, 'new'),
      'write, flag': write('flag', 'w', 'new'),
      'write utf8, mode': () => { const [v, options] = late('mode', 0o600); return fs.writeFileSync(v, 'new', Object.defineProperty(options, 'encoding', { value: 'utf8' })); },
      'write a view, mode': write('mode', 0o600, Buffer.from('new')),
      'read, flag': call(fs.readFileSync, 'flag', 'w+'),
      'read utf8, flag': () => { const [v, options] = late('flag', 'w+'); return fs.readFileSync(v, Object.defineProperty(options, 'encoding', { value: 'utf8' })); },
      'rm, force': call(fs.rmSync, 'force', true),
      'stat': () => { const [v, options] = late('bigint', false); return fs.statSync(v, options).isDirectory() ? 'a folder' : 'a file'; },
      'readdir': () => { const [v, options] = late('encoding', 'latin1'); return fs.readdirSync(v, options).length; },
    });
  }
}

// ---- a getter that is the function itself ----

const steps = {
  'read': () => fs.readFileSync(a),
  'read latin1': () => fs.readFileSync(a, 'latin1'),
  'read w+': () => fs.readFileSync(a, { flag: 'w+' }),
  'write a view': () => fs.writeFileSync(a, Buffer.from('new')),
  'write latin1': () => fs.writeFileSync(a, 'new', 'latin1'),
  'write a text': () => fs.writeFileSync(a, 'new'),
  'append': () => fs.appendFileSync(a, 'new'),
  'append w': () => fs.appendFileSync(a, 'new', { flag: 'w' }),
  'append w, hidden': () => fs.appendFileSync(a, 'new', hidden({ flag: 'w' }, 'other', 1)),
  'rm': () => fs.rmSync(a),
  'rm force': () => fs.rmSync(a, { force: true }),
  'rm all': () => fs.rmSync(d, { force: true, recursive: true }),
};
for (const name of ['openSync', 'readSync', 'writeSync', 'closeSync', 'writeFileSync', 'lstatSync']) {
  each(`a getter for ${name}`, steps, put(fs, name, { enumerable: true, get: own[name] }));
}
const { prototype } = fs.Stats;
const base = Object.getPrototypeOf(prototype);
each('a getter for _checkModeProperty', steps, put(prototype, '_checkModeProperty', { get: prototype._checkModeProperty }));
each('a getter for isDirectory', steps, put(base, 'isDirectory', { get: base.isDirectory }));
{
  const stats = fs.statSync(top);
  const undo = put(prototype, '_checkModeProperty', { get: prototype._checkModeProperty })();
  for (const name of ['isFile', 'isDirectory']) { try { console.log(name, stats[name]()); } catch (err) { console.log(name, err.name, err.message); } }
  undo();
  console.log(stats.isFile(), stats.isDirectory());
}

// ---- the functions of Buffer ----

const texts = {
  'write null': () => fs.writeFileSync(a, 'new', { encoding: null }),
  'write mode': () => fs.writeFileSync(a, 'new', { mode: 0o600 }),
  'write latin1': () => fs.writeFileSync(a, 'new', 'latin1'),
  'write utf8': () => fs.writeFileSync(a, 'new', 'utf8'),
  'write { utf8 }': () => fs.writeFileSync(a, 'new', { encoding: 'utf8' }),
  'write a view': () => fs.writeFileSync(a, Buffer.from('new'), { encoding: 'utf8' }),
  'append w': () => fs.appendFileSync(a, 'new', { flag: 'w' }),
  'append utf8': () => fs.appendFileSync(a, 'new', 'utf8'),
  'append { utf8 }': () => fs.appendFileSync(a, 'new', { encoding: 'utf8' }),
  'write': () => fs.writeFileSync(a, 'new'),
  'append': () => fs.appendFileSync(a, 'new'),
  'append to a number': () => {
    const fd = fs.openSync(a, 'a');
    try { fs.appendFileSync(fd, 'new'); } finally { fs.closeSync(fd); }
  },
};
each('Buffer.from throws', texts, put(Buffer, 'from', { value: mine }));
each('Buffer.from is a getter', texts, put(Buffer, 'from', { get: mine }));
each('a usual Buffer class', texts);

// ---- the encoding of writeSync ----

{
  const encodings = {
    'a String': () => new String('hex'),
    'that throws': () => ({ length: 3, toString: mine }),
    'of 5 that throws': () => ({ length: 5, toString: mine }),
    'of 10 that throws': () => ({ length: 10, toString: mine }),
    'of a half': () => ({ length: 3.5, toString: mine }),
    'a length that throws': () => ({ get length() { return mine(); } }),
    'hex': () => ({ length: 3, toString: () => 'HEX' }),
    'hex of 4': () => ({ length: 4, toString: () => 'hex' }),
    'a list': () => ['h', 'e', 'x'],
    'a number': () => 3,
    'a symbol': () => Symbol('hex'),
    'null': () => null,
    'the text hex': () => 'hex',
    'the text q': () => 'q',
  };
  for (const [name, encoding] of Object.entries(encodings)) {
    const write = (text) => () => {
      const fd = fs.openSync(a, 'w');
      try { return fs.writeSync(fd, text, 0, encoding()); } finally { fs.closeSync(fd); }
    };
    each(`an encoding: ${name}`, { 'abc': write('abc'), '6162': write('6162') });
  }
}

// ---- removals ----

each('rm', {
  'a hidden recursive': () => fs.rmSync(d, hidden({}, 'recursive', true)),
  'recursive above': () => fs.rmSync(d, Object.create({ recursive: true })),
  'recursive throws': () => fs.rmSync(a, { get recursive() { return mine(); } }),
  'maxRetries throws': () => fs.rmSync(a, { force: true, get maxRetries() { return mine(); } }),
  'force is a text': () => fs.rmSync(a, { force: 'x', recursive: true }),
  'retryDelay is too much': () => fs.rmSync(a, { recursive: true, force: true, retryDelay: 2 ** 31 }),
  'a list': () => fs.rmSync(a, []),
  'null': () => fs.rmSync(a, null),
});
// (the copy of the options that rmdir checks has only what they list: without `recursive` a folder stays)
process.noDeprecation = true;
const folders = {
  'recursive': { recursive: true },
  'a hidden recursive': hidden({}, 'recursive', true),
  'recursive above': Object.create({ recursive: true }),
  'recursive is a number': { recursive: 1 },
  'force': { recursive: true, force: 1 },
};
const rmdir = Object.fromEntries(Object.entries(folders).map(([name, options]) => [name, () => fs.rmdirSync(d, options)]));
each('rmdir', rmdir);
each('rmdir, fs.lstatSync throws', rmdir, put(fs, 'lstatSync', { value: mine, writable: true }));
each('rmdir, fs.lstatSync says a file', rmdir, put(fs, 'lstatSync', { value: () => ({ isDirectory: () => false }), writable: true }));
each('rmdir, fs.lstatSync says a folder', {
  'recursive': () => fs.rmdirSync(a, { recursive: true }),
  'a hidden recursive': () => fs.rmdirSync(a, hidden({}, 'recursive', true)),
}, put(fs, 'lstatSync', { value: () => ({ isDirectory: () => true }), writable: true }));
for (const name of ['openSync', 'ftruncateSync', 'closeSync']) {
  each(`truncate, fs.${name} throws`, { '1': () => fs.truncateSync(a, 1), 'nothing': () => fs.truncateSync(a), 'a text': () => fs.truncateSync(a, '1') }, put(fs, name, { value: mine, writable: true }));
}
(async () => {
  for (const [name, options] of Object.entries(folders)) {
    mkdirSync(path.join(d, 'y'), { recursive: true });
    await new Promise((done) => {
      fs.rmdir(d, options, (err) => { console.log(`rmdir with a callback, ${name}: ${err?.code} | ${tree(top)}`); done(); });
    }).catch((err) => console.log(`rmdir with a callback, ${name}: ${err.code} | ${tree(top)}`));
  }
  rmSync(top, { recursive: true });
})();
