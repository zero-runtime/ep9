// stress-every: 1000
// node: 24.22.1
// The errors that node makes in its JS part, as a program sees them: the own keys and their order, the
// prototype of the code, the messages of all kinds of values, and what a program can do to them.
const { EventEmitter } = require('events');
const path = require('path');
const fs = require('fs');
const os = require('os');
const util = require('util');
const vm = require('vm');
const qs = require('querystring');

const flags = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  return `${String(k)}:${d.enumerable ? 'e' : ''}${d.writable ? 'w' : ''}${d.configurable ? 'c' : ''}${d.get ? 'G' : ''}${d.set ? 'S' : ''}`;
};
const caught = (f) => {
  try { f(); } catch (e) { return e; }
  return new Error('no error');
};
// The first prototype with a toString. (node has one more object before it for some errors.)
const codeProto = (e) => {
  let p = Object.getPrototypeOf(e);
  while (!Object.hasOwn(p, 'toString')) p = Object.getPrototypeOf(p);
  return p;
};
const show = (name, f) => {
  const e = caught(f);
  const p = codeProto(e);
  console.log(`== ${name}: ${e}`);
  console.log(Reflect.ownKeys(e).map((k) => flags(e, k)).join(' '), '|',
              p === Error.prototype ? 'plain' : Reflect.ownKeys(p).map((k) => flags(p, k)).join(' '));
  const head = String(e.stack).split('\n')[0];
  console.log(e.name, e.code, e.constructor.name, e.constructor === globalThis[e.constructor.name], head === String(e),
              util.types.isNativeError(e), Object.prototype.toString.call(e), Object.keys(e).join());
  // No line of a check or of the class of the error.
  console.log(/internal\/(errors|validators)/.test(e.stack));
};

show('listener', () => new EventEmitter().on('a', 1));
show('range', () => new EventEmitter().setMaxListeners(-1));
show('unhandled', () => new EventEmitter().emit('error', { a: 1 }));
show('path', () => path.join(1));
show('defaultOptions', () => { util.inspect.defaultOptions = 1; });
show('styleText', () => util.styleText('zzz', 'a'));
show('promisify', () => util.promisify(1));
show('inherits', () => util.inherits(1, 2));
show('buffer', () => Buffer.alloc('a'));
show('buffer range', () => Buffer.alloc(1e20));
show('encoding', () => Buffer.from('a', 'zz'));
show('uri', () => qs.escape('\ud800'));
show('signal', () => process.kill(process.pid, 'SIGZZ'));
show('signal, an object', () => process.kill(process.pid, { a: [1, { b: 2 }] }));
show('priority', () => os.setPriority(1e12, 1));
show('Script', () => new vm.Script('1', { filename: 5 }));
show('context', () => vm.runInNewContext('1', 5));
show('one of', () => vm.createContext({}, { microtaskMode: 'x' }));
show('fs type', () => fs.openSync({}));
show('fs range', () => fs.readSync(1.5, Buffer.alloc(1)));

// One prototype for each code, and other ones for other codes.
{
  const [a, b, c, d] = [() => path.join(1), () => path.resolve(null), () => new EventEmitter().setMaxListeners(-1),
                        () => qs.escape('\ud800')].map((f) => codeProto(caught(f)));
  console.log(a === b, a === c, c === d, Object.getPrototypeOf(a) === TypeError.prototype,
              Object.getPrototypeOf(c) === RangeError.prototype, Object.getPrototypeOf(d) === URIError.prototype);
  const [ka, kc] = [a, c].map((p) => Object.getOwnPropertySymbols(p)[0]);
  console.log(ka === kc, String(ka), caught(() => path.join(1))[ka]);
  console.log(a.toString.name, a.toString.length, 'prototype' in a.toString, a.toString.call({ name: 'n', message: 'm' }));
  console.log(caught(() => a.toString.call({ get name() { throw new Error('name'); } })).message,
              caught(() => a.toString.call({ name: Symbol('s') })).message);
}

