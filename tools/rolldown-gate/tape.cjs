// A stand-in for the native part of Rolldown (a Node-API library), for an engine that has no Node-API.
//
//   record (node, with the real library)      replay (any engine, no library)
//   Rolldown's JS ─► this file ─► library     Rolldown's JS ─► this file ─► the tape
//                      │                                          │
//                      └─► the tape (JSON lines)                  └─► the same answers, in the same order
//
// Rolldown loads this file in place of its library: NAPI_RS_NATIVE_LIBRARY_PATH is its path.
//   GATE_TAPE    the file of the tape
//   GATE_NATIVE  the real library: record. Without it: replay
//   GATE_REPORT  (replay) a JSON file. At the start: { ended: false }. At exit: what did not go as on the tape
//
// The tape holds, in the order of time, what crosses the border between JS and the library:
//   J events, made by JS:       call (a function, a method, a getter, `new`), ret of a callback, done (the
//                               promise that a callback gave has settled)
//   N events, made by the library: ret of a call, settle (the promise that a call gave), cb (it calls JS)
// Replay: a J event takes the first event of the tape that is free and has the same target, name and
// arguments; if there is none, the program did something that node did not do. The calls of one object
// must also come in the order of the tape. An N event happens as soon as all J events that stand before it
// on the tape have happened. So the order of cause and effect is that of the recording, and the times of
// the machine play no part. Not seen: a call that comes before an answer that node waited for.
//
// Two things that are not on the border have a rule of their own:
//   - `write` of a bundler makes files: they are on the tape, and a replay writes them again
//   - the bundle of a TypeScript config has a random name (rolldown.config.<n>.<16 digits>.mjs): the tape
//     holds the word RANDOM, a replay puts the digits of its own run there
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { isProxy } = require('node:util').types;

const TAPE = process.env.GATE_TAPE;
const NATIVE = process.env.GATE_NATIVE;
const REPORT = process.env.GATE_REPORT;
const { ownKeys } = Reflect;
const isPlain = (v) => {
  const p = Object.getPrototypeOf(v);
  return p === null || p === Object.prototype;
};
const keyText = (k) => (typeof k === 'symbol' ? `@@${k.description.replace('Symbol.', '')}` : k);
const textKey = (t) => (t.startsWith('@@') ? Symbol[t.slice(2)] ?? Symbol.for(t.slice(2)) : t);

// Objects of the library, seen from JS: an instance of a class made here. `id` names it on the tape.
const ids = new WeakMap(); // object -> { id, cls, real? }
const classes = new Map(); // name -> class
let lastId = 0;
// An error that a function of JS threw to the library, which gives it back later: the same object.
const errorNumbers = new WeakMap(); // record: error -> number
const errorsOfJs = new Map(); // replay: number -> error
// A Proxy has no list of its names: the library reads it by a function.
const readers = new WeakMap(); // proxy -> function
const reader = (proxy) => readers.get(proxy) ?? readers.set(proxy, (key) => proxy[key]).get(proxy);

// ---- values on the tape ----

let digits = 'RANDOM';
const RANDOM_NAME = /(rolldown\.config\.\d+\.)([0-9a-f]{16})\b/g;
const toTape = (text) => (text.includes('rolldown.config.') ? text.replace(RANDOM_NAME, (_, head, own) => {
  digits = own;
  return `${head}RANDOM`;
}) : text);
const fromTape = (text) => (text.includes('.RANDOM') ? text.replace(/(rolldown\.config\.\d+\.)RANDOM\b/g, `$1${digits}`) : text);

