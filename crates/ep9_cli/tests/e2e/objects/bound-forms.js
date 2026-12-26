// stress-every: 7
// `bind` and calls of bound functions: what `bind` reads of its target can change between two calls, and a
// bound builtin gives what the builtin gives.
const out = [];
const show = (name, v) => out.push(name + " " + String(v));
const make = (f, ...a) => f.bind(null, ...a);
const about = (f) => { const d = (k) => JSON.stringify(Object.getOwnPropertyDescriptor(f, k)); return [d("length"), d("name")].join(" "); };

function one(a, b, c) { return [this === undefined || this === globalThis, a, b, c].join(); }
function two() {}
for (let i = 0; i < 3; i++) show("bind", [about(make(one)), about(make(one, 1)), about(make(one, 1, 2, 3, 4)), about(make(two)), about(make(make(one, 1)))]);
// The same function, and a function of the same shape, with other values.
Object.defineProperty(one, "length", { value: 9 }); show("another length", [about(make(one)), about(make(two)), about(make(one, 1))]);
Object.defineProperty(one, "name", { value: "uno" }); show("another name", [about(make(one)), about(make(two)), about(make(one))]);
Object.defineProperty(one, "length", { value: 2.5 }); show("a fraction", about(make(one)));
Object.defineProperty(one, "length", { value: "7" }); show("no number", about(make(one)));
Object.defineProperty(one, "length", { value: Infinity }); show("infinite", about(make(one)));
Object.defineProperty(one, "length", { value: -4 }); show("negative", about(make(one)));
Object.defineProperty(one, "name", { value: 5 }); show("the name is no string", about(make(one)));
Object.defineProperty(one, "name", { value: Symbol("s") }); show("a symbol", about(make(one)));
let reads = 0;
Object.defineProperty(one, "name", { get() { return "read" + ++reads; }, configurable: true }); show("a getter", [about(make(one)), about(make(one))]);
delete one.name; delete one.length; show("none", about(make(one)));
Object.setPrototypeOf(two, { of: "mine", bind: Function.prototype.bind }); show("a prototype", [make(two).of, two.bind(null).of, about(two.bind(1))]);

// The iterator of an array, as code for ES5 calls it.
function each(r, f) { let t = r[Symbol.iterator]; t = t.call(r); const next = t.next.bind(t); for (let s; !(s = next()).done; ) f(s.value); return next(); }
for (const a of [[], [1], [1, , 3], [1.5, "x", null], new Set([4, 5]), new Map([[1, 2]]), "ab", new Uint8Array([7, 8])]) {
  let s = ""; const end = each(a, (v) => (s += "<" + String(v) + ">")); show("each", s + JSON.stringify(end));
}
{
  const a = [1, 2, 3]; let s = ""; each(a, (v) => { s += v; if (a.length < 6) a.push(v * 2); }); show("it grows", s);
  const next = [1][Symbol.iterator]().next; show("wrong receivers", [{}, null, 5, new Map().entries()].map((t) => { try { return next.bind(t)(); } catch (e) { return e.name; } }));
  const g = [1, 2].values(), b = next.bind(g, "not", "used"); show("arguments", [JSON.stringify(b(1, 2, 3)), JSON.stringify(b()), JSON.stringify(b(4))]);
}

// Builtins with bound arguments and with those of the call, of each count.
const has = Object.prototype.hasOwnProperty, slice = Array.prototype.slice, m = new Map([["a", 1]]), list = [];
const forms = [
  [Math.floor.bind(null), [2.5]], [Math.floor.bind(null, 3.5), [9]], [Math.max.bind(null, 1, 2), [3]], [Math.max.bind(null), [1, 2, 3, 4]],
  [m.get.bind(m), ["a"]], [m.get.bind(m, "a"), []], [m.get.bind(m, "b"), ["a"]], [m.has.bind(m), ["a", 1]], [m.set.bind(m, "c"), [3]], [m.get.bind(m), ["c"]],
  [list.push.bind(list), [1]], [list.push.bind(list, 2), []], [list.push.bind(list, 3, 4), [5]], [has.bind({ x: 1 }), ["x"]], [has.bind({ x: 1 }, "y"), ["x"]],
  ["abc".charCodeAt.bind("abc"), [1]], ["abc".charCodeAt.bind("abc", 2), [0]], ["abc".charCodeAt.bind({ toString() { return "z"; } }), [0]], [Array.isArray.bind(null, []), [1]],
  [slice.bind([1, 2, 3], 1), [2]], [has.call.bind(has), [{ z: 1 }, "z"]], [has.apply.bind(has, { z: 1 }), [["z"]]],
];
for (let r = 0; r < 3; r++) show("forms", forms.map(([f, a]) => { const v = a.length === 0 ? f() : a.length === 1 ? f(a[0]) : a.length === 2 ? f(a[0], a[1]) : f(...a); return v instanceof Map ? "map" : v; }).join("|"));
show("the list", list);
{
  const frozen = Object.freeze([1]), p = frozen.push.bind(frozen); const t = (f) => { try { return f(); } catch (e) { return e.name; } };
  show("frozen", [t(() => p(2)), t(() => p()), frozen.length]);
  // A bound builtin at the end of the stack.
  const get = m.get.bind(m); let deep = 0; const down = () => { deep++; get("a"); return down() + 1; };
  show("the stack", [t(down), deep > 100, get("a")]);
  show("construct", [new (Map.bind(null, [[1, 2]]))().get(1), t(() => new (get)("a"))]);
}
print(out.join("\n"));
