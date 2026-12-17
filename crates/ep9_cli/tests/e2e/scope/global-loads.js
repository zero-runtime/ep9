// Global loads (the inline LdaGlobal of T1 S6 head 2) with their misses. `t1_ic.rs` of ep9_tier
// runs this program too. 1 line per step, each load 2 times.
var v = 1, w = 0.5;
let l = 3;
const c = 'c';
function fn() { return 7; }
function all() { return [v, w, l, c, fn(), typeof v, typeof l, typeof fn, typeof nowhere].join(); }
function tdz() { return late; }
function made() { return typeof later + ' ' + later; }
function show(f) { try { return f(); } catch (e) { return 'throws ' + (e.name === 'ReferenceError'); } }
let out = '';
function step(name) { out += name + ': ' + [all, tdz, made].map((f) => show(f) + ' ' + show(f)).join(' | ') + '\n'; }
step('start');
step('warm');
v = 'x'; w = 2; l = null; step('new values');
let late = 'late'; step('the end of the TDZ');
this.later = 5; step('a new property of the global object');
Object.defineProperty(this, 'later', { get() { return 'got'; }, configurable: true }); step('an accessor');
delete this.later; step('a deleted property');
for (let i = 0; i < 40; i++) this['g' + i] = i;
step('40 more properties');
v = 8; step('and a new value');
print(out.trimEnd());