// A value as JSON. A function is its place in `functions`, so that two runs give the same text.
function encode(v, functions, seen = new Set()) {
  switch (typeof v) {
    case 'string': return toTape(v);
    case 'boolean': return v;
    case 'undefined': return { u: 0 };
    case 'number': return Number.isFinite(v) && !Object.is(v, -0) ? v : { n: Object.is(v, -0) ? '-0' : String(v) };
    case 'bigint': return { i: String(v) };
    case 'symbol': return { s: v.description };
    case 'function': return ids.has(v) ? { o: ids.get(v).id } : { f: functions.push(v) - 1 };
  }
  if (v === null) return null;
  const known = ids.get(v);
  if (known) return { o: known.id, c: known.cls };
  if (isProxy(v)) return { x: functions.push(reader(v)) - 1 };
  if (errorNumbers.has(v)) return { j: errorNumbers.get(v) };
  if (seen.has(v)) return { cycle: 0 };
  seen.add(v);
  try {
    if (Array.isArray(v)) return { a: Array.from(v, (x) => encode(x, functions, seen)) };
    if (ArrayBuffer.isView(v)) {
      return { b: Buffer.from(v.buffer, v.byteOffset, v.byteLength).toString('base64'), t: v.constructor.name };
    }
    if (v instanceof RegExp) return { r: [v.source, v.flags] };
    if (v instanceof Date) return { d: v.getTime() };
    if (v instanceof Map) return { m: [...v].map((e) => encode(e, functions, seen)) };
    if (v instanceof Set) return { S: [...v].map((e) => encode(e, functions, seen)) };
    if (v instanceof Promise) return { p: 0 };
    if (v instanceof Error) {
      const own = {};
      for (const k of Object.keys(v)) if (k !== 'stack') own[k] = encode(v[k], functions, seen);
      return { e: [v.name, v.message, own] };
    }
    const o = {};
    for (const k of keysOf(v)) o[k] = encode(v[k], functions, seen);
    return { k: o };
  } finally {
    seen.delete(v);
  }
}

// The names that the library can read of an object of JS: also the accessors of its class.
function keysOf(v) {
  const names = Object.keys(v);
  for (let p = Object.getPrototypeOf(v); p !== null && p !== Object.prototype; p = Object.getPrototypeOf(p)) {
    for (const [k, d] of Object.entries(Object.getOwnPropertyDescriptors(p))) if (d.get) names.push(k);
  }
  return names;
}

function decode(v) {
  if (typeof v === 'string') return fromTape(v);
  if (v === null || typeof v !== 'object') return v;
  if ('u' in v) return undefined;
  if ('n' in v) return v.n === '-0' ? -0 : Number(v.n);
  if ('i' in v) return BigInt(v.i);
  if ('o' in v) return instance(v.o, v.c);
  if ('a' in v) return v.a.map(decode);
  if ('b' in v) {
    const bytes = Buffer.from(v.b, 'base64');
    if (v.t === 'Buffer') return bytes;
    const own = new Uint8Array(bytes);
    return v.t === 'Uint8Array' ? own : new globalThis[v.t](own.buffer);
  }
  if ('r' in v) return new RegExp(v.r[0], v.r[1]);
  if ('d' in v) return new Date(v.d);
  if ('m' in v) return new Map(v.m.map(decode));
  if ('S' in v) return new Set(v.S.map(decode));
  if ('j' in v) return errorsOfJs.get(v.j);
  if ('e' in v) {
    const [name, message, own] = v.e;
    const E = typeof globalThis[name] === 'function' ? globalThis[name] : Error;
    const e = new E(message);
    const hidden = (key, value) => Object.defineProperty(e, key, { value, writable: true, enumerable: false, configurable: true });
    if (e.name !== name) hidden('name', name);
    hidden('stack', `${name}: ${message}\n    at (the library)`);
    for (const k in own) e[k] = decode(own[k]);
    return e;
  }
  if ('k' in v) {
    const o = {};
    for (const k in v.k) o[k] = decode(v.k[k]);
    return o;
  }
  throw new Error(`tape: a value with no form: ${JSON.stringify(v).slice(0, 100)}`);
}

// ---- the classes ----

// What a class of the library has: [methods with their length], [getters], [setters], [static methods].
function shapeOf(real) {
  const shape = { methods: [], getters: [], setters: [], statics: [] };
  for (const k of ownKeys(real.prototype)) {
    if (k === 'constructor') continue;
    const d = Object.getOwnPropertyDescriptor(real.prototype, k);
    if (d.get) shape.getters.push(keyText(k));
    if (d.set) shape.setters.push(keyText(k));
    if (typeof d.value === 'function') shape.methods.push([keyText(k), d.value.length]);
  }
  for (const k of ownKeys(real)) {
    if (['length', 'name', 'prototype', 'arguments', 'caller'].includes(k)) continue;
    if (typeof real[k] === 'function') shape.statics.push([keyText(k), real[k].length]);
  }
  return shape;
}

