// The calls of a function with 300 locals: the test writes `v0 = a[0], v1 = a[1], ..` for the word in capitals.
for (var w = 0; w < 100; w++);
function f() { return typeof this + [].join.call(arguments, '-'); }
var o = { f }, b0 = f.bind(5), b2 = f.bind('s', 'x', 'y'), bh = Math.max.bind(null, 7), m = new Map([[299, 'got']]);
function wide(a) {
  var VARS;
  return [Math.floor(v299), Math.max(v298, v299), Math.max(v297, v298, v299), Math.max(v1, v298, v2, v299), 'abcdef'.charCodeAt(v3), m.get(v299), m.size,
    f(v299), f(v1, v299), f(v297, v298, v299), o.f(v299), o.f(v298, v299), o.f(v296, v297, v298, v299), f.call(o, v299), f.apply(o, a.slice(v297)), f(...a.slice(v298)),
    b0(v299), b0(v298, v299), b0(v297, v298, v299), b2(), b2(v299), b2(v298, v299), b2(v297, v298, v299, v0), bh(v299), bh(v2, v3), bh(v1, v2, v3), [1, 2].map(f).length].join();
}
for (var i = 0; i < 4; i++) print(wide(Array.from({ length: 300 }, (_, i) => i)));
