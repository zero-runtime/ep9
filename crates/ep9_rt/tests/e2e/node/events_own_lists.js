// stress-every: 64
// Lists that a program puts into `_events`: a copy of one has the steps of node's `arrayClone` (elements 0 to 5 by
// hand, else `slice`), with its error for a length that no Array has, its holes and its class. Then the emitters that
// call a listener while `events.once` and `events.on` still add the others.
'use strict';

const EventEmitter = require('events');
const f = function f() {};
const g = function g() {};

function say(name, run) {
  let r;
  try {
    r = run();
  } catch (e) {
    r = `${e.name} ${e.code ?? ''} ${e.message.split('\n')[0]}`;
  }
  console.log(`${name}: ${r}`);
}

function withList(list) {
  const e = new EventEmitter();
  e.on('a', f);
  e._events.a = list;
  return e;
}
const names = (list) => `${list.constructor.name}(${list.length}) ` +
  Array.from({ length: Math.min(list.length, 24) }, (_, i) => (i in list ? list[i]?.name ?? String(list[i]) : '-')).join();

// Lengths of an object that is no Array.
for (const length of [2 ** 53 - 1, 2 ** 32, Infinity, 7, 3, 1, 0, -5, NaN, 2.5, '3', undefined]) {
  const list = { length, 0: f, 1: g, 2: f };
  for (const member of ['listeners', 'rawListeners']) {
    say(`${member} ${length}`, () => names(withList(list)[member]('a')));
  }
}

// Holes: a short copy fills them, a long one keeps them.
for (const n of [3, 6, 7, 20]) {
  const list = new Array(n).fill(f);
  delete list[1];
  say(`holes of ${n}`, () => names(withList(list).rawListeners('a')));
}

// A list that takes no store, and one with holes, a getter, a far element: `off` moves the elements as node.
{
  const shown = (list) => Array.from(list, (l) => l?.name).join();
  say('off in the middle, frozen', () => { const l = Object.freeze([f, g, f]); return withList(l).off('a', g); });
  say('off, no pop', () => { const l = Object.seal([f, g, f]); try { withList(l).off('a', g); } finally { console.log(shown(l)); } });
  say('off, getter', () => {
    const l = [f, g, f, f];
    Object.defineProperty(l, 1, { get() { return g; } });
    return withList(l).off('a', g);
  });
  say('off, setter', () => {
    const l = [f, g, f, f];
    const log = [];
    Object.defineProperty(l, 1, { get() { return g; }, set(v) { log.push(v.name); } });
    withList(l).off('a', g);
    return `${shown(l)} ${log}`;
  });
  say('off, far', () => {
    const l = [f, g];
    l[5000] = f;
    l.fill(f, 2);
    l.length = 4;
    l[100000] = f;
    l.length = 4;
    withList(l).off('a', g);
    return `${l.length} ${shown(l)}`;
  });
}

// The class of a long list.
class Own extends Array {}
class Bare extends Array {
  static get [Symbol.species]() { return Array; }
}
for (const n of [2, 6, 7, 20]) {
  say(`class of ${n}`, () => names(withList(Own.from({ length: n }, () => f)).rawListeners('a')));
  say(`species of ${n}`, () => names(withList(Bare.from({ length: n }, () => f)).listeners('a')));
}

// `off` and `removeAllListeners` count down from `length - 1`, whatever a program has there.
for (const length of [3, 1, 2.5, 0.5, 1.5, -1, NaN, Infinity, 3n, 1n, '3', null, undefined]) {
  for (const steps of ['off', 'removeAllListeners']) {
    const log = [];
    const list = {
      length, 0: f, 1: g, 2: f, 0.5: g, 1.5: f,
      pop() { log.push('pop'); }, shift() { log.push('shift'); },
    };
    const e = withList(list);
    e.on('removeListener', () => {});
    if (steps === 'removeAllListeners') e.removeListener = (n, l) => { if (log.push(l?.name) > 4) throw new Error('no end'); };
    say(`${steps} ${typeof length} ${length}`, () => {
      steps === 'off' ? e.off('a', f) : e.removeAllListeners('a');
      return `${log.slice(0, 5).join()} ${[0, 0.5, 1, 1.5, 2].map((i) => list[i]?.name).join()} ${e._events.a === list}`;
    });
  }
}
for (const n of [1.5, 2.5]) {
  const log = [];
  const list = new Proxy({ length: n, 0: f, 1: f, 0.5: g, 1.5: f, pop() {} }, {
    get(t, k, r) { log.push(`get ${String(k)}`); return Reflect.get(t, k, r); },
    set(t, k, v, r) { log.push(`set ${String(k)}`); return Reflect.set(t, k, v, r); },
  });
  withList(list).off('a', g);
  console.log(`traps of off, ${n}: ${log.join()}`);
}

