// Object literal methods, getters and setters, and pattern holes (DEPS-BUMP-4, the oxc 0.163.0
// port: an object method, getter or setter is its own property kind there, and a hole in an
// array pattern or array assignment target is its own node). Each line: what the literal or the
// pattern gives (own keys in order, names, source text, values).
function keys(o) {
  return Reflect.ownKeys(o).map(String).join(" ");
}
function kind(o, k) {
  var d = Object.getOwnPropertyDescriptor(o, k);
  if ("value" in d) return typeof d.value === "function" ? "method" : "value";
  return (d.get ? "get" : "") + (d.set ? "set" : "");
}

// Methods among plain properties with static keys (the literal shape), then a getter.
var plain = {
  a: 1,
  m() { return this.a + 1; },
  b: 2,
  "s"() { return "s"; },
  1() { return "one"; },
  get g() { return this.b * 10; },
  c: 3,
};
print("plain keys", keys(plain));
print("plain kinds", Reflect.ownKeys(plain).map(function (k) { return kind(plain, k); }).join(" "));
print("plain calls", plain.m(), plain.s(), plain[1](), plain.g);
print("plain names", plain.m.name, plain.s.name, plain[1].name);
print("plain text", plain.m.toString());
print("plain text 2", plain.s.toString(), "|", plain[1].toString());
print("not a constructor", plain.m.prototype, (function () {
  try { new plain.m(); return "made"; } catch (e) { return e.constructor.name; }
})());

// Computed keys: a method, a getter and a setter.
var k = "dyn";
var store = [];
var comp = {
  [k]() { return "dyn"; },
  [k + "2"]: 5,
  get [k + "G"]() { return "got"; },
  set [k + "G"](v) { store.push(v); },
  [Symbol.iterator]() { return [1, 2][Symbol.iterator](); },
};
comp.dynG = 7;
print("computed keys", keys(comp));
print("computed calls", comp.dyn(), comp.dyn2, comp.dynG, store.join(","), [...comp].join(","));
print("computed names", comp.dyn.name, comp[Symbol.iterator].name);
var gs = Object.getOwnPropertyDescriptor(comp, "dynG");
print("accessor names", gs.get.name, gs.set.name);
print("accessor text", gs.get.toString(), "|", gs.set.toString());

// Static getter and setter pair, and a later plain key of the same name.
var acc = {
  get x() { return "gx"; },
  set x(v) { this._x = v; },
  get "y z"() { return 1; },
};
acc.x = 4;
print("accessor", acc.x, acc._x, acc["y z"], kind(acc, "x"), kind(acc, "y z"));
var gd = Object.getOwnPropertyDescriptor(acc, "y z");
print("accessor static names", Object.getOwnPropertyDescriptor(acc, "x").get.name, gd.get.name);
var later = { m() { return 1; }, m: 2, get n() { return 3; }, n: 4, o: 5, o() { return 6; } };
print("later wins", later.m, later.n, later.o(), keys(later), kind(later, "o"));

// Generator and async methods, and `super` in a method (the home object).
var base = { hi() { return "base hi"; } };
var forms = {
  *gen() { yield 1; yield 2; },
  async am() { return "am"; },
  async *ag() { yield "ag"; },
  hi() { return "own and " + super.hi(); },
  __proto__: base,
  ["__proto__"]() { return "computed proto method"; },
};
print("generator", [...forms.gen()].join(","), forms.gen.name, forms.gen.toString());
print("async names", forms.am.name, forms.ag.name, forms.am.toString(), "|", forms.ag.toString());
print("super", forms.hi(), Object.getPrototypeOf(forms) === base, forms.__proto__ === base);
print("proto method", Object.getOwnPropertyNames(forms).join(" "));
var protoMethod = { __proto__() { return "own"; } };
print("__proto__ method", typeof protoMethod.__proto__, Object.getPrototypeOf(protoMethod) === Object.prototype,
  Object.getOwnPropertyNames(protoMethod).join(" "));

// A method in a nested literal and a method that returns a literal with a method.
var nest = { inner: { m() { return "inner"; } }, outer() { return { m() { return "made"; } }; } };
print("nested", nest.inner.m(), nest.outer().m(), nest.outer().m.name);

// Holes in patterns: binding patterns, assignment targets, parameters, nested and with rest.
var src = [1, 2, 3, 4, 5];
var [h1, , h3] = src;
const [, y] = src;
let [, , ...rest] = src;
var [, [, deep] = [0, "d"]] = [9];
print("binding holes", h1, h3, y, rest.join(","), deep);
var a1, a2, r2;
[a1, , a2] = src;
[, , , ...r2] = src;
print("assign holes", a1, a2, r2.join(","));
var o = {};
[, o.p, , o["q"]] = src;
print("assign member holes", o.p, o.q);
function params([, second], [, , third] = src) {
  return second + "/" + third;
}
print("param holes", params(["x", "y"]));
var [, , ] = src;
var [,] = [];
print("only holes", [, , ].length, keys([, "b", , "d"]));
var it = 0;
var counted = { [Symbol.iterator]() { return { next() { it++; return { done: it > 4, value: it }; } }; } };
var [, , c3] = counted;
print("hole steps", c3, it);
