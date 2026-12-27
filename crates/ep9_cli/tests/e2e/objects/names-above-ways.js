// stress-every: 9
// The ways out of the cache of the names that the prototypes have (`names-above.js`): a property that is not
// made yet, a name that no storage has, an object with hooks, a table with its own symbol. Each site sees 12
// shapes first, so the next load asks the cache at once.
var out = [];
// To dictionary mode: more deletes than the fast mode takes.
function slow(o) { for (var i = 0; i < 40; i++) o["t" + i] = i; for (i = 0; i < 40; i++) delete o["t" + i]; return o; }
function table(proto) { var o = Object.create(proto); for (var i = 0; i < 6; i++) o["own" + i] = i; delete o.own2; return slow(o); }
var shapes = [];
for (var i = 0; i < 12; i++) { var o = {}; o["k" + i] = 1; shapes.push(o); }
function four(what, f, o) {
  for (var r = 0; r < 40; r++) shapes.forEach(f);
  out.push(what + " " + [f(o), f(o), f(o), f(o)].join());
}

// A key that is made at its first read, of the global object and of a namespace object.
four("lazy global", function (o) { return typeof o.Intl; }, table(globalThis));
four("lazy key", function (o) { return typeof o.PluralRules; }, table(Intl));

// Names that no storage has, above the receiver: `length`, the `prototype` of a function.
four("an array above", function (o) { return o.length; }, table([1, 2, 3]));
four("a string above", function (o) { return o.length; }, table(new String("abcd")));
four("a function above", function (o) { return typeof o.prototype; }, table(function () {}));
four("two above", function (o) { return typeof o.prototype; }, table(table(function () {})));

// The same names of the receiver itself, in dictionary mode.
{
  const f = function () {}, s = new String("xyz");
  delete f.length; Object.setPrototypeOf(slow(f), { z: 1 });
  Object.setPrototypeOf(slow(s), { z: 1 });
  four("a function", function (o) { return typeof o.prototype; }, f);
  four("a string", function (o) { return o.length; }, s);
}

// Two tables of one shape, and one of them has the symbol itself.
{
  const s = Symbol("s"), proto = {}, without = table(proto), own = table(proto);
  own[s] = "own";
  const load = function (o) { return String(o[s]); };
  four("nobody has it", load, without); four("its own", load, own); four("nobody again", load, without);
  proto[s] = "above"; four("above", load, without); four("its own, one above", load, own);
}

// Objects with hooks: the receiver, and one above it.
{
  const view = slow(new Uint8Array(3));
  const infinity = function (o) { return String(o.Infinity); };
  Object.prototype.Infinity = "named";
  four("Infinity of a view", infinity, view); four("Infinity above", infinity, table(new Uint8Array(3)));
  delete Object.prototype.Infinity;
  four("a view above", function (o) { try { return String(o.length); } catch (e) { return e.name; } }, table(new Uint8Array(3)));
  let traps = 0;
  four("a proxy above", function (o) { return o.x; }, table(new Proxy({}, { get: function () { return ++traps; } })));
  four("arguments above", function (o) { return o.length; }, table((function () { return arguments; })(1, 2)));
}

// One megamorphic site with receivers of all these kinds, each with a getter `length` above it.
{
  const proto = Object.defineProperty({}, "length", { get: function () { return "getter"; }, configurable: true });
  const below = function (o) { return Object.setPrototypeOf(o, proto); };
  const all = shapes.concat([below(function () {}), below([1, 2]), Object.create(proto), below(new Uint8Array(5)), below((function () { return arguments; })(1)),
    new Proxy(Object.create(proto), {}), table(proto), new Proxy(proto, { get: function () { return "trap"; } })]);
  const load = function (o) { return o.length; };
  let last = "";
  for (let r = 0; r < 60; r++) last = all.map(load).join();
  out.push("one site " + last);
}
print(out.join("\n"));
