'use strict';
// R4 micro-benchmark: the per-context cost of node:vm (ep9rt and node).
// Usage: <runtime> vmctx.cjs <mode> <N>
// Prints one JSON line: { runtime, mode, n, us_per_op, total_ms }.
// The same file runs on node and on ep9rt (CommonJS; process.hrtime.bigint only).
const vm = require('node:vm');

const mode = process.argv[2];
const N = Number(process.argv[3] || 100);

// A "test file" sized script: 20 small test-like functions that use built-ins of the
// context's realm (Array methods, Map, JSON, RegExp, classes, closures, template strings).
function midSource() {
  let s = 'var results = [];\n';
  s += 'function expectEq(a, b) { if (a !== b) throw new Error("expected " + b + " got " + a); }\n';
  s += 'var Box = class Box { constructor(v) { this.v = v; } map(f) { return new Box(f(this.v)); } get() { return this.v; } };\n';
  for (let i = 0; i < 20; i++) {
    s += `function t${i}() {\n`;
    s += `  let acc = ${i};\n`;
    s += `  for (let j = 0; j < 50; j++) acc = (acc * 31 + j) % 1000003;\n`;
    s += `  const arr = [1, 2, 3, ${i}].map((x) => x * 2).filter((x) => x > 1);\n`;
    s += `  const m = new Map([["a", ${i}], ["b", arr.length]]);\n`;
    s += `  const o = JSON.parse(JSON.stringify({ k: m.get("a"), list: arr }));\n`;
    s += `  expectEq(o.k, ${i});\n`;
    s += `  expectEq(/^t(\\d+)$/.exec("t${i}")[1], "${i}");\n`;
    s += `  expectEq(new Box(${i}).map((v) => v + 1).get(), ${i + 1});\n`;
    s += '  results.push(`${acc}:${o.list.join(",")}`);\n';
    s += '  return acc;\n';
    s += '}\n';
    s += `t${i}();\n`;
  }
  s += 'results.length;\n';
  return s;
}

const MID = midSource();

// A hot loop that uses the paths whose ep9 fast path checks a first-realm builtin
// (builtins::existing_function): for-of over an array and a string, spread, instanceof.
const HOT = `(function () {
  var arr = [1, 2, 3, 4, 5, 6, 7, 8];
  var s = 0;
  for (var i = 0; i < 5000; i++) {
    for (const x of arr) s += x;
    for (const c of "abcdefgh") s += c.length;
    s += [...arr].length;
    s += Math.max(...arr);
    if (arr instanceof Array) s++;
  }
  return s;
})()`;
// The same loop with no iterator protocol and no instanceof (a control).
const PLAIN = `(function () {
  var arr = [1, 2, 3, 4, 5, 6, 7, 8];
  var s = 0;
  for (var i = 0; i < 5000; i++) {
    for (var j = 0; j < arr.length; j++) s += arr[j];
    var str = "abcdefgh";
    for (var k = 0; k < str.length; k++) s += str[k].length;
    s += arr.slice().length;
    s += Math.max(arr[0], arr[1], arr[2], arr[3], arr[4], arr[5], arr[6], arr[7]);
    if (Array.isArray(arr)) s++;
  }
  return s;
})()`;
const SMALL = 'x = 1';

function now() {
  return process.hrtime.bigint();
}

