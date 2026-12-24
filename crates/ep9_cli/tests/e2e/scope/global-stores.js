// Stores to global names (the inline StaGlobal of T1) with their misses. `t1_shared.rs` of ep9_tier
// runs this program too. 1 line per step, each store 3 times.
var v = 1, o = null;
let l = 3;
const c = 'c';
function putV(x) { v = x; return v; }
function putO(x) { o = x; return o; }
function putL(x) { l = x; return l; }
function putC(x) { c = x; return c; }
function putLate(x) { late = x; return late; }
function putNew(x) { made = x; return made; }
function putStrict(x) { 'use strict'; strictly = x; return strictly; }
function show(f, x) {
    try { const r = f(x); return typeof r === 'object' && r !== null ? 'object ' + r.n : typeof r + ' ' + r; }
    catch (e) { return 'throws ' + (e.name === 'ReferenceError'); }
}
let out = '';
const values = [7, -1, 2.5, 'text', true, null, undefined];
function step(name) {
    const r = [];
    for (const f of [putV, putO, putL, putC, putLate, putNew, putStrict]) {
        for (let i = 0; i < 3; i++) r.push(show(f, values[i]));
        for (const x of values) r.push(show(f, x));
        r.push(show(f, { n: name.length }));
    }
    out += name + ': ' + r.join(' | ') + ' ; ' + [typeof v, typeof o, typeof l, c].join() + '\n';
}
step('start');
step('warm');
let late = 'late'; step('the end of the TDZ');
this.strictly = 0; step('a new property of the global object');
Object.defineProperty(this, 'made', { value: 'fixed', writable: false, configurable: true }); step('a fixed value');
let set = 0;
Object.defineProperty(this, 'made', { get() { return set; }, set(x) { set = 'set ' + typeof x; }, configurable: true }); step('an accessor');
delete this.made; step('a deleted property');
for (let i = 0; i < 40; i++) this['g' + i] = i;
step('40 more properties');
// Old bindings with new cells: each store needs the barrier.
let sum = 0;
for (let i = 0; i < 300; i++) { putO({ n: i }); putL([i]); putV('s' + i); sum += o.n + l[0] + v.length; }
out += sum + '\n';
print(out.trimEnd());
