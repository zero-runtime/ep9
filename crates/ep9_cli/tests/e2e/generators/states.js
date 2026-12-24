// A running and a finished generator, return and throw through finally, the prototype of a new
// generator.
const L = (...a) => print(a.map(x => typeof x === 'object' && x ? JSON.stringify(x) : String(x)).join(' '));
const step = (it, m, v) => { try { const r = it[m](v); L(m, r.value, r.done); } catch (e) { L(m, 'threw', e instanceof Error ? e.name + ': ' + e.message : e); } };
let me;
function* self() { for (const m of ['next', 'return', 'throw']) step(me, m, 1); yield 'ok'; try { yield 'x'; } finally { step(me, 'next'); } }
me = self(); step(me, 'next'); step(me, 'next'); step(me, 'return', 7); step(me, 'next');
function* t() { try { yield 1; } finally { return 'over'; } }
for (const m of ['return', 'throw']) { const i = t(); step(i, 'next'); step(i, m, 5); step(i, m, 6); }
function* u() { l: for (;;) { try { yield 1; } finally { break l; } } yield 'on'; }
{ const i = u(); step(i, 'next'); step(i, 'throw', 5); step(i, 'return', 6); }
function* v() { try { try { yield 1; } finally { yield 2; throw 'in'; } } catch (e) { yield e; } finally { yield 4; } return 5; }
{ const i = v(); step(i, 'next'); step(i, 'return', 8); step(i, 'next'); step(i, 'next'); step(i, 'next'); step(i, 'next'); }
for (const m of ['next', 'return', 'throw']) for (const bad of [undefined, 1, {}, [], function* () {}, (async function* () {})()]) { try { (function* () {}).prototype.__proto__[m].call(bad); } catch (e) { L(m, e instanceof TypeError); } }
// `prototype` of the function: made by the first call, replaced, not an object.
function* p() { yield 1; }
const a = p(); L(Object.getPrototypeOf(a) === p.prototype, Object.getPrototypeOf(p.prototype) === Object.getPrototypeOf(self.prototype));
const np = Object.create(p.prototype, { x: { value: 3 } }); p.prototype = np; L(p().x, a.x, [...p()]);
p.prototype = null; L(Object.getPrototypeOf(p()) === Object.getPrototypeOf(self.prototype)); p.prototype = 5; L([...p()], p().x);
p.prototype = function () {}; L(typeof p().call, Object.prototype.toString.call(self())); try { p.prototype = {}; L([...p()]); } catch (e) { L(e.name); }
function* q() { yield 1; } Object.defineProperty(q, 'prototype', { value: { __proto__: self.prototype, z: 1 }, writable: false }); Object.freeze(q); L(q().z, [...q()]);
q.k = 1; const Q = Object.setPrototypeOf(function* () { yield 2; }, null); L(Object.getPrototypeOf(Q()) === Q.prototype);
// Two closures of one function, resumed in turn.
const mk = k => function* (a) { for (let i = 0; i < 3; i++) yield [k, a, i].join(); }; const g1 = mk('A')(1), g2 = mk('B')(2);
L(g1.next().value, g2.next().value, g1.next().value, g2.next().value, g1.next().value, g2.return(3).value, g1.next().done);
