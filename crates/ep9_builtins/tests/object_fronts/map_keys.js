// Number keys around the bound of the kept hashes (4096), in Maps and Sets of any fill.
var m = new Map(), s = new Set(), bad = 0;
for (var i = -8; i < N; i++) { m.set(i, -i); s.add(i / 2); }
for (var i = 4090; i < 4102; i++) { m.set(i, 'k' + i); s.add(i); }
for (var i = -8; i < N; i++) { if (m.get(i) !== -i || !s.has(i / 2)) bad++; }
for (var i = 4090; i < 4102; i++) if (m.get(i) !== 'k' + i || !s.has(i)) bad++;
for (var i = N; i < N + 50; i++) if (m.has(i) || m.get(i) !== undefined) bad++;
print(bad, m.size === N + 8 + 12, m.get(4089), m.get(4102), m.get(-9));
print(m.get(-0), m.get(0), m.get(4095.5), m.get(4096), m.get('5'), m.get(5n), m.get(5.0), m.get(2 ** 32 + 5), m.get(NaN));
m.set(-0, 'zero').set(NaN, 'nan').set('5', 'string').set(5n, 'big').set(4095.5, 'half');
print(m.get(0), m.get(NaN), m.get(5), m.get('5'), m.get(BigInt(5)), m.get(4095.5), Object.is([...m.keys()][8], 0));
for (var i = 0; i < N; i += 2) m.delete(i);
bad = 0; for (var i = 0; i < N; i++) if (m.has(i) !== (i % 2 === 1)) bad++;
print(bad, [...m.keys()].slice(-6).join());
// Objects, symbols and strings (equal text in another cell) as keys, and a key in 2 tables.
var o = {}, f = () => 1, y = Symbol('y'), w = new WeakMap([[o, 1], [f, 2]]), n = new Map([[o, 'o'], [f, 'f'], [y, 'y'], ['ab', 'ab']]);
var fz = Object.freeze({ a: 1 }); print(w.get(fz), n.get(fz)); w.set(fz, 3); n.set(fz, 'fz');
for (var i = 0; i < 40; i++) o['p' + i] = i; for (i = 3; i < 33; i++) delete o['p' + i];
print(w.get(o), w.get(f), w.get(fz), w.get({}), n.get(o), n.get(f), n.get(y), n.get('a' + 'b'.slice(0)), n.get(fz), n.get({}), n.get(Symbol('y')), w.has(1), w.get(undefined));
