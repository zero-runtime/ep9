class A { constructor() { this.k = 'A'; } }
class A2 { constructor() { this.k = 'A2'; } }
class B extends A {}
class C extends B {}
function make() { try { const o = new C(1); return o.k + ' ' + (Object.getPrototypeOf(o) === C.prototype) + ' ' + Object.keys(o); } catch (e) { return e.name + ' ' + (e.message.length > 0); } }
const out = [];
for (const p of [A, A2, A, Object, Array, function F() { this.k = 'F'; }, function G() { return { k: 'G' }; }, () => 1, null, Function.prototype, { a: 1 }, Math.max, async function h() {}, new Proxy(A, {}), A.bind(), A2]) {
  Object.setPrototypeOf(B, p);
  for (let i = 0; i < 3; i++) out.push(make());
}
out.forEach((l, i) => { if (i % 3 === 0) print(l, out[i + 1] === l && out[i + 2] === l); });
