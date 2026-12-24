// node: 24.22.1
// A private accessor with no getter or no setter, at the first call and at later ones: the text
// names it, also when the function has T1 code.
class A {
  set #p(v) {}
  get #q() { return 1; }
  static read(o) { const z = o.#p; return z; }
  static guarded(o) { try { return o.#p; } finally { o = 1; } }
  static write(o) { o.#q = 1; }
  static update(o) { o.#q++; }
  static between(o) { return 1 + o.#p + 2; }
  static both(o) { o.#q = o.#p; }
}
const o = new A();
for (const k of ['read', 'guarded', 'write', 'update', 'between', 'both']) {
  for (let i = 0; i < 4; i++) {
    try { A[k](o); print(k, 'no error'); } catch (e) { print(k, i, String(e)); }
  }
}
