// isFile() and its friends of stats and folder entries that a program changed.
// node: 24.22.1
// stress-every: 20
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const util = require('node:util');
const vm = require('node:vm');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-changed-'));
fs.mkdirSync(path.join(dir, 'd'));
const entry = () => fs.readdirSync(dir, { withFileTypes: true })[0];
const s = fs.statSync(dir);
const e = entry();
const t = Object.getOwnPropertySymbols(e)[0];
const out = console.log;
const all = (o) => ['isDirectory', 'isFile', 'isSymbolicLink', 'isFIFO', 'isSocket', 'isBlockDevice', 'isCharacterDevice'].map((k) => +o[k]()).join('');
const twice = (f) => { let r; for (let i = 0; i < 50; i++) r = f(); return r; };
out(twice(() => all(s)), twice(() => all(e)), Reflect.ownKeys(e).length, Reflect.ownKeys(s).length, Object.keys(s).length, JSON.stringify(e).length > 5);
e[t] = 1; out(twice(() => all(e))); e[t] = 2.5; out(twice(() => all(e))); e[t] = '2'; out(all(e)); e[t] = 2;
delete e.name; out(all(e)); e.name = 2; out(all(e)); const g = { ...e }; out(Reflect.ownKeys(g).length); try { out(all(g)); } catch (x) { out(x.message); }
Object.setPrototypeOf(g, fs.Dirent.prototype); out(all(g)); out(all(new fs.Dirent('a', 1, 'b'))); class D extends fs.Dirent { isFile() { return 'x'; } } out(new D('a', 2, 'b').isFile(), new D('a', 2, 'b').isDirectory());
const f = Object.freeze(entry()); out(all(f));
Object.defineProperty(f.constructor.prototype, 'zz', { value: 1, configurable: true }); out(all(f)); delete f.constructor.prototype.zz;
const q = entry(); Object.defineProperty(q, t, { get() { return 6; } }); out(all(q));
const old = fs.Stats.prototype._checkModeProperty; fs.Stats.prototype._checkModeProperty = () => 'mine'; out(twice(() => s.isFile()), s.isDirectory()); fs.Stats.prototype._checkModeProperty = old; out(twice(() => all(s)));
delete fs.Stats.prototype._checkModeProperty; try { s.isFile(); } catch (x) { out(x.message); } fs.Stats.prototype._checkModeProperty = old; out(all(s));
s._checkModeProperty = () => 7; out(s.isFile()); delete s._checkModeProperty; out(all(s)); s.mode = 0o100644; out(all(s)); s.mode = '33188'; out(all(s)); s.mtime; out(all(s));
const p = new Proxy(fs.statSync(dir), {}); out(all(p)); const c = Object.create(fs.statSync(dir)); out(all(c));
out(vm.runInNewContext('(s) => { let r; for (let i = 0; i < 50; i++) r = s.isDirectory(); return r; }')(fs.statSync(dir)));
out(util.inspect(entry()).replace(/'.*?'/g, "''")); const cl = structuredClone(fs.statSync(dir)); out(Object.keys(cl).length, typeof cl.isFile);
for (const x of [undefined, null, 1, 'a', {}, [], function () {}]) { try { out(fs.Dirent.prototype.isFile.call(x)); } catch (y) { out(y.message); } try { out(s.isFile.call(x)); } catch (y) { out(y.message); } }
out(typeof new s.isFile.constructor(), s.isFile.length, s.isFile.name === '', (() => { try { new s.isFile(); } catch (x) { return x.message; } })()); try { new e.isFile(); } catch (x) { out(x.message); }
out(all(fs.statSync(dir, { bigint: true })), Object.isExtensible(s), Object.isFrozen(f), Object.entries(f).length, Object.assign({}, s).mode);
fs.rmSync(dir, { recursive: true });
