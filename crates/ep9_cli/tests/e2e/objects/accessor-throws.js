// stress-every: 20
// An accessor that throws outside every `try` of a function that Rust called: the error leaves the function, and
// no handler of it may take the error, also not the one of a `try` at its start. Then strings, symbols and
// numbers as the receiver: a sloppy accessor gets an object, a strict one the value itself. Then a prototype in
// dictionary mode (`t1_shared.rs` of ep9_cli runs this program in T1 code too).
const fail = (what) => { throw new Error(what); };
const pair = (get, set) => Object.defineProperty({}, 'x', { get, set });
const kinds = {
  value: { x: 1 },
  getter: pair(() => fail('get'), () => fail('set')),
  bound: pair(function () { fail('bound get'); }.bind(1), function () { fail('bound set'); }.bind(1)),
  klass: pair(class { }, class { }),
  proxy: new Proxy({}, { get() { fail('trap'); }, set() { fail('trap'); } }),
  frozen: Object.freeze({ x: 2 }),
  none: undefined,
};
const fine = { x: 1 };
const first = [
  function load(o) { 'use strict'; try { fine.x; fine.x; } catch (e) { return 'WRONG ' + e.message; } return o.x; },
  function star(o) { 'use strict'; try { fine.x; fine.x; } catch (e) { return 'WRONG ' + e.message; } const v = o.x; return v; },
  function store(o) { 'use strict'; try { fine.x; fine.x; } catch (e) { return 'WRONG ' + e.message; } o.x = 5; return 'done'; },
  function both(o) { 'use strict'; try { fine.x; } catch (e) { return 'WRONG ' + e.message; } const v = o.x; try { fine.x; } catch (e) { return 'WRONG ' + e.message; } return v; },
];
const callers = [(f, o) => [o].map(f)[0], (f, o) => Array.from([o], f)[0], (f, o) => 'a'.replace('a', () => f(o)), (f, o) => Reflect.apply(f, undefined, [o]), (f, o) => JSON.parse(JSON.stringify({ toJSON() { return String(f(o)); } }))];
for (const f of first) {
  const seen = new Set();
  for (let i = 0; i < 6; i++) for (const call of callers) for (const [name, o] of Object.entries(kinds)) {
    let r; try { r = String(call(f, o)); } catch (e) { r = 'threw ' + (e instanceof TypeError ? 'TypeError' : e.message); }
    seen.add(name + ' ' + r);
  }
  print(f.name, [...seen].join(', '));
}

// The same inside of a `try`: the handler of the function itself gets the error. A site knows an accessor once a call
// of it came back, so each kind comes after one with the same shape that does not throw. One more kind is a class
// that has run as a constructor: a call of it throws all the same.
class Made { constructor() { this.y = 1; } }
for (let i = 0; i < 20; i++) new Made();
const message = (e) => 'caught ' + (e instanceof TypeError ? 'TypeError' : e.message);
const good = pair(() => 7, () => { }), more = { ...kinds, host: pair(Object.getOwnPropertyDescriptor(Map.prototype, 'size').get, Map.prototype.set), made: pair(Made, Made) };
const inside = { load: 'v = o.x;', store: 'o.x = 5; v = "done";', both: 'v = o.x; o.x = v; v = "done " + v;' };
for (const [name, text] of Object.entries(inside)) {
  const f = new Function('o', 'message', `'use strict'; let v = 'none'; try { ${text} } catch (e) { v = message(e); } return v;`), seen = new Set();
  for (let i = 0; i < 30; i++) for (const [kind, o] of Object.entries(more)) { seen.add('good ' + f(good, message)); seen.add(kind + ' ' + f(o, message)); }
  print(name, 'inside', [...seen].join(', '));
}

// The receiver of an accessor of a primitive value.
const what = (v) => typeof v + ' ' + String(v.valueOf());
let got;
const sloppy = { get: new Function('what', 'return function () { return what(this); }')(what), set: new Function('what', 'put', 'return function (v) { put(what(this)); }')(what, (v) => { got = v; }) };
const strict = { get() { 'use strict'; return what(this); }, set(v) { 'use strict'; got = what(this); } };
const read = (v) => v.zz, write = (v) => { 'use strict'; got = 'none'; v.zz = 1; return got; };
for (const [mode, d] of Object.entries({ sloppy, strict })) for (const [C, values] of [[String, ['', 'abc', 'b' + 1]], [Symbol, [Symbol.iterator, Symbol('s')]], [Number, [1, 1.5]]]) {
  Object.defineProperty(C.prototype, 'zz', { ...d, configurable: true });
  const seen = new Set();
  // One site with one kind of value, then the shared one.
  const own = [new Function('v', 'return v.zz;'), read, write];
  for (let i = 0; i < 12; i++) for (const v of values) for (const f of own) seen.add(f(v));
  print(mode, C.name, [...seen].join(', '));
  delete C.prototype.zz;
}

// Strings, symbols and BigInts at one site, each kind with an accessor of its own. (They all have no shape.)
const tag = (name) => ({ get() { 'use strict'; return name + ' ' + typeof this; }, configurable: true });
for (const C of [String, Symbol, BigInt]) Object.defineProperty(C.prototype, 'zz', tag(C.name));
const mixed = new Set(), star = (v) => { const t = v.zz; return t; }, bare = (v) => v.zz;
for (let i = 0; i < 40; i++) for (const v of i % 4 < 3 ? ['a', 'b' + i] : ['c', Symbol('s'), 5n, 'd', Symbol.iterator]) for (const f of [star, bare]) mixed.add(f.name + ' ' + typeof v + ' ' + f(v));
print('mixed', [...mixed].join(', '));
for (const C of [String, Symbol, BigInt]) delete C.prototype.zz;

// A prototype in dictionary mode: its property is a value, a method, a getter, another value, then none.
const table = {}; for (let i = 0; i < 40; i++) table['d' + i] = i; for (let i = 0; i < 30; i++) delete table['d' + i];
const above = Object.create(table), under = [Object.create(table), Object.create(above), Object.assign(Object.create(table), { own: 1 })];
const plain = (o) => o.k, starred = (o) => { const v = o.k; return v; }, called = (o) => o.m();
table.m = function () { return 'm' + under.indexOf(this); };
const states = [() => { table.k = 'value'; }, () => { table.k = 'changed'; }, () => { Object.defineProperty(table, 'k', { get() { return 'getter ' + under.indexOf(this); }, configurable: true }); }, () => { delete table.k; table.k = 0; }, () => { above.k = 'above'; }, () => { delete above.k; }, () => { delete table.k; }];
for (const [i, step] of states.entries()) {
  step(); const seen = new Set();
  for (let n = 0; n < 30; n++) for (const o of under) for (const f of [plain, starred, called]) seen.add(f.name + ' ' + String(f(o)));
  print('table', i, [...seen].join(', '));
}
