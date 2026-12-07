// The V8 stack API shim (map M4 W16 S1): the property forms of Error.captureStackTrace,
// Error.prepareStackTrace, Error.stackTraceLimit and of the own `stack` that
// captureStackTrace makes; V8's checks and texts; the head line (made at the first read).
// Prints only what is equal in node and ep9rt (ep9's frame text is form H).
'use strict';
const desc = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  if (d === undefined) return 'none';
  return Object.keys(d)
    .map((a) => `${a}=${typeof d[a] === 'function' ? `fn(${d[a].name},${d[a].length})` : d[a]}`)
    .join(' ');
};
print('names', Object.getOwnPropertyNames(Error).sort().join(','));
print('captureStackTrace', desc(Error, 'captureStackTrace'));
print('toString', String(Error.captureStackTrace));
print('prepareStackTrace', desc(Error, 'prepareStackTrace'));
print('stackTraceLimit', desc(Error, 'stackTraceLimit'));

const o = {};
print('returns', Error.captureStackTrace(o));
print('own stack', desc(o, 'stack'));
print('keys', Object.keys(o).length, Reflect.ownKeys(o).join(','));
print('getter text', String(Object.getOwnPropertyDescriptor(o, 'stack').get));
const p = {};
Error.captureStackTrace(p);
const dp = Object.getOwnPropertyDescriptor(p, 'stack');
const dq = Object.getOwnPropertyDescriptor(o, 'stack');
print('one pair', dp.get === dq.get, dp.set === dq.set);
print('head', JSON.stringify(o.stack.split('\n')[0]), typeof o.stack);
o.stack = 'replaced';
print('after set', o.stack, desc(o, 'stack').startsWith('get=fn'));
print('getter on other', dp.get.call({}), dp.get.call(1));
const w = {};
dp.set.call(w, 7);
print('setter on other', w.stack, Object.keys(w).length);

for (const v of [1, null, undefined, 'str', Symbol('s'), new Proxy({}, {})]) {
  try {
    Error.captureStackTrace(v);
    print('ok', typeof v);
  } catch (e) {
    print('throws', typeof v, e.name, e.message);
  }
}
for (const [what, make] of [
  ['frozen', () => Object.freeze({})],
  ['sealed', () => Object.seal({})],
  ['not extensible', () => Object.preventExtensions({ stack: 1 })],
  ['fixed stack', () => Object.defineProperty({}, 'stack', { value: 1 })],
]) {
  try {
    Error.captureStackTrace(make());
    print('ok', what);
  } catch (e) {
    print('throws', what, e.name, e.message);
  }
}
const f = function () {};
Error.captureStackTrace(f);
print('function target', desc(f, 'stack'), f.stack.split('\n')[0]);
const arr = [];
Error.captureStackTrace(arr);
print('array target', arr.stack.split('\n')[0]);

// The head line: Error.prototype.toString of the object at the first read (node's default).
const heads = [
  {}, { name: 'X' }, { message: 'm' }, { name: '', message: 'm' }, { name: 'X', message: '' },
  { name: undefined, message: undefined }, { name: 1, message: 2 },
  { name: { toString() { return 'TS'; } } }, Object.create({ name: 'Inherited', message: 'from proto' }),
  new TypeError('te'), new RangeError(''),
];
for (const h of heads) {
  Error.captureStackTrace(h);
  print('head', JSON.stringify(h.stack.split('\n')[0]));
}
for (const h of [{ get name() { throw new Error('boom'); } }, { get message() { throw 5; } }, { name: Symbol('q') }]) {
  Error.captureStackTrace(h);
  try {
    print('no throw', h.stack);
  } catch (e) {
    print('head throws', typeof e, e instanceof Error ? e.message : e);
  }
}
// Made at the first read, then kept.
const late = { name: 'Early', message: 'm1' };
Error.captureStackTrace(late);
late.name = 'Late';
const first = late.stack.split('\n')[0];
late.message = 'm2';
print('late', first, late.stack.split('\n')[0]);
// An Error with form H's own data stack gets the accessor.
const e = new Error('own');
Error.captureStackTrace(e);
print('error target', desc(e, 'stack').startsWith('get=fn'), e.stack.split('\n')[0]);
// The holder (V8): a read or a write through an object that inherits the accessor acts on the
// first captured object on the prototype chain; with no captured holder a write does nothing;
// a Proxy (the receiver, or on the chain) ends the walk.
const held = { name: 'Held' };
Error.captureStackTrace(held);
const child = Object.create(held);
print('inherit get', child.stack.split('\n')[0], child.stack === held.stack);
child.stack = 'through child';
print('inherit set', desc(child, 'stack'), held.stack, child.stack);
const lone = {};
dp.set.call(lone, 7);
Object.defineProperty(lone, 'stack', { get: dp.get, set: dp.set, configurable: true });
print('no holder', lone.stack);
lone.stack = 8;
print('no holder set', lone.stack);
print('proxy', new Proxy(held, {}).stack, Object.create(new Proxy(held, {})).stack);
// The frames come from a text whose head is not read from Error.prototype: a `name` there with
// a frame line in it adds no frame.
const nameDesc = Object.getOwnPropertyDescriptor(Error.prototype, 'name');
let firstFrame;
try {
  Error.prototype.name = 'E\n    at fake (/x/fake.js:1:1)';
  function underName() { const o = {}; Error.captureStackTrace(o); return o; }
  firstFrame = underName().stack.split('\n')[1].trim().split(' ').slice(0, 2).join(' ');
} finally {
  Object.defineProperty(Error.prototype, 'name', nameDesc);
}
print('Error.prototype.name with a frame line', firstFrame, Error.prototype.name);
