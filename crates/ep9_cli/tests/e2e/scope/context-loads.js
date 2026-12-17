// The loads and the tests of the accumulator that read no feedback (T1 S6 head 2): constants,
// context slots at depth 0 to 3, the hole check, `!`, the null and undefined tests, ToNumeric.
// `t1_ic.rs` of ep9_tier runs this program too. 1 line per function.
function consts(i) {
  if (i === 0) return 'abc';
  if (i === 1) return 1.5;
  if (i === 2) return 4294967296;
  if (i === 3) return -0.25;
  return i + 'xyz';
}
// Context slots: written before and after the closures are made, read at each depth.
function outer(a, b) {
  let x = a; const y = b; let n = 0;
  function bump() { n++; return n; }
  function mid(p) {
    let q = p; const z = 'z' + p;
    function here() { const w = z; return w + q; }
    function up1() { return [x, y, q, z, n].join(); }
    function deep(r) {
      let s = r;
      return function (t) {
        let u = t;
        return function () { u = u + 1; const v = x; return [v, y, q, s, u, n].join(); };
      };
    }
    return { here, up1, deep, setq(v) { q = v; } };
  }
  return { bump, mid, setx(v) { x = v; } };
}
function contexts(a, b) {
  const o = outer(a, b), m = o.mid(b), d = m.deep(a), f = d(1), g = d(10);
  const r = [o.bump(), m.here(), m.up1(), f(), g(), f()];
  o.setx(b); m.setq(a); o.bump();
  r.push(m.here(), m.up1(), f(), g());
  return r.join(' ');
}
// A slot of a block context per turn of a loop, and 40 slots in 1 context.
function turns(a) {
  const fs = [];
  for (let i = 0; i < 4; i++) { let k = i + '/' + a; fs.push(() => k + i); }
  return fs.map((f) => f() + f()).join();
}
function wide(a) {
  let s0 = a, s1 = 1, s2 = 2, s3 = 3, s4 = 4, s5 = 5, s6 = 6, s7 = 7, s8 = 8, s9 = 9;
  const get = () => { s9 = s9 + 1; return '' + s0 + s1 + s2 + s3 + s4 + s5 + s6 + s7 + s8 + s9; };
  return get() + get();
}
// The hole check: a read before and after the declaration.
function tdz(a) {
  const read = () => late;
  const go = () => { try { return 'v' + read(); } catch (e) { return 'throws ' + (e.name === 'ReferenceError'); } };
  const r = [go(), go()];
  let late = a;
  r.push(go());
  late = 1;
  r.push(go(), late);
  return r.join();
}
function own(a) { try { if (a) return 'v' + typeof here; } catch (e) { return 'throws'; } let here = 1; return here; }
function not(a) { return !a; }
function notnot(a) { return !!a; }
function nnn(a) { return !!!a; }
function isnull(a) { return a === null; }
function isundef(a) { return a === undefined; }
function notnull(a) { return a !== null; }
function notundef(a) { return a !== undefined; }
function nullish(a) { return a == null; }
function notnullish(a) { return a != null; }
function nullstrict(a, b) { return !(a === null) && !(b === undefined); }
function jnot(a) { if (!a) return 1; return 2; }
function jnull(a) { if (a === null) return 1; return 2; }
function jundef(a) { if (a !== undefined) return 1; return 2; }
function jnullish(a) { if (a == null) return 1; return 2; }
function jnotnot(a) { let n = 0; while (!(a === null)) { n++; a = n < 3 ? a : null; } return n; }
function coalesce(a) { return a ?? 'other'; }
function chain(a) { return a?.length; }
function voids(a) { const r = a === void 0; return r ? 'void' : 'not void'; }
function plus(a) { return +a; }
function post(a) { const b = a++; return b + '/' + a; }
function postdec(a) { const b = a--; return typeof b + a; }
function cmpnot(a) { return !(a < 5); }
function show(v) { return typeof v === 'number' ? (Object.is(v, -0) ? '-0' : String(v)) : typeof v + ' ' + String(v); }
function run(f, a, b) { try { return show(f(a, b)); } catch (e) { return 'throws'; } }
const FS = [contexts, turns, wide, tdz, own, not, notnot, nnn, isnull, isundef, notnull, notundef,
  nullish, notnullish, nullstrict, jnot, jnull, jundef, jnullish, jnotnot, coalesce, chain, voids,
  plus, post, postdec, cmpnot];
const V = [0, 1, -7, 2147483647, -0, 0.5, NaN, '', 'x1', null, undefined, true, false,
  { valueOf() { return 3; }, toString() { return 'obj'; } }];
let out = 'consts: ' + [0, 1, 2, 3, 4, 0, 1, 2, 3, 4].map(consts).join() + '\n';
for (const f of FS) out += f.name + ': ' + V.map((a, i) => run(f, a, V[V.length - 1 - i])).join(' | ') + '\n';
print(out.trimEnd());