const NO_CALL = Symbol('an instance that the library made');
function makeClass(name, shape) {
  const C = { [name]: class {
    constructor(...args) {
      if (args[0] === NO_CALL) ids.set(this, args[1]);
      else side.call(null, 'new', name, args, this);
    }
  } }[name];
  const method = (key, length, target) => {
    const f = { [key](...args) { return side.call(target ?? this, key, name, args); } }[key];
    return Object.defineProperty(f, 'length', { value: length, configurable: true });
  };
  for (const [k, length] of shape.methods) {
    Object.defineProperty(C.prototype, textKey(k), { value: method(k, length), writable: true, enumerable: true, configurable: true });
  }
  for (const k of new Set([...shape.getters, ...shape.setters])) {
    Object.defineProperty(C.prototype, textKey(k), {
      get: shape.getters.includes(k) ? function() { return side.call(this, `get ${k}`, name, []); } : undefined,
      set: shape.setters.includes(k) ? function(v) { side.call(this, `set ${k}`, name, [v]); } : undefined,
      enumerable: true, configurable: true,
    });
  }
  for (const [k, length] of shape.statics) {
    Object.defineProperty(C, textKey(k), { value: method(k, length, C), writable: true, enumerable: true, configurable: true });
  }
  ids.set(C, { id: `class ${name}`, cls: name });
  classes.set(name, C);
  return C;
}

// ---- record ----

// The files below `dir`, with the time of their last change.
function filesOf(dir) {
  if (!fs.existsSync(dir)) return new Map();
  return new Map(fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => e.isFile())
    .map((e) => path.join(e.parentPath, e.name)).filter((f) => !f.includes('node_modules'))
    .map((f) => [f, fs.statSync(f, { bigint: true }).mtimeNs]));
}

