// stress-every: 1000
// The value of the 'error' event: node's error_serdes.
const { Worker } = require('worker_threads');
const { inspect } = require('util');

const first = (v) => inspect(v).split('\n')[0];
function one(name, code, look) {
  return new Promise((resolve) => {
    const w = new Worker(code, { eval: true });
    w.on('error', (e) => console.log(name, look(e)));
    w.on('exit', (code) => {
      if (code !== 1) console.log(name, 'exit', code);
      resolve();
    });
  });
}

(async () => {
  await one('number', 'throw 5', first);
  await one('undefined', 'throw undefined', first);
  await one('null', 'throw null', first);
  await one('text', "throw 'text'", first);
  await one('symbol', "throw Symbol('q')", first);
  await one('registered symbol', "throw Symbol('q')", (e) => e === Symbol.for('q'));
  await one('function', 'throw function foo() {}', first);
  await one('object', 'throw { a: [1, { b: new Map([[1, 2]]) }] }', (e) => inspect(e, { depth: 5 }));
  await one('object with a function', 'throw { a() {} }', first);
  await one('own inspect', "throw { [Symbol.for('nodejs.util.inspect.custom')]() { return 'mine'; } }", first);
  await one('class', `class My extends TypeError { constructor() { super('m'); this.x = 1; this.f = () => 1; this.s = Symbol('s'); this.o = { a: [1] }; } get g() { return 5; } }
    throw new My()`, (e) => [e instanceof TypeError, e.constructor.name, e.name, e.message, e.x, 'f' in e, 's' in e, e.o.a[0], e.g, Object.keys(e), Object.prototype.toString.call(e)]);
  await one('cause', "throw new Error('a', { cause: new RangeError('b', { cause: 5 }) })",
            (e) => [e.cause instanceof RangeError, e.cause.message, e.cause.cause, Object.keys(e), Object.getPrototypeOf(e) === Error.prototype]);
  await one('cause that nobody clones', "throw new Error('a', { cause: { f() {} } })", (e) => typeof e.cause);
  await one('itself as cause', "const e = new Error('a'); e.cause = e; throw e", (e) => first(e.cause));
  await one('aggregate', "throw new AggregateError([new Error('i')], 'agg')", (e) => [e.errors.length, e.errors[0].message, e.constructor.name]);
  await one('getter that throws', "const e = new Error('a'); Object.defineProperty(e, 'bad', { enumerable: true, get() { throw 1; } }); throw e", (e) => [e.message, 'bad' in e]);
  await one('property that nobody clones', "const e = new Error('a'); e.w = new WeakMap(); throw e", (e) => typeof e);
  await one('null prototype', 'throw { __proto__: null, a: 1 }', first);
  await one('proxy', "throw new Proxy({}, { getPrototypeOf() { throw 1; }, has() { throw 2; }, ownKeys() { throw 3; }, get() { return undefined; } })", (e) => typeof e);
  await one('syntax error', 'let a = ;', (e) => [e instanceof SyntaxError, e.name, e.message]);

  // No listener: an uncaught error of the parent. It is thrown in a tick, so 'exit' can come first when
  // the parent takes both events in one callback (as in node).
  const seen = [];
  process.on('uncaughtException', (e, origin) => seen.push(`parent: ${e.message} ${origin}`));
  const w = new Worker("throw new Error('no listener')", { eval: true });
  w.on('exit', (c) => seen.push(`exit ${c}`));
  process.on('exit', () => console.log(seen.sort().join('\n')));
})();
