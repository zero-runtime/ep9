// AbortController and AbortSignal step by step: own keys and members, wrong receivers, the reason, the event, objects
// that inherit from a signal, and the members that the library calls by name.
'use strict';
const { getEventListeners } = require('events');
const show = (label, f) => {
  try {
    print(label, String(f()));
  } catch (e) {
    print(label, 'throws', e?.name, e?.code, e?.message);
  }
};
const keysOf = (o) => Reflect.ownKeys(o).map((k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  const v = 'value' in d ? (typeof d.value === 'function' ? `fn ${d.value.name} ${d.value.length}` : typeof d.value) :
    `get ${d.get?.name} set ${d.set?.name}`;
  return `${String(k)}: ${v} ${+!!d.writable}${+d.enumerable}${+d.configurable}`;
}).join('\n  ');
const only = (o) => keysOf(o).split('\n').filter((l) => !/messaging_|kMakeTransferable/.test(l)).join('\n');

const c = new AbortController();
print(keysOf(c), Reflect.ownKeys(c).length, c.signal === c.signal, only(AbortController), only(AbortController.prototype));
print(keysOf(c.signal), only(AbortSignal), only(AbortSignal.prototype));
print([c, c.signal].map((o) => Object.prototype.toString.call(o)).join(), Object.getPrototypeOf(AbortSignal) === EventTarget);
const symbols = Object.getOwnPropertySymbols(c.signal);
print(symbols.map((s) => String(c.signal[s])).join());

show('new AbortSignal', () => new AbortSignal());
show('new AbortSignal', () => new AbortSignal(Symbol('kDontThrowSymbol'), {}));
show('AbortSignal()', () => AbortSignal());
show('AbortController()', () => AbortController());
class SubSignal extends AbortSignal {}
show('a subclass of AbortSignal', () => new SubSignal());
class Sub extends AbortController { constructor() { super(); this.mine = 1; } get signal() { return 'mine'; } abort(r) { super.abort(r); return super.signal.reason; } }
const sub = new Sub();
print(sub.signal, sub.abort(5), keysOf(sub));

// Receivers.
const getter = (o, k) => Object.getOwnPropertyDescriptor(o, k).get;
for (const v of [undefined, null, 1, {}, AbortController.prototype, Object.create(c), new Proxy(c, {})]) {
  show('signal', () => getter(AbortController.prototype, 'signal').call(v));
  show('abort', () => AbortController.prototype.abort.call(v, 1));
}
const child = Object.create(c.signal);
for (const v of [undefined, null, 1, {}, new EventTarget(), AbortSignal.prototype, child, new Proxy(c.signal, {})]) {
  show('aborted', () => getter(AbortSignal.prototype, 'aborted').call(v));
  show('reason', () => getter(AbortSignal.prototype, 'reason').call(v));
  show('throwIfAborted', () => AbortSignal.prototype.throwIfAborted.call(v));
}

// The event and the reason.
const log = [];
c.signal.addEventListener('abort', function(e) {
  log.push(e.type, e.isTrusted, e.constructor === Event, e.target === c.signal, this === c.signal, e.bubbles, e.cancelable,
           c.signal.aborted, String(c.signal.reason));
});
c.signal.onabort = (e) => { log.push('onabort', e.eventPhase); };
print(c.abort());
print(log.splice(0).join());
const { reason } = c.signal;
print(reason.constructor.name, reason instanceof Error, reason.name, reason.message, reason.code, c.signal.reason === reason);
c.abort('again');
print(log.length, c.signal.reason === reason, getEventListeners(c.signal, 'abort').length);
show('throwIfAborted', () => c.signal.throwIfAborted());
for (const r of [null, 0, '', false, NaN, undefined]) {
  const d = new AbortController();
  d.abort(r);
  print(d.signal.aborted, String(d.signal.reason));
  const s = AbortSignal.abort(r);
  print(s.aborted, String(s.reason), s.constructor.name);
}
const thrower = new AbortController();
thrower.signal.addEventListener('abort', () => { thrower.abort('inner'); log.push(thrower.signal.reason); });
thrower.abort('outer');
print(log.splice(0).join());

