// stress-every: 1000
// node: 24.22.1
// Errors that node makes, on their way out of a worker, and what a worker does to the way.
const { Worker } = require('worker_threads');
const { inspect } = require('util');

const flags = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  return `${String(k)}:${d.enumerable ? 'e' : ''}${d.writable ? 'w' : ''}${d.configurable ? 'c' : ''}${d.get ? 'G' : ''}${d.set ? 'S' : ''}`;
};
const own = (e) => Reflect.ownKeys(e).map((k) => flags(e, k)).sort().join(' ');
function one(name, code, look) {
  return new Promise((resolve) => {
    const w = new Worker(code, { eval: true });
    w.on('error', (e) => console.log(name, look(e)));
    w.on('exit', resolve);
  });
}
const shown = (e) => [String(e), e.code, e.constructor.name, e instanceof TypeError, own(e), Object.keys(e).sort().join()].join(' | ');

(async () => {
  await one('coded', "require('path').join(1)", shown);
  await one('range', "require('events').prototype.setMaxListeners.call({}, -1)", (e) => [String(e), e.code, e.constructor.name, e instanceof RangeError].join());
  await one('system', "require('os').setPriority(99999999, 1)", (e) => [e.name, e.code, e.message, e.syscall, e.errno < 0, Object.keys(e.info).join()].join());
  await one('abort', "const c = new AbortController(); c.abort(); require('events').once(new (require('events'))(), 'x', { signal: c.signal }).catch((e) => { throw e; })",
            (e) => [e.name, e.code, e.message, e.constructor.name].join());
  await one('two causes', "const inner = new RangeError('in'); throw new Error('out', { cause: new TypeError('mid', { cause: inner }) })",
            (e) => [e.cause.constructor.name, e.cause.cause.message, own(e.cause)].join());
  await one('circle of two', "const a = new Error('a'); const b = new Error('b', { cause: a }); a.cause = b; throw a",
            (e) => [e.cause.message, inspect(e.cause.cause)].join());
  await one('inherited', "class A extends Error { get kind() { return `k${this.n}`; } } class B extends A { constructor() { super('m'); this.n = 1; } } throw new B()",
            (e) => [e.kind, e.n, e.name, e.constructor.name, flags(e, 'kind')].join());
  await one('own name', "class My extends Error { static name = 'TypeError'; } throw new My('m')", (e) => [e instanceof TypeError, e.message].join());
  await one('tag', "throw Object.assign(new Error('m'), { [Symbol.toStringTag]: 'Mine' })", (e) => [typeof e, e instanceof Error].join());
  await one('tag of an object', "throw { [Symbol.toStringTag]: 'Error', message: 'm', constructor: RangeError }", (e) => [e instanceof RangeError, e.message, own(e)].join());
  await one('numbers as keys', "const e = new Error('m'); e[1] = 'one'; e['a b'] = 2; e[Symbol('s')] = 3; throw e", (e) => [e[1], e['a b'], own(e)].join());
  await one('key __proto__', "const e = new Error('m'); Object.defineProperty(e, '__proto__', { value: 5, enumerable: true }); throw e", (e) => [typeof e, e.message].join());
  await one('buffers', "const e = new Error('m'); e.b = new Uint8Array([1, 2]); e.d = new Date(0); e.m = new Map([[1, { a: 1 }]]); throw e", (e) => [e.b.join(), e.d.getTime(), e.m.get(1).a].join());
  await one('shared memory', "const e = new Error('m'); e.s = new SharedArrayBuffer(8); throw e", (e) => typeof e);
  await one('getters', "const log = []; const e = new Error('m'); Object.defineProperty(e, 'a', { get() { log.push('a'); return log.join(); }, configurable: true }); throw e", (e) => [e.a, flags(e, 'a')].join());
  await one('a key that goes away', "const e = new Error('m'); Object.defineProperty(e, 'a', { get() { delete this.b; return 1; }, configurable: true }); e.b = 2; e.c = 3; throw e", (e) => [e.message, own(e)].join());
  await one('a proxy with a key that it does not have', "throw new Proxy({ [Symbol.toStringTag]: 'Error', constructor: RangeError, message: 'm' }, { ownKeys: () => ['message', 'zz'] })", (e) => typeof e);
  await one('a chain of prototypes with no end', "let n = 0; const e = Object.assign(new Error('m'), { [Symbol.toStringTag]: 'Error' }); const p = new Proxy(e, { getPrototypeOf: () => (n++ < 1 ? Error.prototype : p) }); throw p",
            (e) => [typeof e, String(e).split('\n')[0]].join());
  await one('array', 'throw [1, , 3]', (e) => inspect(e));
  await one('own inspect that throws', "throw { a: 1, [Symbol.for('nodejs.util.inspect.custom')]() { throw 1; } }", (e) => inspect(e));
  await one('function with own inspect', "const f = () => 1; f[Symbol.for('nodejs.util.inspect.custom')] = () => 'f!'; throw f", (e) => [typeof e, inspect(e)].join());
  await one('a lone unit', "throw Object.assign(new Error('a\\ud800'), { code: '\\udc00' })", (e) => [e.message.charCodeAt(1), e.code.charCodeAt(0)].join());
})();
