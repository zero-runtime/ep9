// What a callee can do to the call that runs it: a throw, a GC, a change of the site, of the arguments, of
// the array of a spread, of a prototype. `ROUNDS` is set by the test.
for (var w = 0; w < 100; w++);
var out = [];
function note(name, f) { var r; try { r = f(); } catch (e) { r = e.name + ':' + e.message; } out.push(name + '=' + r); }
function churn() { var a = []; for (var i = 0; i < 40; i++) a.push({ i: i }, 's' + i); if (typeof gc === 'function') gc(); return a.length; }
// The arguments are new objects that only the frame holds.
function keeps(a, b, c) { churn(); return [a.v, b && b.v, c && c.v, arguments.length].join(); }
function thrower(a) { if (a.v % 3 === 1) throw new RangeError('at ' + a.v); return a.v; }
function lines(f) { try { f(); return 'none'; } catch (e) { return String(e.stack).split('\n').slice(0, 4).map((l) => l.trim().replace(/\(?[^ (]*?:(\d+:\d+)\)?$/, '$1')).join(';'); } }
// Only the frame holds the new objects while a builtin with no frame of its own allocates.
var map3 = new Map([[1, 'one'], [2, 'two'], [3, 'three']]);
function holds(n, i) {
  if (n > 0) return holds(n - 1, i) + '';
  var a = { v: i }, b = [i, 's' + i], c = { v: { w: i } }, it = map3.values(), x = { v: 'x' + i }, y = [1, i, 3], keys = map3.keys(), z = 'z' + i, e = it.next(), l = y.values(), d = l.next();
  return [a.v, b[1], c.v.w, x.v, y[1], z, e.value, keys.next().value, d.value, l.next().value].join();
}
for (var i = 0; i < ROUNDS; i++) {
  note('holds', () => holds(i % 4, i));
  var obj = { v: i, keeps: keeps };
  note('call', () => keeps.call({ v: 'this' }, { v: i }, { v: 'b' + i }));
  note('apply', () => keeps.apply(null, [{ v: i }, { v: i + 0.5 }, { v: 'c' }]));
  note('arguments', () => (function () { return keeps.apply(this, arguments); })({ v: i }, { v: -i }));
  note('bound', () => keeps.bind({ v: 1 }, { v: 'bound' + i })({ v: i }));
  note('bound2', () => keeps.bind(null, { v: 'x' + i }, { v: 'y' + i })({ v: i }, 4, 5));
  note('spread', () => keeps(...[{ v: i }, { v: 's' }]));
  note('list', () => obj.keeps({ v: i }, { v: 1 }, { v: 2 }, 4));
  note('host', () => [{ v: i }, { v: 'j' + i }].map((x) => (churn(), x.v)).join());
  note('new', () => { var m = new Map(); m.set({ v: i }, { v: 'val' + i }); churn(); return m.size + [...m.values()][0].v + new Set([i, i, 'z']).size; });
  for (var [name, f] of [['call', () => thrower.call(null, { v: i })], ['apply', () => thrower.apply(null, [{ v: i }])], ['bound', () => thrower.bind(null, { v: i })()], ['host', () => null.x], ['list', () => Array.prototype.push.call(Object.freeze([1]), 1, 2, 3)], ['slice', () => 'abc'.repeat(-1)], ['map', () => [{ v: i }].map(thrower)], ['size', () => Object.create(new Map()).size], ['get', () => Map.prototype.get.call({}, 1)], ['new', () => new Set(5)], ['class', () => (class K { }).call({})]]) {
    note('throw ' + name, f);
    out.push(lines(f));
  }
  // The callee changes the site, the array, the iterator, the bound function's target, the list.
  var a = [1, 2, 3], site = { m() { site.m = () => 'second'; return 'first' + a.length; } };
  note('site', () => site.m() + site.m());
  note('array', () => a.map((x) => { if (x === 1) a.length = 2; return x; }).length);
  note('sort', () => { var s = [3, 1, 2, 5, 4]; s.sort((x, y) => { if (s.length === 5) s.length = 1; return x - y; }); return s.join(); });
  note('iterator', () => { var it = a.values(), r = []; for (var x of it) { r.push(x); if (x === 1) a.push(9); if (r.length > 5) break; } return r.join() + it.next().done; });
  note('target', () => { function T(x) { T.prototype = { q: 1 }; return x; } var b = T.bind(null, 1); return b() + b() + typeof new b(); });
  note('length', () => { var args = [1, 2, 3], f = function () { args.length = 0; return arguments.length + [].join.call(arguments); }; return f.apply(null, args) + f.apply(null, args); });
  note('mapped', () => (function (p) { arguments[0] = 'changed'; return keeps.call(null, { v: p }, { v: arguments[0] }); })('was'));
}
// The builtins themselves change.
var call = Function.prototype.call, values = Array.prototype[Symbol.iterator], get = Map.prototype.get, size = Object.getOwnPropertyDescriptor(Map.prototype, 'size'), next = Object.getPrototypeOf([].values()), next0 = next.next;
function all() {
  var m = new Map([[1, 'one']]), r = [];
  for (var f of [() => keeps.call(null, { v: 1 }), () => keeps(...[{ v: 2 }]), () => m.get(1), () => m.size, () => [...[1, 2]].length, () => { var c = 0; for (var x of [1, 2, 3]) c += x; return c; }, () => new Map([[1, 2]]).size]) try { r.push(f()); } catch (e) { r.push(e.name); }
  return r.join('/');
}
for (var k = 0; k < 3; k++) {
  out.push(all());
  Function.prototype.call = function (t, x) { return 'my call ' + x.v; }; out.push(all()); Function.prototype.call = call;
  Array.prototype[Symbol.iterator] = function* () { yield { v: 'mine' }; }; out.push(all()); Array.prototype[Symbol.iterator] = values;
  Map.prototype.get = () => 'my get'; out.push(all()); Map.prototype.get = get;
  Object.defineProperty(Map.prototype, 'size', { get() { return 'my size'; }, configurable: true }); out.push(all()); Object.defineProperty(Map.prototype, 'size', size);
  next.next = function () { return { done: true }; }; out.push(all()); next.next = next0;
  Object.setPrototypeOf(keeps, null); out.push(all()); Object.setPrototypeOf(keeps, Function.prototype);
  Array.prototype[1] = { v: 'proto' }; out.push(keeps.apply(null, [{ v: 1 }, , { v: 3 }]), keeps(...[{ v: 1 }, , { v: 3 }])); delete Array.prototype[1];
}
print(out.join('\n'));
