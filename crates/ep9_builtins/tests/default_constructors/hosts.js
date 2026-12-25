class M extends Map {} class M2 extends M {} class S extends Set {} class R extends Array {} class R2 extends R {}
class X extends TypeError {} class X2 extends X {} class Q extends Promise {} class O extends Object {} class O2 extends O {}
class F extends Boolean {} class M3 extends M2 { size2 = this.size; tag = new.target; }
for (let i = 0; i < 3; i++) {
  const m = new M2([[1, 2], [3, 4]]), s = new S([1, 1, 2]), r = new R2(1, 2, 3), l = new R2(4), x = new X2('msg', { cause: i }), m3 = new M3([[1, 1]]);
  print(m.size, m.get(3), m instanceof M, s.size, r.length, r.join(), l.length, x.name, x.message, x.cause, x instanceof X, Object.getPrototypeOf(x) === X2.prototype, m3.size, m3.size2, m3.tag);
  print(new Q((f) => f(1)) instanceof Promise, Object.getPrototypeOf(new O2(5)) === O2.prototype, new F(i).valueOf(), new M(...[[[5, 6]]]).get(5), r.map((v) => v) instanceof R2);
}
for (const f of [() => new M(5), () => new Q(1), () => new R2(-1), () => M2(), () => new M2({ [Symbol.iterator]() { throw new RangeError('it'); } })]) try { f(); print('no error'); } catch (e) { print(e.name); }
