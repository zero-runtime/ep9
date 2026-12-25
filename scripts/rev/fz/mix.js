'use strict';
const out = [];
function log(x) { out.push(String(x)); }
class Acc { #v = 0; constructor(k) { this.k = k; } add(x) { this.#v = (this.#v + x * this.k) | 0; return this; } get v() { return this.#v; } set v(x) { this.#v = x; } get kk() { return this.k; } }
class Der extends Acc { constructor(k) { super(k + 1); this.z = [k]; } add(x) { super.add(x); this.z.push(x & 7); if (this.z.length > 9) this.z.length = 1; return this; } }
function* gen(n) { let i = 0; try { while (i < n) { const got = yield i++; if (got) i += got; } } finally { log('fin' + i); } return i; }
async function aw(n) { let s = 0; for (let i = 0; i < n; i++) { s += await i; if (i === 3) { try { await rej(i); } catch (e) { s += e.message.length; } } } return s; }
async function rej(i) { await null; throw new Error('r' + i); }
async function* ag(n) { for (let i = 0; i < n; i++) { yield i * 2; } }
function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
function thrower(d) { if (d === 0) throw new TypeError('deep'); try { thrower(d - 1); } finally { cnt++; } }
let cnt = 0;
function cbs() { const a = [5, 3, 9, 1]; const m = a.map((x) => x * 2).filter((x) => { return x > 2; }); a.sort((p, q) => p - q); return m.concat(a).reduce((p, c) => { const t = p + c; return t; }, 0); }
function calls() { const f = (x) => (x + 1) | 0; let n = 0; for (let i = 0; i < 3000; i++) { n = f(n); n = f(n); f(1); f(2); f(3); n = f(f(n)); } return n; }
function sw(x) { switch (x % 4) { case 0: { let q = x; return q; } case 1: x++; case 2: return x; default: return -x; } }
function dstr({ a, b: [c, ...d], ...r }, e = c + 1) { return a + c + d.length + Object.keys(r).length + e; }
async function main(R) {
  for (let r = 0; r < R; r++) {
    const d = new Der(r); for (let i = 0; i < 200; i++) { d.add(i); d.v = d.v + d.kk; } log(d.v + ':' + d.z.join(''));
    const g = gen(12); let s = 0; for (let x = g.next(); !x.done; x = g.next(x.value === 4 ? 2 : 0)) s += x.value; log(s); for (const x of gen(9)) { if (x > 3) break; }
    log(await aw(8)); let t = 0; for await (const x of ag(5)) t += x; log(t);
    log(fib(13)); try { thrower(6); } catch (e) { log(e.name + cnt); }
    log(cbs()); log(calls()); let z = 0; for (let i = 0; i < 40; i++) z += sw(i); log(z);
    log(dstr({ a: r, b: [1, 2, 3], x: 1, y: 2 })); log((0, eval)('(function(){ let q = ' + r + '; for (let i = 0; i < 5; i++) { q += i; } return q; })()'));
    if (r % 100 === 0) { const { promise, resolve } = Promise.withResolvers(); setTimeout(resolve, 0, r); log(await promise); }
  }
}
main(+process.argv[2] || 6).then(() => { let h = 0; for (const l of out) for (let i = 0; i < l.length; i++) h = (h * 31 + l.charCodeAt(i)) | 0; console.log(out.length, h, out.slice(0, 14).join(',')); });
