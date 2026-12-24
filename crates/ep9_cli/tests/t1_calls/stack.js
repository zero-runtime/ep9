// A full stack at each form of a call, and each form again while the stack is nearly full.
for (var w = 0; w < 100; w++);
var log = [], bottom = 0;
function pad(n) { return [].concat(n); }
function small(a, b) { return arguments.length; }
function wide(a, b, c, d, e, f, g, h) { var q = a, r = b, s = c, t = d, u = e; return q === r ? s : arguments.length; }
var big = Array.from({ length: 300 }, (_, i) => i), o = { small, wide }, m = new Map([[1, 2]]), bs = small.bind(null, 1), bw = wide.bind(null, 1, 2, 3, 4, 5, 6, 7), bb = wide.bind(null, ...big), it = big.values();
var calls = [() => small(1), () => o.wide(1, 2, 3), () => small.call(null, 1), () => wide.call(o, 1, 2), () => wide.apply(null, big), () => wide(...big), () => bs(2), () => bw(8, 9), () => bb(), () => Math.max(1, 2), () => Math.max(1, 2, 3), () => Math.max(...big), () => m.get(1), () => m.size, () => new Map().size, () => new Set().size, () => it.next().done, () => 'abc'.charCodeAt(1), () => [1, 2].map(small).length, () => Reflect.apply(wide, null, big), () => 'aXb'.replace('X', small), () => new small(1) instanceof small];
function probe() { var r = ''; for (var i = 0; i < calls.length; i++) { try { r += typeof calls[i]() === 'undefined' ? 'u' : 'k'; } catch (e) { r += e instanceof RangeError ? 'R' : '?' + e.name; } } return r; }
var ways = {
  plain: (f, a) => f(a), call: (f, a) => f.call(null, a), apply: (f, a) => f.apply(null, [a]), spread: (f, a) => f(...[a]), bound: (f, a) => f.bind(null, a)(), method: (f, a) => ({ f }).f(a), map: (f, a) => [a].map(f)[0], reflect: (f, a) => Reflect.apply(f, null, [a]), replace: (f, a) => 'X'.replace('X', () => f(a)),
};
// With no optimization (NESTS) these ways end at the limit of the native stack, with room on the JS stack: no form
// needs to meet a full stack then, so the last word of their line is 'native'.
var rust = ['map', 'reflect', 'replace'];
for (var name in ways) {
  var way = ways[name];
  // The first throw is at the bottom; each frame on the way back tries all forms, until they all run.
  var after = 0, seen = new Set(), first = null;
  var deep = function (d) {
    var r;
    try { r = way(deep, d + 1); } catch (e) { if (!(e instanceof RangeError)) throw e; if (first === null) first = e.message; }
    if (first !== null && after < 60) { after++; try { seen.add(probe()); } catch (e) { seen.add(e.name); } }
    return d;
  };
  for (var pads = 0; pads < PADS; pads++) { after = 0; first = null; (function start(k) { return k === 0 ? deep(0) : start(k - 1); })(pads); }
  var last = probe();
  log.push(name + ' ' + first + ' ' + last + ' ' + [...seen].every((s) => !s.includes('?')) + ' ' + (NESTS && rust.includes(name) ? 'native' : [...seen].some((s) => s.includes('R'))));
}
print(log.join('\n'));