function recorder() {
  const file = fs.openSync(TAPE, 'w');
  const write = (e) => fs.writeSync(file, `${JSON.stringify(e)}\n`);
  const wrappers = new WeakMap(); // an object of the library -> its instance here
  const callbacks = new WeakMap(); // a function of JS -> [the function that the library gets, its number]
  let calls = 0;
  let callbackCount = 0;
  let functionCount = 0;
  let errorCount = 0;
  const open = []; // the calls of the library that run now

  // What the library gives to JS.
  function out(v) {
    if (v === null || (typeof v !== 'object' && typeof v !== 'function')) return v;
    if (Array.isArray(v)) return v.map(out);
    if (ArrayBuffer.isView(v) || v instanceof Error || v instanceof RegExp || v instanceof Date) return v;
    if (typeof v === 'function') throw new Error('tape: the library gives a function: not built');
    if (v instanceof Map) return new Map([...v].map(([a, b]) => [out(a), out(b)]));
    if (v instanceof Set) return new Set([...v].map(out));
    if (isPlain(v)) return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, out(x)]));
    let w = wrappers.get(v);
    if (!w) {
      const name = v.constructor.name;
      if (!classes.has(name)) {
        const shape = shapeOf(v.constructor);
        write({ t: 'class', name, shape });
        makeClass(name, shape);
      }
      w = new (classes.get(name))(NO_CALL, { id: ++lastId, cls: name, real: v });
      wrappers.set(v, w);
    }
    return w;
  }

  // What JS gives to the library.
  function into(v) {
    if (v === null || (typeof v !== 'object' && typeof v !== 'function')) return v;
    const known = ids.get(v);
    if (known) return known.real;
    if (typeof v === 'function') return callback(v)[0];
    if (isProxy(v)) {
      const read = callback(reader(v))[0];
      return new Proxy({}, { get: (_, key) => (typeof key === 'symbol' ? undefined : read(key)) });
    }
    if (Array.isArray(v)) return v.map(into);
    if (v instanceof Promise) return v.then(into);
    if (ArrayBuffer.isView(v) || v instanceof Error || v instanceof RegExp || v instanceof Date ||
      v instanceof Map || v instanceof Set) return v;
    return Object.fromEntries(keysOf(v).map((k) => [k, into(v[k])]));
  }

  const text = (v) => {
    const functions = [];
    const a = JSON.stringify(encode(v, functions));
    return { a, fs: functions.map((f) => callback(f)[1]) };
  };
  const thrown = (e) => {
    const t = { throws: true, ...text(e) };
    if (!(e instanceof Error)) return t;
    if (!errorNumbers.has(e)) errorNumbers.set(e, ++errorCount);
    return { ...t, j: errorNumbers.get(e) };
  };

  function callback(f) {
    let known = callbacks.get(f);
    if (known) return known;
    const number = ++functionCount;
    const g = (...args) => {
      const n = ++callbackCount;
      const given = args.map(out);
      write({ t: 'cb', n, f: number, a: encode(given, []), in: open.at(-1) });
      const outer = open.splice(0); // calls that the callback makes are not inside of the call of the library
      let r;
      try {
        r = f(...given);
      } catch (e) {
        write({ t: 'cbret', n, ...thrown(e) });
        throw e;
      } finally {
        open.push(...outer);
      }
      write({ t: 'cbret', n, ...text(r) });
      if (!(r instanceof Promise)) return into(r);
      return r.then((v) => {
        write({ t: 'cbdone', n, ...text(v) });
        return into(v);
      }, (e) => {
        write({ t: 'cbdone', n, ...thrown(e) });
        throw e;
      });
    };
    known = [g, number];
    callbacks.set(f, known);
    return known;
  }

  function call(target, name, cls, args, made) {
    const n = ++calls;
    const id = target === null ? 0 : ids.get(target).id;
    write({ t: 'call', n, o: id, m: name, c: cls, ...text(args) });
    if (name === 'mark') return write({ t: 'ret', n, a: { u: 0 } });
    const real = target === null ? undefined : ids.get(target).real;
    const given = args.map(into);
    // Where `write` of a bundler puts its files.
    const to = name === 'write' && args[0]?.outputOptions;
    const dir = to && path.resolve(args[0].inputOptions?.cwd ?? '.', to.dir ?? path.dirname(to.file ?? 'dist/x'));
    const before = dir && filesOf(dir);
    let r;
    open.push(n);
    try {
      if (made) r = new (natives[cls])(...given);
      else if (name.startsWith('get ')) r = real[textKey(name.slice(4))];
      else if (name.startsWith('set ')) real[textKey(name.slice(4))] = given[0];
      else r = (cls === undefined ? natives : real)[textKey(name)](...given);
    } catch (e) {
      open.pop();
      write({ t: 'ret', n, throws: true, a: encode(e, []) });
      throw e;
    }
    open.pop();
    if (made) {
      ids.set(made, { id: ++lastId, cls, real: r });
      wrappers.set(r, made);
      write({ t: 'ret', n, a: { o: lastId, c: cls } });
      return undefined;
    }
    if (r instanceof Promise) {
      write({ t: 'ret', n, a: { p: 0 } });
      return r.then((v) => {
        const w = out(v);
        const files = dir && [...filesOf(dir)].filter(([f, time]) => before.get(f) !== time)
          .map(([f]) => [toTape(f), toTape(fs.readFileSync(f, 'latin1'))]);
        write({ t: 'settle', n, files: files || undefined, a: encode(w, []) });
        return w;
      }, (e) => {
        write({ t: 'settle', n, throws: true, a: encode(e, []) });
        throw e;
      });
    }
    const w = out(r);
    write({ t: 'ret', n, a: encode(w, []) });
    return w;
  }

  const library = { exports: {} };
  process.dlopen(library, NATIVE);
  const natives = library.exports;
  const exports = {};
  for (const k of ownKeys(natives)) {
    const v = natives[k];
    if (typeof v === 'function' && /^[A-Z]/.test(k)) {
      const shape = shapeOf(v);
      write({ t: 'export', k, class: shape });
      exports[k] = makeClass(k, shape);
      ids.set(exports[k], { id: `class ${k}`, cls: k, real: v });
    } else if (typeof v === 'function') {
      write({ t: 'export', k, length: v.length });
      exports[k] = plainFunction(k, v.length);
    } else {
      write({ t: 'export', k, a: encode(v, []) });
      exports[k] = v;
    }
  }
  return { exports, call };
}