// Each mode: a setup (not timed) and one op (timed N times after W warm-up ops).
function makeOp() {
  switch (mode) {
    case 'ctx': // a new context with an empty sandbox
      return () => vm.createContext({});
    case 'ctx_run': // a new context, then a tiny script compiled and run in it
      return () => {
        const c = vm.createContext({});
        return vm.runInContext(SMALL, c);
      };
    case 'run_same': { // one context; a tiny script compiled and run in it each time
      const c = vm.createContext({});
      return () => vm.runInContext(SMALL, c);
    }
    case 'script_same': { // one context, one Script; only the run
      const c = vm.createContext({});
      const s = new vm.Script(SMALL);
      return () => s.runInContext(c);
    }
    case 'this': // no new realm: a tiny script compiled and run in the main context
      return () => vm.runInThisContext(SMALL);
    case 'file_new': // a new context, then the mid script compiled and run in it
      return () => {
        const c = vm.createContext({});
        return vm.runInContext(MID, c);
      };
    case 'file_script_new': { // the mid script compiled once; a new context per run
      const s = new vm.Script(MID);
      return () => s.runInContext(vm.createContext({}));
    }
    case 'file_this': { // the mid script compiled once; run in the main context (no isolation)
      const s = new vm.Script(MID);
      return () => s.runInThisContext();
    }
    case 'compile_mid': { // compile only: the mid script with a unique last line (no cache hit)
      let i = 0;
      return () => {
        i++;
        return new vm.Script(`${MID}// ${i}\n`).constructor.name + ` bytes=${MID.length}`;
      };
    }
    case 'compile_run_mid': { // compile + run in the main realm, unique source (no cache hit)
      let i = 0;
      return () => {
        i++;
        return vm.runInThisContext(`${MID}// ${i}\n`);
      };
    }
    case 'xcall_this': { // 20000 calls of a main-realm function from main-realm code
      const XCALL = '(function () { var g = f; var s = 0; for (var i = 0; i < 20000; i++) s += g(i); return s; })()';
      globalThis.f = (x) => x & 1;
      const s = new vm.Script(XCALL);
      return () => s.runInThisContext();
    }
    case 'xcall_ctx': { // the same calls from context code: each call crosses realms
      const XCALL = '(function () { var g = f; var s = 0; for (var i = 0; i < 20000; i++) s += g(i); return s; })()';
      const c = vm.createContext({ f: (x) => x & 1 });
      const s = new vm.Script(XCALL);
      return () => s.runInContext(c);
    }
    case 'call_ctx': { // control: the same calls of a function of the context's own realm
      const c = vm.createContext({});
      vm.runInContext('var h = (x) => x & 1;', c);
      const s = new vm.Script('(function () { var g = h; var s = 0; for (var i = 0; i < 20000; i++) s += g(i); return s; })()');
      return () => s.runInContext(c);
    }
    case 'key_this': { // 20000 reads of a global data property in the main realm
      globalThis.K = 1;
      const s = new vm.Script('(function () { var s = 0; for (var i = 0; i < 20000; i++) s += K; return s; })()');
      return () => s.runInThisContext();
    }
    case 'key_ctx': { // the same reads of a sandbox key from context code
      const c = vm.createContext({ K: 1 });
      const s = new vm.Script('(function () { var s = 0; for (var i = 0; i < 20000; i++) s += K; return s; })()');
      return () => s.runInContext(c);
    }
    case 'own_ctx': { // control: the same reads of a global made by the context's own var
      const c = vm.createContext({});
      vm.runInContext('var L = 1;', c);
      const s = new vm.Script('(function () { var s = 0; for (var i = 0; i < 20000; i++) s += L; return s; })()');
      return () => s.runInContext(c);
    }
    case 'fwd_ctx': { // emulated L5 forwarder: a context-realm getter with a plain [[Get]] on S
      const c = vm.createContext({ S: { K: 1 } });
      const s = new vm.Script(`(function () {
  var S0 = S;
  Object.defineProperty(globalThis, 'K3', { get: function () { return S0.K; }, configurable: true });
  var s = 0; for (var i = 0; i < 20000; i++) s += K3; return s;
})()`);
      return () => s.runInContext(c);
    }
    case 'hot_this': { // the hot loop in the main (first) realm
      const s = new vm.Script(HOT);
      return () => s.runInThisContext();
    }
    case 'hot_ctx': { // the hot loop in a second realm (one context, made once)
      const c = vm.createContext({});
      const s = new vm.Script(HOT);
      return () => s.runInContext(c);
    }
    case 'plain_this': {
      const s = new vm.Script(PLAIN);
      return () => s.runInThisContext();
    }
    case 'plain_ctx': {
      const c = vm.createContext({});
      const s = new vm.Script(PLAIN);
      return () => s.runInContext(c);
    }
    case 'ctx_dont': // a bare context: no sandbox object (ep9: no Proxy, no forwarder maker)
      return () => vm.createContext(vm.constants.DONT_CONTEXTIFY);
    case 'census': { // not timed in a loop: objects and functions reachable from a new global
      const g = vm.runInContext('globalThis', vm.createContext({}));
      const seen = new Set();
      const todo = [g];
      let fns = 0;
      while (todo.length > 0) {
        const o = todo.pop();
        if (seen.has(o)) continue;
        seen.add(o);
        if (typeof o === 'function') fns++;
        const p = Object.getPrototypeOf(o);
        if (p !== null && !seen.has(p)) todo.push(p);
        for (const k of Reflect.ownKeys(o)) {
          let d;
          try { d = Object.getOwnPropertyDescriptor(o, k); } catch { continue; }
          if (d === undefined) continue;
          for (const v of [d.value, d.get, d.set]) {
            if (v !== null && (typeof v === 'object' || typeof v === 'function') && !seen.has(v)) todo.push(v);
          }
        }
      }
      return () => `objects=${seen.size} functions=${fns} globalKeys=${Reflect.ownKeys(g).length}`;
    }
    case 'ctx_lazy': // a new context, then a use of a lazy group (TypedArray in ep9)
      return () => {
        const c = vm.createContext({});
        return vm.runInContext('new Uint8Array(4).length', c);
      };
    default:
      throw new Error(`unknown mode ${mode}`);
  }
}

const op = makeOp();
const W = Math.min(10, N);
let check;
for (let i = 0; i < W; i++) check = op();
const t0 = now();
for (let i = 0; i < N; i++) check = op();
const t1 = now();
const totalNs = Number(t1 - t0);
const runtime = typeof process.versions.ep9 === 'string' ? `ep9rt ${process.versions.ep9}` : `node ${process.version}`;
console.log(JSON.stringify({
  runtime,
  mode,
  n: N,
  us_per_op: Math.round((totalNs / N / 1000) * 10) / 10,
  total_ms: Math.round(totalNs / 1e4) / 100,
  check: String(check),
}));
