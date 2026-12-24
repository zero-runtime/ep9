// node: 24.22.1
// The comma expression that for-of loops over, and an `add` or `set` of a collection that is no function.
const o = { a: 1 }; const M = (f) => { try { f(); } catch (e) { print(e.message); } };
M(() => { for (const q of (1, o.x)) return q; });
M(() => { for (const q of (1, o.a)) return q; });
M(() => (1, o.x)());
M(() => { const [a] = (1, o.x); });
M(() => [...(1, o.x)]);
M(() => { for (const q of o.x) return q; });
M(() => { for (const q of (o.a, o.b, o.x)) return q; });
M(() => new (1, o.x)());
M(() => { for (const q of (o.a || o.x)) return q; });
M(() => { for (const q of (o.x ? 1 : o.x)) return q; });
M(() => { for (const q of (o.zz = 5)) return q; });
M(() => { class C extends Map { set set(v) {} } new C([[1, 2]]); });
M(() => { class C extends Set { get add() { return 5; } } new C([[1, 2]]); });
M(() => { class C extends WeakMap { get set() { return 'x'; } } new C([[1, 2]]); });
M(() => { class C extends WeakSet { get add() { return null; } } new C([[1, 2]]); });
M(() => { const s = Set.prototype.add; Set.prototype.add = {}; try { new Set([1]); } finally { Set.prototype.add = s; } });