const plainFunction = (k, length) => Object.defineProperty(
  { [k](...args) { return side.call(null, k, undefined, args); } }[k], 'length', { value: length, configurable: true });

// ---- replay ----

let instances;
function instance(id, cls) {
  if (typeof id === 'string') return classes.get(cls);
  let v = instances.get(id);
  if (!v) {
    v = new (classes.get(cls))(NO_CALL, { id, cls });
    instances.set(id, v);
  }
  return v;
}

function player() {
  instances = new Map();
  const events = fs.readFileSync(TAPE, 'utf8').trimEnd().split('\n').map((l) => JSON.parse(l));
  const report = { ended: true, events: 0, differs: [], stalled: false };
  if (REPORT) fs.writeFileSync(REPORT, '{ "ended": false }\n');
  const exports = {};
  const free = new Map(); // 'target name arguments' -> the places of its calls on the tape, first one first
  const byName = new Map(); // 'target name' -> the same, to show what node gave
  const lastOf = new Map(); // object -> the place of its last call
  const results = new Map(); // n of a call -> { ret, settle }
  const returns = new Map(); // n of a callback -> { cbret, cbdone }
  const inside = new Map(); // n of a call -> the callbacks that it makes before it returns
  const later = []; // the places of the N events that happen by themselves
  const done = new Uint8Array(events.length);
  const functions = new Map(); // number on the tape -> function of this run
  const pending = new Map(); // n of a call that waits for its settle -> its { resolve, reject }
  const put = (map, k, v) => (map.get(k) ?? map.set(k, []).get(k)).push(v);

  events.forEach((e, i) => {
    e.i = i;
    if (e.t === 'export') {
      if (e.class) exports[e.k] = makeClass(e.k, e.class);
      else exports[e.k] = 'length' in e ? plainFunction(e.k, e.length) : decode(e.a);
    } else if (e.t === 'class') makeClass(e.name, e.shape);
    else if (e.t === 'call') {
      put(free, `${e.o} ${e.m} ${e.c} ${e.a}`, e);
      put(byName, `${e.o} ${e.m} ${e.c}`, e);
    } else if (e.t === 'ret') results.set(e.n, { ret: e });
    else if (e.t === 'settle') {
      results.get(e.n).settle = e;
      later.push(e);
    } else if (e.t === 'cb') {
      if (e.in === undefined) later.push(e);
      else put(inside, e.in, e);
    } else returns.set(e.n, { ...returns.get(e.n), [e.t]: e });
    // Only what JS does must have happened before an N event.
    if (!['call', 'cbret', 'cbdone'].includes(e.t)) done[i] = 1;
  });

  let front = 0; // all J events before this place have happened
  let next = 0; // the next N event of `later`
  let scheduled = false;
  let last = Date.now();
  const differs = (what) => {
    if (report.differs.length < 20) report.differs.push(what);
  };
  function happened(e, actual) {
    done[e.i] = 1;
    report.events++;
    e.fs?.forEach((number, i) => functions.set(number, actual[i]));
    last = Date.now();
    while (front < events.length && done[front]) front++;
    schedule();
  }
  function schedule() {
    if (scheduled || next >= later.length || later[next].i > front) return;
    scheduled = true;
    setImmediate(() => {
      scheduled = false;
      const e = later[next++];
      last = Date.now();
      if (e.t === 'cb') callBack(e);
      else settle(e);
      schedule();
    });
  }
  function settle(e) {
    const { resolve, reject } = pending.get(e.n);
    pending.delete(e.n);
    for (const [file, bytes] of e.files ?? []) {
      fs.mkdirSync(path.dirname(fromTape(file)), { recursive: true });
      fs.writeFileSync(fromTape(file), fromTape(bytes), 'latin1');
    }
    if (e.throws) reject(decode(e.a));
    else resolve(decode(e.a));
  }
  // An answer of JS: it must be the one of the recording.
  function answer(e, v, throws, what) {
    const actual = [];
    const a = JSON.stringify(encode(v, actual));
    if (e === undefined) return differs({ what, node: '(no answer yet)', here: a.slice(0, 2000) });
    if ('j' in e) {
      // An error that was thrown before is only its number on the tape.
      if (errorsOfJs.get(e.j) !== v && !e.a.startsWith('{"j"')) errorsOfJs.set(e.j, v);
      if (e.a.startsWith('{"j"') && errorsOfJs.get(e.j) === v) return happened(e, actual);
    }
    if (e.a !== a || !!e.throws !== throws) differs({ what, node: show(e), here: show({ a, throws }) });
    happened(e, actual);
  }
  function callBack(e) {
    const f = functions.get(e.f);
    const { cbret, cbdone } = returns.get(e.n) ?? {};
    const what = `the answer of callback ${e.n} (${f?.name})`;
    let r;
    try {
      r = f(...decode(e.a));
    } catch (error) {
      answer(cbret, error, true, what);
      return;
    }
    answer(cbret, r, false, what);
    if (r instanceof Promise) {
      r.then((v) => answer(cbdone, v, false, what), (error) => answer(cbdone, error, true, what));
    }
  }
  function call(target, name, cls, args, made) {
    const id = target === null ? 0 : ids.get(target).id;
    const actual = [];
    const a = JSON.stringify(encode(args, actual));
    const e = free.get(`${id} ${name} ${cls} ${a}`)?.shift();
    if (!e) {
      const same = byName.get(`${id} ${name} ${cls}`)?.find((x) => !done[x.i]);
      differs({ what: `the call ${cls ?? ''}.${name} (object ${id})`, node: same ? show(same) : '(no such call)', here: show({ a }) });
      throw new Error(`tape: node made no such call: ${cls ?? ''}.${name}(${a.slice(0, 200)})`);
    }
    if (e.i < (lastOf.get(id) ?? -1)) {
      differs({ what: `the order of the calls of object ${id}`, node: `${cls ?? ''}.${name}${a.slice(0, 300)} earlier`, here: show(events[lastOf.get(id)]) });
    }
    lastOf.set(id, Math.max(e.i, lastOf.get(id) ?? -1));
    happened(e, actual);
    for (const cb of inside.get(e.n) ?? []) callBack(cb);
    const { ret, settle: end } = results.get(e.n);
    if (ret.throws) throw decode(ret.a);
    if (made) {
      ids.set(made, { id: ret.a.o, cls });
      instances.set(ret.a.o, made);
      return undefined;
    }
    if (ret.a?.p !== 0) return decode(ret.a);
    return new Promise((resolve, reject) => {
      if (!end) return;
      pending.set(e.n, { resolve, reject });
      watch();
    });
  }
  // The library keeps a process alive while it works; and a run that waits for ever must end. With no promise
  // open the library does nothing: a program that stops early ends by itself, and the calls that it did not
  // make are in the report.
  let watcher;
  function watch() {
    watcher ??= setInterval(() => {
      if (pending.size === 0) {
        clearInterval(watcher);
        watcher = undefined;
      } else if (Date.now() - last > 30_000) {
        report.stalled = true;
        process.exit(3);
      }
    }, 50);
  }
  process.on('exit', () => {
    report.missing = events.filter((e, i) => !done[i]).slice(0, 20)
      .map((e) => (e.t === 'call' ? `call ${e.c ?? ''}.${e.m} ${e.a.slice(0, 200)}` : `${e.t} ${e.n}`));
    report.idle = Date.now() - last; // ms from the last event to the end of the program
    report.left = events.reduce((sum, e, i) => sum + (done[i] ? 0 : 1), 0);
    if (REPORT) fs.writeFileSync(REPORT, `${JSON.stringify(report, null, 1)}\n`);
  });
  return { exports, call };
}

const show = (e) => `${e.throws ? 'throws ' : ''}${e.a.slice(0, 2000)}`;

const side = NATIVE ? recorder() : player();
// A program that causes an event of the library in another way than by a call (it writes a watched file)
// says so: the event then comes after this place, also in a replay.
globalThis[Symbol.for('rolldown-gate.mark')] = (what) => { side.call(null, 'mark', undefined, [what]); };
module.exports = side.exports;
