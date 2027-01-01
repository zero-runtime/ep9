// The ways out of a table call of native code (`ep9_baseline`, `templates/piece.rs`): the result, a handler in
// the same frame, one in a caller, none; the same for a `throw` statement; a jump whose test the interpreter
// does; the frame of a getter, a setter and a field initializer, with a result and with a throw; a call and
// a construct that is no plain one; a callee that is a generator; the poll of a loop; the overflow of the stack.
const out = [];
function log(...x) { out.push(x.map(String).join(",")); }
function boom(k) { if (k > 2) throw { k }; return k; }
class G {
  a = boom(1); b = this.a + 1;
  constructor(x) { this.x = x; }
  get g() { return boom(this.x) + 0.5; }
  set g(v) { this.y = boom(v); }
  static make(x) { return new G(x); }
}
class Bad { z = boom(9); }
class H extends G { c = boom(this.x) * 2; constructor(x) { super(x); log("super", this.c); } }
function same(o, k) { try { return o.g + k; } catch (e) { return "same " + e.k + k; } }
function there(o, k) { return o.g + k; }
function caller(o, k) { try { return there(o, k); } catch (e) { return "caller " + e.k + k; } finally { log("f", k); } }
function put(o, v) { try { const r = (o.g = v); return r + ":" + o.y; } catch (e) { return "put " + e.k + ":" + o.y; } }
function step(a, b) { try { return [a, ...b].length; } catch (e) { return e.constructor.name; } }
function steps(a, b) { return [a, ...b].length; }
function outer(a, b) { try { return steps(a, b); } catch (e) { return "outer " + e.constructor.name; } }
function jump(x) { let r = ""; if (x) r += "t"; else r += "f"; while (!x) { r += "w"; x = 1n; } return x && r ? r : r + "z"; }
function bad(x) { return x < 1 ? "less" : "not less"; }
function tryBad(x) { try { return bad(x); } catch (e) { return "bad " + (e.k || e.constructor.name); } }
function deep(n) { return n === -1 ? 0 : 1 + deep(n + 1); }
function overflow() { try { return deep(0); } catch (e) { return e instanceof RangeError; } }
function* gen(n) { for (let i = 0; i < n; i++) yield i; }
function useGen(n) { let s = 0; const g = gen(n); for (let v = g.next(); !v.done; v = g.next()) s += v.value; for (const v of gen(n)) s += v; return s; }
function spread(f, a) { return f(...a) + f.apply(null, a) + new G(...a).x; }
function many(a, b, c, d, e, f) { return a + b + c + d + e + (f === undefined ? 100 : f); }
function made(C) { try { return new C(5).x; } catch (e) { return "made " + (e.k || e.constructor.name); } }
function wrong(C) { try { return C(1); } catch (e) { return "wrong " + e.constructor.name; } }
function rethrow(o) { try { return there(o, 0); } catch (e) { throw { k: e.k + 1 }; } }
function twice(o) { try { return rethrow(o); } catch (e) { return "twice " + e.k; } }
function own(k) { let r = "own"; for (let i = 0; i < 3; i++) { try { if (i === k) throw i; r += i; } catch (e) { r += "c" + e; } finally { r += "f"; } } return r; }
function turns(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + i) & 1023; return s; }
function doubles(a, i, v) { a[i] = v; return a[i] + a.length; }
function look(o, k) { return o[k]; }
function sorted(a) { return a.sort((x, y) => boom(x - y > 0 ? 1 : 0) - 0.5).join(); }
const nums = [0.5, 1.5, 2.5], ints = [1, 2, 3], holes = [1, , 3], S = Symbol("s");
for (let i = 0; i < 12; i++) {
  const o = new G(i), h = i < 3 ? new H(i) : 0;
  log(same(o, i), caller(o, i), put(o, i), h && h.c);
  log(step(i, [1, 2]), step(i, null), outer(i, [i]), outer(i, undefined));
  log(jump(0), jump(1.5), jump(0n), jump(""), jump("s"), jump(NaN), jump(null), jump(o), jump(undefined), jump(S));
  log(tryBad(i / 3), tryBad(i ? "0.5" : {}), tryBad({ [Symbol.toPrimitive]() { return boom(i); } }), tryBad(S), tryBad(1n));
  log(useGen(i), spread((x, y) => x * 2 + (y || 0), [i, 2]), many(1, 2, i), many(1, 2, 3, 4, 5, i, 7), G.make(i).x);
  log(made(G), made(Bad), made(gen), wrong(G), wrong(boom), wrong(i), twice(o));
  log(doubles(nums, i % 3, i ? i / 4 : 7), doubles(ints, i % 3, i % 2 ? i : -0), doubles(holes, i % 4, "s" + i), look(nums, 9), look("abc", i), look({ [S]: i }, S));
  log(sorted([3, i, 1]), (() => { try { return sorted([{}, S]); } catch (e) { return e.constructor.name; } })());
  log(own(i));
  if (i % 6 === 0) log(overflow());
}
log("turns", turns(30000));
print(out.join("\n"));
print(out.length);