// The text of a value.
{
  class K {}
  const named = (name) => ({ constructor: { name } });
  const f = function f() {};
  const values = [
    1, -0, 0, NaN, Infinity, -Infinity, 1e21, 5n, -5n, true, false, Symbol('s'), Symbol(), Symbol.iterator, null, undefined,
    {}, new K(), Object.create(null), { __proto__: null, a: 1 }, [], [1], new Map([[1, 2]]), new Date(0), () => 1, f, K,
    { constructor: 5 }, { constructor: undefined }, { constructor: null }, { constructor: 'text' }, named(''), named(5), named('x y'),
    Object.assign(() => 1, { a: 1 }), Object.defineProperty(() => 1, 'name', { value: 7 }),
    { __proto__: null, [util.inspect.custom]() { return 'own text'; } }, new Proxy({}, {}), new Proxy(function g() {}, {}),
  ];
  for (const v of values) {
    let text = caught(() => path.join(v)).message;
    console.log(text);
    text = caught(() => new EventEmitter().setMaxListeners(v)).message;
    if (typeof v !== 'number' || !(v >= 0)) console.log(' ', text);
  }
  for (const s of ['', 'a', 'x'.repeat(28), 'x'.repeat(29), "it's", `it's "x"\n`, `${"'".repeat(30)}`, 'é', '\u{1F600}'.repeat(15)]) {
    console.log(caught(() => new EventEmitter().setMaxListeners(s)).message);
  }
}

// Numbers that are out of range.
for (const v of [1.5, 4294967296, 4294967297, -4294967297, 2 ** 53, 1e300, -Infinity, NaN, 123456789012]) {
  console.log(caught(() => os.setPriority(v, 1)).message);
}
{
  const fd = fs.openSync(__filename, 'r');
  for (const v of [2n ** 64n, -5n, -(2n ** 70n), 2n ** 63n, 1.5]) console.log(caught(() => fs.readSync(fd, Buffer.alloc(4), 0, 1, v)).message);
  console.log(caught(() => fs.readSync(fd, Buffer.alloc(4), 0, 99, 0)).message);
  fs.closeSync(fd);
}

// A half of a pair of units stays as it is.
{
  const units = (s) => Array.from(s.slice(s.indexOf('Received')), (c) => c.charCodeAt(0).toString(16)).slice(-14).join(' ');
  console.log(units(caught(() => path.join({ constructor: { name: 'a\ud800b' } })).message));
  console.log(units(caught(() => new EventEmitter().setMaxListeners('a\udc00b')).message));
  console.log(units(caught(() => new EventEmitter().setMaxListeners("'\ud83d")).message));
  const e = caught(() => new EventEmitter().setMaxListeners(`${'x'.repeat(24)}\u{1F600}yyyy`));
  console.log(units(e.message), units(String(e)));
}

// The value is read once, and a throw of the program goes out.
{
  const log = [];
  const v = { get constructor() { log.push('constructor'); return { get name() { log.push('name'); return 'N'; } }; } };
  console.log(caught(() => path.join(v)).message, log.join());
  const mine = new Error('mine');
  console.log(caught(() => path.join({ get constructor() { throw mine; } })) === mine,
              caught(() => new EventEmitter().on('a', { constructor: { get name() { throw mine; } } })) === mine,
              caught(() => new EventEmitter().on('a', { __proto__: null, [util.inspect.custom]() { throw mine; } })) === mine);
  console.log(caught(() => path.join(Object.defineProperty(() => 1, 'name', { value: Symbol('s') }))).message);
  // (node leaves 0 there after such a throw)
  Error.stackTraceLimit = 10;
}

// The error is an object of the program from then on.
{
  const e = caught(() => path.join(1));
  e.message = 'changed';
  e.code = 'MINE';
  e.name = 'Name';
  console.log(String(e), JSON.stringify(e), Object.keys(e).join());
  const { stack } = caught(() => path.join(1));
  console.log(stack.split('\n')[0]);
  const late = caught(() => path.join(1));
  late.code = 'LATE';
  late.message = 'late';
  console.log(late.stack.split('\n')[0]);
  console.log(util.inspect(caught(() => path.join(1))).split('\n').at(-1), util.inspect(caught(() => path.join(1))).split('\n')[0]);
  console.log(structuredClone(caught(() => path.join(1))).message, Object.keys(structuredClone(caught(() => path.join(1)))).length);
}
console.log('end');
