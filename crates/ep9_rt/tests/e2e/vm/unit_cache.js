// The unit cache (R32 rank 2, RT-VM-UNIT-CACHE): a source that repeats is compiled once and
// runs as before; a changed text, file name, offset or kind compiles again. vm scripts,
// compileFunction and CommonJS modules that require loads again.
const vm = require('node:vm');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

// One text, many runs: each run is a new run of the code (its own var, its own context).
const src = 'var n = (typeof n === "number" ? n : 0) + 1; [n, typeof s === "undefined" ? 0 : s].join()';
const runs = [];
for (let i = 0; i < 4; i++) runs.push(vm.runInNewContext(src), new vm.Script(src).runInNewContext({ s: i }));
print('new contexts', runs.join(' '));
const one = vm.createContext({});
for (let i = 0; i < 3; i++) runs.push(vm.runInContext(src, one));
print('one context', runs.slice(8).join(' '));

// The same text under other file names and line offsets: each stack names its own.
function frame(opts) {
  try {
    vm.runInThisContext('\nthrow new Error("at")', { displayErrors: false, ...opts });
  } catch (e) {
    return e.stack.split('\n')[1].trim();
  }
}
const frames = [];
for (const opts of [{ filename: 'a.js' }, { filename: 'b.js' }, { filename: 'a.js' }, { filename: 'a.js', lineOffset: 5 }, { filename: 'a.js', lineOffset: 5, columnOffset: 3 }, { filename: 'a.js' }]) {
  frames.push(frame(opts), frame(opts));
}
print('frames', frames.join(' '));

// A SyntaxError each time (an error is not kept).
for (let i = 0; i < 2; i++) {
  try {
    new vm.Script('let = ;', { filename: 'bad.js' });
  } catch (e) {
    print('syntax', e.name, e.stack.split('\n')[0]);
  }
}

// compileFunction: the same body with other params, and a body that closes the function early
// after the same body compiled as a good one.
const fns = [];
for (let i = 0; i < 2; i++) {
  fns.push(vm.compileFunction('return a + b', ['a', 'b'])(1, 2));
  fns.push(vm.compileFunction('return a + b', ['b', 'a'])(1, 2));
  fns.push(vm.compileFunction('return typeof a', [])());
}
print('compileFunction', fns.join());
for (let i = 0; i < 2; i++) {
  try {
    vm.compileFunction('}); globalThis.ran = 1; (function () {', []);
  } catch (e) {
    print('early close', e.name, typeof globalThis.ran);
  }
}
const ctx = vm.createContext({ base: 10 });
const inCtx = [];
for (let i = 0; i < 3; i++) inCtx.push(vm.compileFunction('return base + x', ['x'], { parsingContext: ctx })(i));
print('parsingContext', inCtx.join());

// CommonJS: require again after the cache entry is deleted; a changed file text runs the new
// text, the same text runs again.
const dir = path.join(os.tmpdir(), `ep9rt-unit-cache-${process.pid}`);
fs.mkdirSync(dir, { recursive: true });
// require.cache is keyed by the name that require.resolve gives: the deletes use it, not the
// path as written (the 2 forms can differ, as on Windows).
const file = path.join(fs.realpathSync(dir), 'm.cjs');
const got = [];
try {
  for (const text of ['module.exports = 1;', 'module.exports = 1;', 'module.exports = 2;', 'module.exports = 2;', 'module.exports = 1;']) {
    fs.writeFileSync(file, text);
    delete require.cache[require.resolve(file)];
    got.push(require(file));
  }
  fs.writeFileSync(file, 'let counter = 0; module.exports = () => ++counter;');
  for (let i = 0; i < 3; i++) {
    delete require.cache[require.resolve(file)];
    got.push(require(file)(), require(file)());
  }
} finally {
  fs.rmSync(dir, { recursive: true, force: true });
}
print('require again', got.join());
