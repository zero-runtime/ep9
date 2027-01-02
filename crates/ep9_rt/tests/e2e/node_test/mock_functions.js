// stress-every: 7
'use strict';
// `mock.fn`, `mock.method`, `mock.getter`, `mock.setter`, `mock.property`.
const { mock } = require('node:test');
const { inspect } = require('node:util');

const show = (...all) => { print(...all.map((v) => inspect(v, { depth: 2 }).replace(/\n +at .*/g, ''))); };
const fails = (f) => { try { f(); print('no error'); } catch (e) { print(e.name, e.code, e.message); } };

const sum = mock.fn(function sum(a, b) { return a + b; });
show(sum, sum.name, sum.length, sum(1, 2), sum.call({ t: 1 }, 3, 4), sum.mock.callCount());
show(sum.mock.calls.map(({ stack, ...call }) => ({ ...call, stack: stack instanceof Error })));
show(sum.mock.calls === sum.mock.calls, Object.getOwnPropertyNames(sum), typeof sum.toString());
sum.mock.mockImplementation(() => 'x');
sum.mock.mockImplementationOnce(() => 'once');
sum.mock.mockImplementationOnce(() => 'the fifth', 4);
show(sum(), sum(), sum(), sum());
sum.mock.resetCalls();
show(sum.mock.callCount(), sum.mock.calls);
sum.mock.restore();
show(sum(1, 1));

const twice = mock.fn((x) => x, () => 'mocked', { times: 2 });
show(twice(1), twice(1), twice(1));
const thrower = mock.fn(() => { throw new Error('thrown'); });
fails(() => thrower());
show(thrower.mock.calls[0].error.message, thrower.mock.calls[0].result);

class C {
  constructor(a) { this.a = a; }
  m(x) { return this.a + x; }
  static s() { return 's'; }
  get g() { return this.kept ?? 'g'; }
  set g(v) { this.kept = v; }
}
const MockC = mock.fn(C);
const made = new MockC(5);
show(made, made instanceof C, MockC.mock.calls[0].target === MockC, MockC.mock.calls[0].this === made);
fails(() => MockC());
show(new (mock.fn(class extends C {}))(1).m(2));

const c = new C(1);
const m = mock.method(c, 'm');
show(c.m(2), m.mock.calls.length, Object.getOwnPropertyDescriptor(c, 'm'));
m.mock.restore();
show(Object.getOwnPropertyDescriptor(c, 'm'), c.m(2));
mock.method(C.prototype, 'm', function(x) { return `mocked ${this.a} ${x}`; });
mock.method(C, 's', () => 'S');
show(new C(3).m(4), C.s());
mock.restoreAll();
show(new C(3).m(4), C.s());

const getter = mock.getter(C.prototype, 'g', () => 'G');
show(c.g, getter.mock.callCount());
getter.mock.restore();
const setter = mock.setter(C.prototype, 'g', function(v) { this.kept = `${v}!`; });
c.g = 1;
show(c.g, setter.mock.calls[0].arguments);
mock.reset();
c.g = 2;
show(c.g);

const o = { p: 1, get q() { return 2; } };
const p = mock.property(o, 'p', 10);
show(o.p, p.mock.accesses.map((a) => [a.type, a.value, a.stack instanceof Error]), p.mock.accessCount());
o.p = 5;
show(o.p, p.mock.accessCount());
p.mock.mockImplementation(7);
p.mock.mockImplementationOnce(8);
show(o.p, o.p);
p.mock.resetAccesses();
show(p.mock.accessCount());
p.mock.restore();
show(o.p, o);

const symbol = Symbol('s');
const parts = { [symbol]() { return 1; }, inner: { b() { return 1; } } };
mock.method(parts, symbol, () => 2);
mock.method(parts.inner, 'b', () => 3, { times: 1 });
show(parts[symbol](), parts.inner.b(), parts.inner.b());
const below = Object.create({ z() { return 'z'; } });
mock.method(below, 'z', () => 'mocked');
show(below.z(), Object.hasOwn(below, 'z'));
mock.restoreAll();
show(below.z(), Object.hasOwn(below, 'z'), parts.inner.b());
// (node does not put back a method whose name is a symbol; ep9 does)

for (const bad of [null, 1, 'a', {}]) {
  fails(() => mock.fn(bad));
  fails(() => mock.fn(() => {}, bad));
  fails(() => mock.fn(() => {}, () => {}, bad));
  fails(() => mock.method(bad, 'm'));
  fails(() => mock.method({ m() {} }, bad));
  fails(() => mock.method({ m() {} }, 'm', { times: bad }));
  fails(() => mock.property(bad, 'm'));
  fails(() => mock.fn().mock.mockImplementation(bad));
}
fails(() => mock.method({ m() {} }, 'm', { getter: true, setter: true }));
fails(() => mock.getter({ get a() { return 1; } }, 'a', { getter: false }));
fails(() => mock.method(Object.freeze({ k() {} }), 'k'));
fails(() => mock.property({}, 'a'));

const later = mock.fn(async () => { throw new Error('later'); });
later().catch((e) => { show(e.message, later.mock.calls[0].error, later.mock.calls[0].result instanceof Promise); });
