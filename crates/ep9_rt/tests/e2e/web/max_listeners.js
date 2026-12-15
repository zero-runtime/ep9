// stderr: MaxListenersExceededWarning: Possible EventTarget memory leak detected. 11 foo listeners added to EventTarget. MaxListeners is 10. Use events.setMaxListeners() to increase limit
// stderr: (Use `node --trace-warnings ...` to show where the warning was created)
// The max-listeners warning of an EventTarget (map M4 W6 piece P2 EVT) and the
// AddEventListenerArgumentTypeWarning: process.emitWarning, the 'warning' event on the next
// tick, then node's default print on stderr. A bad argument of emitWarning: node's
// ERR_INVALID_ARG_TYPE (its "Received" text and its toString). A custom inspect function in
// these texts (Codex r1 #4): node's depth -1 call, with node's options (stylize and the rest)
// and an inspect function. That inspect function with customInspect false (or 0, or an own
// undefined): node's raw form, with no read of the custom key; an enumerable own symbol key
// counts as a key there (check K1).
const { setMaxListeners } = require('events');
process.on('warning', (w) => print('warning', w.name, w.message, w.count, w.type, w.target === t || w.target === m));
const t = new EventTarget();
for (let i = 0; i < 11; i++) t.addEventListener('foo', () => {});
print('sync: 11 added');
for (let i = 0; i < 3; i++) t.addEventListener('foo', () => {});
t.addEventListener('foo', null);
t.addEventListener('foo', undefined);
class Mine extends EventTarget {}
const m = new Mine();
setMaxListeners(1, m);
m.addEventListener('a', () => {});
m.addEventListener('a', () => {}, { once: true });
const z = new EventTarget();
setMaxListeners(0, z);
for (let i = 0; i < 20; i++) z.addEventListener('z', () => {});
const custom = Symbol.for('nodejs.util.inspect.custom');
const { EventEmitter } = require('events');
class Styled extends EventEmitter {
  [custom](depth, options, inspect) {
    print('custom', depth, typeof options.stylize, Object.getPrototypeOf(options) === Object.prototype,
      Object.keys(options).join(','), JSON.stringify(options), typeof inspect, inspect.custom === custom);
    print('inspect', inspect(1), inspect('s'), inspect({ a: 1 }, options), inspect({ a: 1 }, { depth: 0 }),
      inspect([1, [2]], { depth: 0 }), inspect({}, options));
    return options.stylize(`Styled<${depth}>`, 'special');
  }
}
const s = new Styled();
s.setMaxListeners(1);
s.on('a', () => {});
s.on('a', () => {});
print('emitter: 2 added', s.listenerCount('a'));
class StyledTarget extends EventTarget {
  [custom](depth, options) {
    return options.stylize('StyledTarget', 'special') + depth;
  }
}
const st = new StyledTarget();
setMaxListeners(1, st);
st.addEventListener('b', () => {});
st.addEventListener('b', () => {});
print('target: 2 added');
class Raw extends EventEmitter {
  [custom](depth, options, inspect) {
    return inspect(this, { ...options, customInspect: false });
  }
}
const raw = new Raw();
raw.setMaxListeners(1);
raw.on('r', () => {});
raw.on('r', () => {});
print('raw emitter: 2 added', raw.listenerCount('r'));
process.emitWarning('plain text');
process.emitWarning('typed', 'MyWarning', 'MY_CODE');
process.emitWarning('with detail', { type: 'T', code: 'C', detail: 'more text' });
let reads = 0;
const bad = [
  [1, undefined],
  ['x', 1],
  [],
  [1n],
  [-0],
  [Object.create(null)],
  [{ __proto__: null, a: 1 }],
  ['x', 1n],
  ['x', { code: -0 }],
  ['x', 'T', Object.create(null)],
  [{
    __proto__: null,
    [custom](depth, options, inspect) {
      print('null prototype custom', depth, Object.getPrototypeOf(options), Object.keys(options).join(','),
        typeof options.stylize, Object.getPrototypeOf(options.stylize), typeof inspect);
      return options.stylize('NP', 'special');
    },
  }],
  [{ constructor: { name: '' }, [custom](depth, options) { return options.stylize('ANON', 'x') + Object.keys(options).length; } }],
  [{ __proto__: null, [custom]() { return 42; } }],
  [{ __proto__: null, [custom]() { return { b: 2 }; } }],
  [{ __proto__: null, k: 1, [custom]() { return this; } }],
  [{ __proto__: null, [custom]() { return { __proto__: null, [custom]: () => 'inner' }; } }],
  [{ __proto__: null, [custom]() { throw new Error('boom'); } }],
  [{ __proto__: null, [custom](depth, options, inspect) { return inspect(this, { ...options, customInspect: false }); } }],
  [{
    __proto__: null,
    get [custom]() {
      reads++;
      return function (depth, options, inspect) {
        return `${inspect(this, { ...options, customInspect: 0 })} reads ${reads}`;
      };
    },
  }],
  [Object.defineProperty(Object.create(null), Symbol('hidden'), { value: 1 })],
  [{ __proto__: null, k: 1, [custom](depth, options, inspect) { return inspect(this, { ...options, customInspect: undefined }); } }],
];
for (const args of bad) {
  try {
    process.emitWarning(...args);
  } catch (e) {
    print(e.code, e.message, String(e) === `TypeError [${e.code}]: ${e.message}`);
  }
}
print('listeners', process.listenerCount('warning'));
print('main ends');
