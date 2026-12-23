var o1 = {}, o2 = Object.freeze({}), sy = Symbol('s'), keys = [0, -0, 1, 1.5, NaN, 5000, -7, 'a', 'long string key', 'ab', '', 10n ** 20n, true, null, undefined, o1, o2, sy];
var m = new Map(), s = new Set(), wm = new WeakMap(), ws = new WeakSet();
keys.forEach(function (k, i) { m.set(k, 'v' + i); if (i % 2) s.add(k); if (Object(k) === k || typeof k === 'symbol') { wm.set(k, i); if (i % 2) ws.add(k); } });
function get(c, k) { return c.get(k); } function has(c, k) { return c.has(k); }
for (var k = 0; k < R; k++) { var out = []; for (var key of keys.concat([2, 'a' + 'b', 'lo' + 'ng string key', {}, Symbol('s'), 100000000000000000000n, Infinity])) out.push([get(m, key), has(m, key), has(s, key), get(wm, key), has(wm, key), has(ws, key)].join('/')); }
print(out.join(' '));
m.delete('a'); m.set('undef', undefined); print(m.get('a'), m.has('a'), m.get('undef'), m.has('undef'), m.get(), m.has(), m.get('ab', 1)); m.clear(); print(m.get(1), m.has(1));
var big = new Map(); for (var i = 0; i < 500; i++) big.set(i, i * 2); var t = 0; for (var i = 0; i < 520; i++) t += big.has(i) ? big.get(i) : 1; print(t);
for (var c of [{}, null, undefined, 1, 'x', s, wm, new Proxy(m, {})]) { try { print(Map.prototype.get.call(c, 1)); } catch (e) { print(e.name, e.message); } try { c.get(1); print('ok'); } catch (e) { print(e.name); } }
m.has = Set.prototype.has; try { m.has(1); } catch (e) { print(e.name); } delete m.has; wm.get = Map.prototype.get; try { wm.get(o1); } catch (e) { print(e.name); }
class M extends Map { get(k) { return 'sub ' + super.get(k); } } var x = new M([[1, 2]]); print(x.get(1), x.has(1), Map.prototype.get.call(x, 1));
