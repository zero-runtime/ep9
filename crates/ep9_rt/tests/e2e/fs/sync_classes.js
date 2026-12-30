// The classes Stats, BigIntStats and Dirent: members, values, subclasses, foreign receivers.
// node: 24.22.1
// stress-every: 60
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const util = require('node:util');
const vm = require('node:vm');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-classes-'));
const file = path.join(dir, 'a');
fs.writeFileSync(file, 'abc');
fs.utimesSync(file, 1.5, 1234567890.5);
const attempt = (name, f) => {
  let r;
  try { r = f(); } catch (err) { r = `${err.name} ${err.code} ${err.message}`; }
  console.log(name, r);
};
const shape = (o) => Reflect.ownKeys(o).map((k) => {
  const d = Reflect.getOwnPropertyDescriptor(o, k);
  const f = (v) => (typeof v === 'function' ? `${v.name}/${v.length}/${'prototype' in v}` : typeof v);
  const flags = `${d.writable ? 'w' : ''}${d.enumerable ? 'e' : ''}${d.configurable ? 'c' : ''}`;
  return `${String(k)}:${flags}:${d.get ? `${f(d.get)},${f(d.set)}` : f(d.value)}`;
}).join(' ');

const stats = fs.statSync(file);
const big = fs.statSync(file, { bigint: true });
const [entry] = fs.readdirSync(dir, { withFileTypes: true });
const { constructor: Stats } = Object.getPrototypeOf(stats);
const { constructor: BigIntStats } = Object.getPrototypeOf(big);
const { Dirent } = fs;
const StatsBase = Object.getPrototypeOf(Stats.prototype).constructor;
for (const [name, C] of Object.entries({ Stats, BigIntStats, Dirent, StatsBase })) {
  console.log(name, C.name, C.length, Object.getPrototypeOf(C) === Function.prototype, Object.getPrototypeOf(C.prototype) === StatsBase.prototype);
  console.log(shape(C.prototype));
  console.log(Reflect.ownKeys(C).filter((k) => !['arguments', 'caller'].includes(k)).join());
}
console.log(shape(stats));
console.log(shape(big));
console.log(shape(entry), Reflect.ownKeys(entry).map(String).join());
console.log(fs.Stats.prototype === Stats.prototype, stats instanceof fs.Stats, big instanceof fs.Stats, entry instanceof fs.Dirent);
console.log(Object.getOwnPropertyDescriptor(Stats.prototype, 'atime').get === Object.getOwnPropertyDescriptor(BigIntStats.prototype, 'atime').get);

// The dates come at the first read, and stay.
console.log(stats.atimeMs, stats.mtimeMs, stats.mtime, stats.atime, Reflect.ownKeys(stats).slice(14).join());
console.log(stats.mtime === stats.mtime, Reflect.ownKeys(stats).slice(14).join(), shape(stats).split(' ').at(-1));
console.log(big.mtimeMs, big.mtimeNs, big.mtime, typeof big.ino, Reflect.ownKeys(big).slice(18).join());
stats.ctime = 5;
console.log(stats.ctime, shape(stats).split(' ').at(-1));
stats.birthtimeMs = 1.5;
console.log(stats.birthtime.getTime());
for (const ms of [-1.5, -0.5, 0.49999999999999994, 2.5, NaN, Infinity, 8.64e15, 8.64e15 + 1, '12.6', 5n, null, undefined, {}]) {
  const s = new Stats();
  s.atimeMs = ms;
  attempt(`date of ${typeof ms} ${String(ms)}`, () => [s.atime.getTime(), Object.is(s.atime.getTime(), -0), s.atime instanceof Date].join());
}
attempt('date of a symbol', () => { const s = new Stats(); s.atimeMs = Symbol('a'); return s.atime; });
const { get, set } = Object.getOwnPropertyDescriptor(Stats.prototype, 'mtime');
attempt('get of a plain object', () => { const o = { mtimeMs: 7 }; return `${Reflect.apply(get, o, []).getTime()} ${Object.keys(o)}`; });
attempt('get of a number', () => Reflect.apply(get, 5, []));
attempt('get of undefined', () => Reflect.apply(get, undefined, []));
attempt('set of null', () => Reflect.apply(set, null, [1]));
attempt('get of a frozen object', () => Reflect.apply(get, Object.freeze({ mtimeMs: 1 }), []));
attempt('set gives', () => String(Reflect.apply(set, {}, [1])));

