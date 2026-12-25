let sink = 0;
const W = +process.argv[2] || 0;
const id = async (x) => x;
const aw = async (x) => { const y = await x; return y + 1; };
async function two(a) { const p = await aw(a); const q = await id(p); return p + q; }
async function* ag(n) { for (let i = 0; i < n; i++) { const got = yield i; sink += got ? 1 : 0; } }
function* g(n) { try { for (let i = 0; i < n; i++) { const r = yield i; sink += r | 0; } } finally { sink++; } }
function* outer(n) { const r = yield* g(n); return r; }
class It { constructor(n) { this.n = n; } [Symbol.iterator]() { let i = 0; const n = this.n; return { next() { i++; return { done: i > n, value: i }; }, return() { sink++; return {}; } }; } }
class Aw { constructor(v) { this.v = v; } then(ok) { ok(this.v); } }
const thrower = async () => { throw new Error('x'); };
const acc = { get a() { return this._a ?? 1; }, set a(v) { this._a = v; } };
class St { static #c = 0; static inc() { St.#c++; return St.#c; } static { this.k = 1; } accessorish = () => this.k2; k2 = sink * 0; }
const cb = (e, ok) => { ok(e); };
async function work() {
  sink += await two(1);
  for await (const v of ag(2)) { sink += v; }
  for (const v of outer(2)) { sink += v; }
  for (const v of new It(3)) { if (v === 2) break; sink += v; }
  const [a, ...b] = new It(3);
  sink += a + b.length;
  sink += await new Aw(3);
  try { await thrower(); } catch (e) { sink += e.message.length; }
  sink += await thrower().catch((e) => 1).then((x) => x + 1).finally(() => { sink++; });
  sink += (await Promise.all([id(1), aw(2), 3])).length;
  acc.a = acc.a * 1;
  St.inc();
  sink += new St().accessorish();
  await new Promise((ok) => { cb(1, ok); });
  const m = new Map([[1, 2], [3, 4]]);
  for (const [k, v] of m) { sink += k * v; }
  sink += [..."ab"].map((c, i) => c + i).join('').length;
  sink += [1, 2, 3].flatMap((x) => [x, x]).some((x) => x > 2) ? 1 : 0;
}
(async () => {
  for (let i = 0; i < W; i++) await work();
  debugger;
  await work();
  await null;
  debugger;
  console.log('done', sink > 0);
})();
