// The return override and a class that is evaluated again (E8 PRIVATE-NAME-IC): one class
// literal has one set of sites, and each evaluation has its own private names, so two of them
// can be on one object with one shape.
class Base { constructor(o) { return o; } }
function make() {
  return class extends Base {
    #x; #m() { return this.#x; }
    constructor(o, v) { super(o); this.#x = v; }
    static read(o) { return o.#m(); }
    static write(o, v) { o.#x = v; }
    static has(o) { return #x in o; }
  };
}
const A = make(), B = make();
let ok = 0;
for (let i = 0; i < 50; i++) {
  const o = {};
  new A(o, i); new B(o, -i);
  if (A.read(o) === i && B.read(o) === -i) ok++;
  A.write(o, "a"); B.write(o, "b");
  if (A.read(o) + B.read(o) === "ab") ok++;
}
print(ok);
const only = {};
new A(only, 1);
for (let i = 0; i < 3; i++) {
  print(A.read(only), A.has(only), B.has(only));
  try { B.read(only); } catch (e) { print(e instanceof TypeError); }
  try { new A(only, 2); } catch (e) { print(e instanceof TypeError); }
}
// Many evaluations, one object; then one evaluation, many kinds of object.
const one = {}, classes = [];
for (let i = 0; i < 40; i++) { const C = make(); new C(one, i); classes.push(C); }
print(classes.reduce((s, C) => s + C.read(one), 0), classes.every((C) => C.has(one)), Reflect.ownKeys(one).length);
const C = make();
for (const o of [[1, 2], function f() {}, new Map(), /r/, new Date(0), new Uint8Array(2), new Proxy({}, {})]) {
  new C(o, "v");
  for (let i = 0; i < 3; i++) { C.write(o, C.read(o) + i); }
  print(Object.prototype.toString.call(o), C.read(o), C.has(o));
}
