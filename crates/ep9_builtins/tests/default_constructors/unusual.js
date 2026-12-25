class A { constructor(...a) { this.v = a.join(); this.t = new.target.name; } }
const say = (o) => o.v + ' ' + o.t + ' ' + Object.keys(o); const t = (f) => { try { return f(); } catch (e) { return e.name; } };
const bound = A.bind(null, "b"); bound.prototype = A.prototype; const traps = []; const P = new Proxy(A, { construct(T, l, n) { traps.push(n.name); return Reflect.construct(T, l, n); }, get(o, k) { traps.push(String(k)); return o[k]; } });
class BP extends P {} class CP extends BP {} class DP extends CP { d = 1; } class BB extends bound {} class CB extends BB { c = 1; }
class R {} class S extends R {} Object.setPrototypeOf(R, { m() {} }.m); class U extends A {} class W extends U {} Object.setPrototypeOf(U, { m() {} }.m);
for (let i = 0; i < 3; i++) {
  print(say(new BP(i)), say(new CP(i, 1)), say(new DP(i)), say(new BB(i)), say(new CB(i)), traps.splice(0).join());
  print(t(() => new S(i)) instanceof S, t(() => new U(i)), t(() => new W(i)), t(() => Reflect.construct(W, [i])), t(() => new (W.bind(null, 1))()));
}
class F extends A { f = this.v; } class G extends F {} class H extends G { h = 2; } class M extends Map { m = this.size; } class N extends Map {} const kv = [[1, 2]];
const FB = F.bind(null, 'x'), GB = G.bind(null), NB = N.bind(null, kv), MB = M.bind(null, kv);
for (let i = 0; i < 3; i++) {
  print(say(Reflect.construct(F, [i])), say(Reflect.construct(G, [i, 1])), say(Reflect.construct(H, [i], F)), Reflect.construct(M, [kv]).m, Reflect.construct(N, [kv]).get(1), Reflect.construct(N, [], Array) instanceof Array);
  print(say(new FB(i)), say(new GB(i)), new NB().size, new MB().m, say(Reflect.construct(BP, [i])), say(new (CP.bind(null, 8))(i)), t(() => Reflect.construct(N, [5])), t(() => new (M.bind(null, 5))()));
  traps.length = 0;
}
// A `prototype` that changes between 2 constructs of 1 site, and in an argument of the construct.
function Q(a) { this.a = a; } const protos = [{ p: 0 }, { p: 1 }, null, 7]; const q = (x) => new Q(x);
let got = ''; for (let i = 0; i < 24; i++) { Q.prototype = protos[i & 3]; const o = q(i); got += (o.p ?? (Object.getPrototypeOf(o) === Object.prototype ? 'o' : '?')) + ''; } print(got);
got = ''; for (let i = 0; i < 12; i++) { Q.prototype = protos[0]; const o = q((Q.prototype = protos[i & 1], i)), n = new Q((Q.prototype = protos[1], i)); got += o.p + '' + n.p; } print(got);
