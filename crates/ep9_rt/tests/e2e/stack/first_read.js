// stress-every: 1000
// What `stack` of an error is, and when its text is made: the frames when the error is made, the name and
// the message at the FIRST READ of `stack` (V8 13.6). Each line is one case; plain node made the .out file.
'use strict';
function t(name, f) {
  let r;
  try {
    r = f();
  } catch (x) {
    r = `THROWS ${x?.name}: ${x?.message}`;
  }
  print(name.padEnd(34), typeof r === 'string' ? r : JSON.stringify(r));
}
// The text in front of the frames.
const H = (e) => {
  const s = e.stack;
  return typeof s === 'string' ? s.split('\n    at ')[0] : typeof s;
};
// The frames of this file. (node has frames of its loader below them.)
const count = (e) => e.stack.split('\n').filter((l) => l.includes('first_read.js')).length;
t('message set before read', () => {
  const e = new Error('a');
  e.message = 'b';
  return H(e);
});
t('message set after read', () => {
  const e = new Error('a');
  e.stack;
  e.message = 'b';
  return H(e);
});
t('name set before read', () => {
  const e = new Error('a');
  e.name = 'N';
  return H(e);
});
t('syntaxerror message later', () => {
  const e = new SyntaxError();
  e.message = 'x';
  return H(e);
});
t('own accessor name', () => {
  const e = new Error('a');
  Object.defineProperty(e, 'name', { get() { return 'G'; } });
  return H(e);
});
t('own accessor message throws', () => {
  const e = new Error('a');
  Object.defineProperty(e, 'message', { get() { throw new TypeError('q'); } });
  return H(e);
});
t('again after throw', () => {
  const e = new Error('a');
  let n = 0;
  Object.defineProperty(e, 'message', { get() { if (n++ === 0) throw new TypeError('q'); return 'ok' + n; } });
  try { e.stack; } catch {} return H(e);
});
t('symbol message', () => {
  const e = new Error('a');
  e.message = Symbol('s');
  return H(e);
});
t('number name', () => {
  const e = new Error('a');
  e.name = 5;
  return H(e);
});
t('object name toString', () => {
  const e = new Error('a');
  e.name = { toString() { return 'TS'; } };
  return H(e);
});
t('undefined name', () => {
  const e = new Error('a');
  e.name = undefined;
  return H(e);
});
t('null name', () => {
  const e = new Error('a');
  e.name = null;
  return H(e);
});
t('empty name', () => {
  const e = new Error('a');
  e.name = '';
  return H(e);
});
t('empty both', () => {
  const e = new Error('');
  e.name = '';
  return JSON.stringify(H(e));
});
t('class name', () => {
  class My extends Error {} return H(new My('a'));
});
t('class with proto name', () => {
  class My extends Error {} My.prototype.name = 'My';
  return H(new My('a'));
});
t('class sets name in ctor', () => {
  class My extends Error { constructor(m) { super(m); this.name = 'Mine'; } } return H(new My('a'));
});
t('descriptor of stack', () => {
  const d = Object.getOwnPropertyDescriptor(new Error('a'), 'stack');
  return [Object.keys(d), typeof d.value, d.writable, d.enumerable, d.configurable, typeof d.get, d.get && d.get.name, d.get && d.get.length, d.set && d.set.length];
});
t('same getter', () => {
  const d = Object.getOwnPropertyDescriptor(new Error('a'), 'stack'), e = Object.getOwnPropertyDescriptor(new TypeError('a'), 'stack');
  return d.get === e.get;
});
t('own keys', () => Reflect.ownKeys(new Error('a')));
t('own keys no message', () => Reflect.ownKeys(new Error()));
t('own keys cause', () => Reflect.ownKeys(new Error('a', { cause: 1 })));
t('own keys aggregate', () => Reflect.ownKeys(new AggregateError([1], 'a', { cause: 1 })));
t('own keys thrown', () => {
  try { null.x; } catch (e) { return Reflect.ownKeys(e); }
});
t('write before read', () => {
  const e = new Error('a');
  e.stack = 'W';
  return [e.stack, Object.getOwnPropertyDescriptor(e, 'stack')];
});
t('write number', () => {
  const e = new Error('a');
  e.stack = 5;
  return [e.stack, Object.getOwnPropertyDescriptor(e, 'stack')];
});
t('freeze then read', () => {
  const e = Object.freeze(new Error('a'));
  return [H(e), Object.getOwnPropertyDescriptor(e, 'stack')?.writable, Object.isFrozen(e)];
});
t('freeze then write strict', () => {
  const e = Object.freeze(new Error('a'));
  e.stack = 'x';
  return H(e);
});
t('freeze then changed proto name', () => {
  class My extends Error {} const e = Object.freeze(new My('a'));
  My.prototype.name = 'L';
  return H(e);
});
t('delete stack', () => {
  const e = new Error('a');
  const r = delete e.stack;
  return [r, typeof e.stack, 'stack' in e];
});
t('delete then set', () => {
  const e = new Error('a');
  delete e.stack;
  e.stack = 'n';
  return [e.stack, Object.getOwnPropertyDescriptor(e, 'stack')];
});
t('inherit: Object.create(err)', () => {
  const e = new Error('a');
  const o = Object.create(e);
  o.message = 'o';
  return [H(o), H(e), Object.hasOwn(o, 'stack')];
});
t('inherit write', () => {
  const e = new Error('a');
  const o = Object.create(e);
  o.stack = 'w';
  return [H(o), H(e), Object.hasOwn(o, 'stack')];
});
t('proxy of error', () => {
  const e = new Error('a');
  const p = new Proxy(e, {});
  return H(p);
});
t('proxy of error get stack trap', () => {
  const e = new Error('a');
  const log = [];
  const p = new Proxy(e, { get(t, k, r) { log.push(String(k)); return Reflect.get(t, k, r); } });
  p.stack;
  return log;
});
t('Reflect.get receiver', () => {
  const e = new Error('a');
  return [typeof Reflect.get(e, 'stack', {}), typeof Reflect.get(e, 'stack', 5)];
});
t('Reflect.set receiver', () => {
  const e = new Error('a');
  const o = {};
  const r = Reflect.set(e, 'stack', 'q', o);
  return [r, H(e), o];
});
t('null proto', () => {
  const e = new Error('a');
  Object.setPrototypeOf(e, null);
  return H(e);
});
t('null proto no message', () => {
  const e = new Error();
  Object.setPrototypeOf(e, null);
  return H(e);
});
t('prepare set after creation', () => {
  const e = new Error('x');
  const o = Error.prepareStackTrace;
  Error.prepareStackTrace = () => 'P';
  const s = e.stack;
  Error.prepareStackTrace = o;
  return s;
});
t('prepare removed before read', () => {
  const o = Error.prepareStackTrace;
  Error.prepareStackTrace = () => 'P';
  const e = new Error('x');
  Error.prepareStackTrace = o;
  return H(e);
});
t('prepare throws', () => {
  const o = Error.prepareStackTrace;
  const e = new Error('x');
  Error.prepareStackTrace = () => { throw new RangeError('pp'); };
  let r;
  try { e.stack; } catch (x) { r = 'T ' + x.message; } Error.prepareStackTrace = o;
  return [r, H(e)];
});
t('prepare this', () => {
  const o = Error.prepareStackTrace;
  let th;
  Error.prepareStackTrace = function () { th = this; return 1; };
  new Error('x').stack;
  Error.prepareStackTrace = o;
  return th === Error;
});
t('prepare undefined', () => {
  const o = Error.prepareStackTrace;
  Error.prepareStackTrace = undefined;
  const s = H(new Error('x'));
  Error.prepareStackTrace = o;
  return s;
});
t('prepare called times', () => {
  const o = Error.prepareStackTrace;
  let n = 0;
  Error.prepareStackTrace = () => { n++; return undefined; };
  const e = new Error('x');
  e.stack;
  e.stack;
  Error.prepareStackTrace = o;
  return [n, typeof e.stack];
});
t('prepare nested', () => {
  const o = Error.prepareStackTrace;
  let inner;
  Error.prepareStackTrace = () => { inner = H(new Error('in')); return 'out'; };
  const s = new Error('x').stack;
  Error.prepareStackTrace = o;
  return [s, inner];
});
t('prepare gets error', () => {
  const o = Error.prepareStackTrace;
  let g;
  const e = new Error('x');
  Error.prepareStackTrace = (q) => { g = q; return 1; };
  Object.create(e).stack;
  Error.prepareStackTrace = o;
  return g === e;
});
t('limit deleted', () => {
  const o = Error.stackTraceLimit;
  delete Error.stackTraceLimit;
  const e = new Error('x');
  Error.stackTraceLimit = o;
  return typeof e.stack;
});
t('limit accessor', () => {
  const o = Error.stackTraceLimit;
  Object.defineProperty(Error, 'stackTraceLimit', { get() { return 2; }, configurable: true });
  const e = new Error('x');
  Object.defineProperty(Error, 'stackTraceLimit', { value: o, writable: true, enumerable: true, configurable: true });
  return typeof e.stack;
});
t('limit 0 with prepare', () => {
  const o = Error.stackTraceLimit, p = Error.prepareStackTrace;
  Error.stackTraceLimit = 0;
  let l;
  Error.prepareStackTrace = (e, s) => { l = s.length; return 'z'; };
  const s = new Error('x').stack;
  Error.stackTraceLimit = o;
  Error.prepareStackTrace = p;
  return [l, s];
});
t('limit undefined with prepare', () => {
  const o = Error.stackTraceLimit, p = Error.prepareStackTrace;
  Error.stackTraceLimit = undefined;
  let l = 'not called';
  Error.prepareStackTrace = (e, s) => { l = s.length; return 'z'; };
  const s = new Error('x').stack;
  Error.stackTraceLimit = o;
  Error.prepareStackTrace = p;
  return [l, typeof s];
});
t('structuredClone', () => {
  const e = new Error('x');
  e.message = 'y';
  const c = structuredClone(e);
  return [H(c), Object.getOwnPropertyDescriptor(c, 'stack') && Object.keys(Object.getOwnPropertyDescriptor(c, 'stack')), typeof c.stack];
});
t('Object.assign / spread', () => {
  const e = new Error('x');
  return Object.keys({ ...e });
});
t('defineProperty stack value', () => {
  const e = new Error('x');
  Object.defineProperty(e, 'stack', { value: 'v' });
  return Object.getOwnPropertyDescriptor(e, 'stack');
});
t('defineProperty enumerable', () => {
  const e = new Error('x');
  Object.defineProperty(e, 'stack', { enumerable: true });
  const d = Object.getOwnPropertyDescriptor(e, 'stack');
  return [Object.keys(d), d.enumerable, H(e)];
});
t('defineProperty writable false', () => {
  const e = new Error('x');
  Object.defineProperty(e, 'stack', { writable: false });
  const d = Object.getOwnPropertyDescriptor(e, 'stack');
  return [Object.keys(d), H(e)];
});
t('call Error as function', () => H(Error('f')));
t('Reflect.construct', () => {
  function N() {} N.prototype = { __proto__: Error.prototype, name: 'NN' };
  return H(Reflect.construct(Error, ['r'], N));
});
t('setPrototypeOf to TypeError', () => {
  const e = new Error('x');
  Object.setPrototypeOf(e, TypeError.prototype);
  return H(e);
});
t('message object', () => {
  const e = new Error('a');
  e.message = { a: 1 };
  return H(e);
});
t('message undefined own', () => {
  const e = new Error('a');
  e.message = undefined;
  return H(e);
});
t('capture on error', () => {
  const e = new Error('a');
  e.stack;
  e.message = 'b';
  Error.captureStackTrace(e);
  const d = Object.getOwnPropertyDescriptor(e, 'stack');
  return [H(e), Object.keys(d)];
});
t('capture on object', () => {
  const e = { name: 'N', message: 'm' };
  Error.captureStackTrace(e);
  const d = Object.getOwnPropertyDescriptor(e, 'stack');
  return [H(e), Object.keys(d), d.get && d.get.name];
});
t('capture on object lazily', () => {
  const e = {};
  Error.captureStackTrace(e);
  e.name = 'L';
  e.message = 'm';
  return H(e);
});
t('getter on plain object', () => {
  const e = {};
  Error.captureStackTrace(e);
  const d = Object.getOwnPropertyDescriptor(e, 'stack');
  return [typeof d.get.call(new Error('zz')), typeof d.get.call({}), typeof d.get.call(5)];
});
t('Error.prototype has stack', () => ['stack' in Error.prototype, Object.getOwnPropertyDescriptor(Error, 'stackTraceLimit'), Object.keys(Object.getOwnPropertyDescriptor(Error, 'prepareStackTrace') || {})]);
for (const v of [0, 1, 3, 2.9, -1, NaN, 40, 60, '3', undefined, null]) {
  t(`limit ${String(v)} ${typeof v}`, () => {
    const old = Error.stackTraceLimit;
    Error.stackTraceLimit = v;
    const f = (n) => (n ? f(n - 1) : new Error('x'));
    const e = f(50);
    Error.stackTraceLimit = old;
    return typeof e.stack === 'string' ? Math.min(count(e), 50) : [typeof e.stack, Object.hasOwn(e, 'stack')];
  });
}
t('limit of a subclass is nothing', () => {
  class My extends Error {}
  My.stackTraceLimit = 1;
  return count(new My('x')) > 1;
});
t('limit changed before the read', () => {
  const e = new Error('x');
  const old = Error.stackTraceLimit;
  Error.stackTraceLimit = 1;
  const n = count(e);
  Error.stackTraceLimit = old;
  return n > 1;
});
