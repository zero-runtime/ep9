var g1 = 1;
function ev(i) {
  if (i % 7 === 6) eval('var g1 = 5');
  var a = i;
  return a;
}
function wi(o, i) {
  with (o) {
    var b = i;
  }
  return b;
}
function mk(k) { let z = k; return function inner(i) { let q = z + i; return q; }; }
const fs = [mk(1), mk(100), mk(1000)];
class Pv { #p; constructor(v) { this.#p = v; } t(i) { const r = this.#p + i; return r; } }
class Pw { #q; #p; constructor(v) { this.#p = v; this.#q = -v; } t(i) { const r = this.#p + i; return r; } }
const ps = [new Pv(1), new Pv(50), new Pw(3)];
function late(i) { if (i > 300) globalThis.lateG = i; let c = i; return c; }
function shad(i) { let r = 0; for (let j = 0; j < 2; j++) { r += j; { let i = j * 10; r += i; } } return r; }
let n = 0;
for (let i = 0; i < 400; i++) { n += ev(i) + wi(i % 5 === 4 ? { g1: 7 } : {}, i) + fs[i % 3](i) + ps[i % 3].t(i) + late(i) + shad(i); }
console.log(n);