// The traps of a list that is a proxy.
for (const n of [0, 1, 2, 7]) {
  const log = [];
  const list = new Proxy(new Array(n).fill(f), {
    get(t, k, r) { log.push(`get ${String(k)}`); return Reflect.get(t, k, r); },
    has(t, k) { log.push(`has ${String(k)}`); return Reflect.has(t, k); },
  });
  withList(list).rawListeners('a');
  console.log(`traps of ${n}: ${log.join()}`);
}

// Array.prototype.slice of the program is not the one of the module.
{
  const old = Array.prototype.slice;
  Array.prototype.slice = () => { throw new Error('replaced'); };
  say('replaced slice', () => names(withList(new Array(9).fill(f)).listeners('a')));
  Array.prototype.slice = old;
}

// Long lists: the wrappers of `once`, removal at each end and in the middle.
{
  const e = new EventEmitter().setMaxListeners(0);
  const all = Array.from({ length: 300 }, (_, i) => Object.defineProperty(() => 0, 'name', { value: `n${i}` }));
  for (const [i, one] of all.entries()) e[i % 3 ? 'on' : 'once']('a', one);
  for (const i of [150, 0, 299, 1, 298, 151, 149]) e.off('a', all[i]);
  const left = e.listeners('a');
  console.log(left.length, left.every((l) => all.includes(l)), names(left), left.at(-1).name);
  console.log(left[147].name, left[146].name, e.listenerCount('a', all[3]), e.listenerCount('a', all[0]));
  for (let i = 0; i < 60; i++) e.on(`e${i}`, f);
  e.off('e30', f);
  console.log(e.eventNames().length, e.eventNames().slice(29, 33).join());
  for (let i = 60; i < 400; i++) e.on(i % 2 ? `e${i}` : i, f);
  e.off('e301', f);
  e.on(EventEmitter.errorMonitor, f);
  const all400 = e.eventNames();
  console.log(all400.length, all400.slice(0, 3).join(), all400.slice(318, 322).join(), String(all400.at(-1)));
  // (the last key goes, a key stays with no listener, a key is not enumerable, a program replaced the iterator)
  delete e._events[EventEmitter.errorMonitor];
  const count = (what) => console.log(what, e.eventNames().length, e.eventNames().slice(-2).join());
  count('numbers and texts');
  for (const k of Object.keys(e._events)) if (!Number.isNaN(+k)) delete e._events[k];
  count('texts');
  e._events.e20 = undefined;
  count('one with no listener');
  Object.defineProperty(e._events, 'e21', { enumerable: false });
  count('one not enumerable');
  const next = Object.getPrototypeOf([][Symbol.iterator]());
  const old = next.next;
  next.next = function() { const r = old.call(this); return r.value === 'e399' ? { done: true } : r; };
  const short = e.eventNames();
  next.next = old;
  console.log('next of the program', short.length, short.includes('e399'));
  Object.defineProperty(e._events, 'boom', { configurable: true, enumerable: true, get() { throw new Error('boom'); } });
  next.return = function() { console.log('return of the program', this === undefined, Object.prototype.toString.call(this)); return {}; };
  say('a getter that throws', () => e.eventNames());
  delete next.return;
  delete e._events.boom;
  Object.defineProperty(e._events, 'e77', { enumerable: true, configurable: true, get() { this.e79 = undefined; return f; } });
  console.log(e.eventNames().length, e.eventNames().includes('e79'), e.eventNames().includes('e77'));
}

// NaN is not NaN.
f.listener = NaN;
say('count of NaN', () => new EventEmitter().on('a', f).listenerCount('a', NaN));
say('count of NaN in a list', () => new EventEmitter().on('a', f).on('a', f).listenerCount('a', NaN));
delete f.listener;

// What `emit` applies and is no function.
for (const v of [null, 5, 'text', {}]) say(`emit ${typeof v}`, () => withList([v, f]).emit('a'));

// `this.emit(errorMonitor, ...args)`: the iterator is the one of the program.
{
  const old = Array.prototype[Symbol.iterator];
  const e = new EventEmitter();
  const seen = [];
  e.on(EventEmitter.errorMonitor, (...args) => { seen.push(args.length, args[0]); });
  e.on('error', () => {});
  Array.prototype[Symbol.iterator] = function* () { yield 'mine'; yield* old.call(this); };
  e.emit('error', 'first');
  Array.prototype[Symbol.iterator] = old;
  console.log('monitor', seen.join());
}

