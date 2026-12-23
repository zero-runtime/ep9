// stress-every: 7
// Each way through the class field initializer: base and derived classes, no initializer, a throw, a
// construct of the class in its own initializer, a constructor that returns another object
// (`t1_shared.rs` of ep9_cli runs this program too).
let out = [];
const show = (v) => typeof v + ':' + String(v);
const rec = (f) => { let r; try { r = show(f()); } catch (e) { r = 'throws ' + (e && e.name || e); } out.push(r); };
const row = (name) => { let h = 0; const all = out.join('|'); for (let i = 0; i < all.length; i++) h = (h * 31 + all.charCodeAt(i)) | 0; print(name, out.length, h, out.slice(-2).join(' ')); out = []; };

let n = 0;
const ev = (k) => { out.push('e' + k); return n++; };
class A {
  a = ev('a'); ['b' + 1] = ev('b'); #p = this.a; c = () => this.a + this.#p;
  constructor(q = ev('q')) { this.q = q; ev('body'); }
}
class B extends A { f = this.a; constructor(t) { ev('pre'); const s = super(ev('arg')); this.same = s === this; } h = { big: [1, 2].map((x) => x * this.f) }; }
class C extends B { constructor(...r) { super(...r); } i = (gc(), 7); }
class D extends C {}
for (let i = 0; i < 25; i++) {
  rec(() => JSON.stringify(new A())); rec(() => { const b = new B(); return b.c() + JSON.stringify(b); });
  rec(() => JSON.stringify(new C(1))); rec(() => JSON.stringify(new D(2)));
}
row('order');
class None {} class Some extends None { x = 1; } class Again extends Some {} class Last extends Again { y = this.x + 1; }
for (let i = 0; i < 25; i++) rec(() => JSON.stringify([new None(), new Some(), new Again(), new Last()]));
row('none');
class R { constructor(o) { return o; } }
class PX extends R { x = 1; #y = 2; static y(o) { return o.#y; } }
for (let i = 0; i < 15; i++) {
  rec(() => { const t = {}; new PX(new Proxy(t, {})); return t.x; });
  rec(() => { new PX(Object.freeze({})); });
  rec(() => { const a = []; new PX(a); return a.x + PX.y(a); });
}
row('other objects');
class Th { x = 1; y = (() => { if (n++ % 3 === 0) throw 'f' + (n % 4); return 1; })(); constructor() { this.z = 1; } }
const mk = () => { try { return JSON.stringify(new Th()); } catch (e) { return 'caught ' + e; } };
for (let i = 0; i < 25; i++) { rec(mk); rec(() => JSON.stringify(new Th())); }
row('throws');
class Re { static c = 0; v = Re.c++ < 3 ? new Re() : null; w = 1; constructor() { this.u = Re.c; } }
for (let i = 0; i < 15; i++) { Re.c = 0; rec(() => JSON.stringify(new Re())); }
row('itself');
class Ev extends A { constructor() { eval('super()'); this.k = 1; } m = 5; }
class Ar extends A { constructor() { const f = () => super(); f(); } m = 6; }
for (let i = 0; i < 12; i++) { rec(() => JSON.stringify(new Ev())); rec(() => JSON.stringify(new Ar())); rec(() => Reflect.construct(A, [], Map) instanceof Map); }
row('other calls');