// Calls and constructions.
const list = Array.from({ length: 18 }, (_, i) => i);
attempt('new Stats', () => JSON.stringify(new Stats(...list)));
attempt('new Stats()', () => Object.entries(new Stats()).map(([k, v]) => `${k}=${v}`).join());
attempt('Stats()', () => Stats(1));
attempt('Stats.call', () => { const o = {}; Stats.call(o, 1, 2); return `${Object.keys(o).length} ${o.dev} ${o.mode}`; });
attempt('Stats.call of a frozen object', () => Stats.call(Object.freeze({}), 1));
attempt('new BigIntStats', () => Object.values(new BigIntStats(...list.map((v) => BigInt(v) * 10n ** 9n))).join());
attempt('new BigIntStats of a long number', () => new BigIntStats(...Array(14).fill(-(2n ** 200n))).atimeMs === -(2n ** 200n) / 1000000n);
attempt('new BigIntStats of numbers', () => new BigIntStats(...list));
attempt('new BigIntStats()', () => new BigIntStats());
attempt('new Dirent', () => JSON.stringify(new Dirent('a', 1, 'b')));
attempt('Dirent()', () => Dirent('a', 1, 'b'));
class Mine extends Stats { isFile() { return `mine ${super.isFile()}`; } }
attempt('class extends Stats', () => { const m = new Mine(0, 0o100000); return [m.isFile(), m.isDirectory(), m instanceof Stats, m.constructor.name].join(); });
class Entry extends Dirent { constructor() { super('x', 2, 'y'); this.more = 1; } }
attempt('class extends Dirent', () => { const e = new Entry(); return [e.isDirectory(), e.isFile(), Object.keys(e), e.name, e.parentPath].join(); });
attempt('Reflect.construct', () => Object.getPrototypeOf(Reflect.construct(Dirent, ['a', 1, 'b'], Array)) === Array.prototype);
attempt('Reflect.construct Stats', () => Object.getPrototypeOf(Reflect.construct(Stats, [], Map)) === Map.prototype);

// The methods.
const kinds = ['isDirectory', 'isFile', 'isBlockDevice', 'isCharacterDevice', 'isSymbolicLink', 'isFIFO', 'isSocket'];
for (const mode of [0o040000, 0o100644, 0o020000, 0o120000, 0, -1, 2 ** 40 + 0o100000, NaN, '32768', null, undefined])
  attempt(`mode ${mode}`, () => { const s = new Stats(0, mode); return kinds.map((k) => Number(s[k]())).join(''); });
for (const mode of [0o040000n, 0o100644n, 0n, -1n, 2n ** 70n + 0o100000n, 5])
  attempt(`mode ${mode}n`, () => { const s = Object.create(BigIntStats.prototype); s.mode = mode; return kinds.map((k) => Number(s[k]())).join(''); });
attempt('number stats with a BigInt', () => new Stats(0, 5n).isFile());
attempt('isFile of a plain object', () => Reflect.apply(StatsBase.prototype.isFile, {}, []));
attempt('isFile of undefined', () => { const { isFile } = StatsBase.prototype; return isFile(); });
attempt('new isFile', () => new StatsBase.prototype.isFile());
attempt('new _checkModeProperty', () => typeof new Stats.prototype._checkModeProperty(1));
attempt('_checkModeProperty', () => [32768, '32768', 32768.5, undefined].map((v) => stats._checkModeProperty(v)).join());
attempt('_checkModeProperty big', () => [32768, '32768', 32768n, true].map((v) => big._checkModeProperty(v)).join());
// (undefined is the number of a missing kind on Windows)
attempt('_checkModeProperty big null', () => big._checkModeProperty(null));
attempt('_checkModeProperty big half', () => big._checkModeProperty(1.5));
console.log(kinds.map((k) => [stats[k](), big[k](), entry[k]()].map(Number).join('')).join());
const symbol = Object.getOwnPropertySymbols(entry)[0];
console.log(symbol.toString(), entry[symbol], entry.name, entry.parentPath === dir);
entry[symbol] = 2;
console.log(entry.isDirectory(), entry.isFile());
attempt('isFile of another object', () => [Reflect.apply(Dirent.prototype.isFile, { [symbol]: 1 }, []), Reflect.apply(Dirent.prototype.isFile, {}, []), Reflect.apply(Dirent.prototype.isFile, 5, [])].join());
attempt('Dirent isFile of null', () => Reflect.apply(Dirent.prototype.isFile, null, []));
{
  const s = fs.statSync(file);
  s.other = 1;
  console.log(s.isFile(), delete s.dev, s.isFile(), Object.keys(s).length);
  Object.setPrototypeOf(s, { isFile: StatsBase.prototype.isFile, _checkModeProperty: (v) => v });
  console.log(s.isFile());
  const t = Object.freeze(fs.statSync(file));
  console.log(t.isFile(), Object.isFrozen(t));
}
// Text, copies.
console.log(util.inspect(new Stats(...list)));
console.log(util.inspect(new Dirent('a', 1, 'b')), util.inspect(Object.create(BigIntStats.prototype)));
console.log(JSON.stringify(entry).replace(JSON.stringify(dir), 'DIR'), Object.keys({ ...stats }).join());
console.log(Object.prototype.toString.call(stats), String(entry), typeof structuredClone(stats).isFile, structuredClone(stats).size);
console.log(vm.runInNewContext('(s) => [s.isFile(), s instanceof Object, s.size].join()')(stats));
fs.rmSync(dir, { recursive: true });