// EventEmitter.prototype is no object.
{
  const proto = EventEmitter.prototype;
  EventEmitter.prototype = null;
  say('prototype null', () => Object.getPrototypeOf(new EventEmitter()) === Object.prototype);
  EventEmitter.prototype = proto;
  say('prototype back', () => new EventEmitter() instanceof EventEmitter);
}

// Huge non-Array length (>= 2^64): `off` and `spliceOne` keep IEEE-754 f64 indices without overflowing u64.
{
  const log = [];
  const list = new Proxy({}, {
    get(t, k) {
      log.push(`get ${String(k)}`);
      if (k === 'length') return 1e20;
      if (k === '100000000000000000000') return f;
      if (k === 'pop') return () => { log.push('pop()'); };
      return undefined;
    },
    set(t, k) { log.push(`set ${String(k)}`); return true; },
  });
  withList(list).off('a', f);
  console.log(`off 1e20 const: ${log.join()}`);
}
{
  const log = [];
  let lenCalls = 0;
  let sets = 0;
  const list = new Proxy({}, {
    get(t, k) {
      log.push(`get ${String(k)}`);
      if (k === 'length') return ++lenCalls === 1 ? 1e20 : 2e20;
      if (k === '100000000000000000000') return f;
      return undefined;
    },
    set(t, k) {
      log.push(`set ${String(k)}`);
      if (++sets >= 3) throw new Error('stop');
      return true;
    },
  });
  say('off 1e20 grow', () => withList(list).off('a', f));
  console.log(`off 1e20 grow log: ${log.join()}`);
}

// `emit('error', v)` uses ordinary `instanceof Error` when `Error[Symbol.hasInstance]` is missing or null.
for (const [label, setup, teardown] of [
  [
    'hasInstance undefined',
    () => Object.defineProperty(Error, Symbol.hasInstance, { value: undefined, configurable: true }),
    () => delete Error[Symbol.hasInstance],
  ],
  [
    'hasInstance null',
    () => Object.defineProperty(Error, Symbol.hasInstance, { value: null, configurable: true }),
    () => delete Error[Symbol.hasInstance],
  ],
  [
    'Error proto null',
    () => Object.setPrototypeOf(Error, null),
    () => Object.setPrototypeOf(Error, Function.prototype),
  ],
  [
    'hasInstance custom',
    () => Object.defineProperty(Error, Symbol.hasInstance, { value: () => true, configurable: true }),
    () => delete Error[Symbol.hasInstance],
  ],
  [
    'hasInstance 123',
    () => Object.defineProperty(Error, Symbol.hasInstance, { value: 123, configurable: true }),
    () => delete Error[Symbol.hasInstance],
  ],
]) {
  setup();
  try {
    for (const [kindName, arg] of [['Error', new Error('boom')], ['string', 'plain']]) {
      let out;
      try {
        new EventEmitter().emit('error', arg);
        out = 'no throw';
      } catch (e) {
        if (typeof e === 'object' && e !== null) {
          out = e.name === 'TypeError' ? e.name : `${e.name} ${e.code ?? ''} ${e.message}`;
        } else {
          out = `val:${e}`;
        }
      }
      console.log(`${label} (${kindName}): ${out}`);
    }
  } finally {
    teardown();
  }
}

// An emitter that calls a listener at once.
const kind = (v) => (typeof v === 'function' ? `function ${v.name}` : String(v));
const signalOf = (log) => ({
  aborted: false,
  addEventListener: (n, l, o) => log.push(`add ${n} ${kind(l)} ${o?.once}`),
  removeEventListener: (n, l) => log.push(`remove ${n} ${kind(l)}`),
});
(async () => {
  {
    const log = [];
    const at = new EventEmitter();
    at.once = (n, l) => { log.push(`once ${n} ${kind(l)}`); if (n === 'x') l('now'); return at; };
    const r = await EventEmitter.once(at, 'x', { signal: Object.setPrototypeOf(signalOf(log), AbortSignal.prototype) })
      .catch((e) => `${e.name} ${e.code}`);
    console.log(r, log.join('; '));
  }
  for (const name of ['error', 'c']) {
    const at = new EventEmitter();
    at.on('newListener', (n, l) => { if (n === name) l(new Error('now')); });
    say(`on, ${name} at once`, () => typeof EventEmitter.on(at, 'x', { close: ['c'] }).next);
  }
})();