// An aborted signal takes a listener, which never runs; the option `signal` of a listener.
const t = new EventTarget();
const e = new AbortController();
t.addEventListener('x', () => log.push('x'), { signal: e.signal });
t.addEventListener('x', () => log.push('y'), { signal: AbortSignal.abort() });
t.addEventListener('x', () => log.push('captures'), { signal: e.signal, capture: true });
print(getEventListeners(t, 'x').length, getEventListeners(e.signal, 'abort').length);
t.dispatchEvent(new Event('x'));
t.removeEventListener = function(...a) { log.push(`remove ${a.length} ${a[0]} ${Reflect.ownKeys(a[2]).map((k) => `${String(k)}=${k === 'signal' ? a[2][k]?.constructor?.name : typeof a[2][k]}`)}`); EventTarget.prototype.removeEventListener.apply(this, a); };
e.abort();
print(log.splice(0).join('\n'), getEventListeners(t, 'x').length);
for (const signal of [null, 0, 1, 'x', {}, { aborted: false }, { aborted: true }, () => {}, Object.create(new AbortController().signal)])
  show('option signal', () => { t.addEventListener('z', () => {}, { signal }); return getEventListeners(t, 'z').length; });
const like = { get aborted() { log.push('aborted'); return false; }, addEventListener(...a) { log.push(`add ${a.length} ${a[0]} ${typeof a[1]} ${Reflect.ownKeys(a[2]).map(String)} ${Object.getPrototypeOf(a[2])}`); this.f = a[1]; } };
t.addEventListener('like', () => {}, { signal: like });
print(getEventListeners(t, 'like').length);
like.f();
print(log.splice(0).join('\n'), getEventListeners(t, 'like').length);

// `dispatchEvent` and `aborted` are read by their names.
const named = new AbortController();
named.signal.dispatchEvent = function(e) { log.push(`dispatch ${e.type} ${this === named.signal}`); };
named.abort();
print(log.splice(0).join());
const { aborted } = Object.getOwnPropertyDescriptors(AbortSignal.prototype);
Object.defineProperty(AbortSignal.prototype, 'aborted', { get() { log.push('get aborted'); return aborted.get.call(this); }, configurable: true });
const read = new AbortController();
read.signal.addEventListener('abort', () => {});
read.signal.addEventListener('abort', () => {});
AbortSignal.any([read.signal]).addEventListener('abort', () => {});
t.addEventListener('q', () => {}, { signal: read.signal });
read.abort();
print(log.splice(0).join());
Object.defineProperty(AbortSignal.prototype, 'aborted', aborted);

// Literals of the library inherit from Object.prototype.
Object.prototype.reason = 'inherited';
Object.prototype.bubbles = 1;
const inherits = new AbortController();
inherits.signal.addEventListener('abort', (e) => print(e.bubbles, inherits.signal.reason));
print(inherits.signal.reason, AbortSignal.any([]).reason);
inherits.abort(1);
delete Object.prototype.reason;
delete Object.prototype.bubbles;

// The parent of the class can change, and a prototype can have one of the symbols.
Object.setPrototypeOf(AbortSignal, class { constructor() { this.other = true; } });
const strange = new AbortController().signal;
print(strange.other, strange.aborted, strange instanceof AbortSignal, AbortSignal.any([strange]).aborted);
Object.setPrototypeOf(AbortSignal, EventTarget);
Object.defineProperty(EventTarget.prototype, symbols[5], { set(v) { log.push(`reason ${v}`); }, get() { return 'theirs'; }, configurable: true });
const watched = new AbortController();
print(watched.signal.reason, Reflect.ownKeys(watched.signal).length);
watched.abort('mine');
print(watched.signal.reason, watched.signal.aborted, log.splice(0).join());
delete EventTarget.prototype[symbols[5]];

const { inspect } = require('util');
print(inspect(c), inspect(c.signal), inspect(new AbortController(), { depth: 0 }), inspect(c.signal, { depth: -1 }), inspect([c], { depth: 0 }));
// The listener of the option `signal` keeps the type as a string: an object is asked once, at the start.
for (const [label, listener] of [['function', () => {}], ['object', { handleEvent() {} }], ['no listener', null]]) {
  const c = new AbortController(), t = new EventTarget();
  let n = 0;
  t.addEventListener({ toString() { n++; return 'kept'; } }, listener, { signal: c.signal });
  const before = n;
  t.removeEventListener = function(type, f, options) {
    print(label, typeof type, f === listener, Object.keys(options).join());
    return EventTarget.prototype.removeEventListener.call(this, type, f, options);
  };
  c.abort();
  print(label, before, n);
}
