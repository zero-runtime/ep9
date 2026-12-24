// Each way that a call can end or be followed by another one, right after a call of a bound function with
// bound arguments, whose frame entry 23 makes before entry 22 writes its return pc. `ROUNDS` and `LOOP` (the
// calls between two rounds, so that the polls come at each place) are set by the test.
for (var w = 0; w < 100; w++);
var out = [];
function f(a, b, c) { return [typeof this, a, b, c, arguments.length].join(); }
function g(x) { return x + 1; }
function add(a, b) { return a + b; }
var b1 = f.bind({}, 'x'), b2 = f.bind(null, 1, 2), b5 = f.bind('s', 1, 2, 3, 4, 5), sum = add.bind(null, 10), max = Math.max.bind(null, 1, 2);
// A call of each kind: with a mark of an earlier call, one of these would take its frame or its result.
function after(i) { return [g(i), b1(i), Math.max(i, 2, 3), b2(), new Map([[i, 1]]).size, 'abc'.charCodeAt(i % 3), sum(i), f.call('t', i), max(i), b5(i, 6), new f(i) instanceof f].join(';'); }
function churn() { var a = []; for (var i = 0; i < 30; i++) a.push({ i: i }, 's' + i); return a.length; }
function thrower(t, x) { if (x % 2 === 0) throw new RangeError(t + x); return x; }
function early(t, { p }) { return p; }
var throws = thrower.bind(null, 't'), late = (function (t, x) { try { return throws(x); } finally { sum(x); } }).bind(null, 1), destructure = early.bind(null, 'e');
var depth = 0, down = (function (t, n) { depth = n; return down(n + 1) + 1; }).bind({}, 't');
var keeps = (function (a, b) { churn(); return a.v + b.v; }).bind(null, { v: 'bound' });
var inner = (function (a, x) { return b1(x) + sum(x) + b2(); }).bind(null, 0), chain = f.bind(null, 1).bind(null, 2).bind(null, 3);
var o = { v: 1 }; Object.defineProperty(o, 'g', { get: f.bind(o, 'get', 'ter'), set: (function (l, x) { l.push(x); }).bind(null, out) });
class K { } Object.defineProperty(K.prototype, 'k', { get: add.bind(null, 'k', 'K') });
var mapper = (function (t, l) { return l.map(b1).join('+') + l.slice().sort(cmp).join(); }).bind(null, 't'), cmp = (function (t, a, b) { return (b - a) * t; }).bind(null, 1);
var trapped = new Proxy({}, { get: (function (t, o, k) { return t + k; }).bind(null, 'trap') }), gen = (function* (a, b) { yield sum(a); yield sum(b); }).bind(null, 1);
var num = { valueOf: add.bind(null, 40, 2), toString: f.bind(null, 'str') }, two = add.bind(null, 1, 1);
var ways = {
  plain: (i) => b1(i) + b5() + two(),
  throw: (i) => { try { return throws(i); } catch (e) { return e.message + sum(i); } },
  finally: (i) => { try { return late(i); } catch (e) { return e.message + sum(i); } },
  prologue: (i) => { try { return destructure(i % 2 ? undefined : { p: i }); } catch (e) { return e.name + sum(i); } },
  overflow: (i) => { if (i > 1) return 'once'; depth = 0; try { return down(0); } catch (e) { return e.name + (depth > 100) + sum(i); } },
  gc: (i) => keeps({ v: 'arg' + i }),
  nested: (i) => inner(i) + sum(sum(sum(i))) + chain(i),
  getter: (i) => { o.g = i; return o.g + new K().k + Reflect.get(o, 'g', i) + o.g.length; },
  callback: (i) => mapper([3, i, 1]) + 'aXb'.replace('X', b1) + [1, 2].reduce(sum) + +num + `${num}` + JSON.stringify({ toJSON: b2 }),
  proxy: (i) => trapped['p' + i] + [...gen(i)].join() + trapped.q,
  construct: (i) => { var c = new b1(i), d = new (class { constructor(a, b) { this.s = b1(a) + b; } }.bind(null, i))('z'); return (c instanceof f) + d.s; },
};
for (var i = 0; i < ROUNDS; i++) {
  for (var name in ways) out.push(name + ' ' + ways[name](i) + ' | ' + after(i));
  // Polls at the calls of a bound function, after an odd and an even count of units.
  var s = 0; for (var j = 0; j < LOOP + i; j++) s = sum(s) - two() - 7;
  out.push('loop ' + s + ' ' + after(i));
}
print(out.join('\n'));
