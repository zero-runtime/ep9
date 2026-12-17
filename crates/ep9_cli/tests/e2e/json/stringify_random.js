// JSON.stringify on random values against node: objects that share shapes and then change, keys
// with escapes, lone surrogates and two-byte units, getters and toJSON that change objects during
// the walk, toJSON on the prototypes, proxies, wrappers, BigInts, cycles, random doubles, gaps and
// replacers. The same seed gives the same calls in every engine. Each line is one call: its
// number, the length and an FNV-1a hash of the text (with the log of the user code), or the error.
// ep9_builtins/tests/json_stringify_fast.rs runs the text above the RUNS line with more seeds.
var S = 1;
function rnd(n) {
  S ^= S << 13;
  S ^= S >>> 17;
  S ^= S << 5;
  return (S >>> 0) % n;
}
function pick(a) { return a[rnd(a.length)]; }

var KEYS = ['a', 'b', 'id', 'name', 'price', 'active', 'aKeyThatIsLongerThanTheOthers', 'x1', 'q"q', 'back\\slash', 'tab\t', 'nl\nnl',
  '\u0001', '\ud800', 'x\udc00y', '\ud83d\ude00', '\u4e2d\u6587', '\u00e9', '\u2028', '', '0', '12', '01', '__proto__'];
var TEXTS = ['', 'x', 'plain text', 'a "quoted" word', 'back\\slash', '\r\n\t\b\f', '\u0000\u001f\u007f', '\u00ff\u0100', '\ud800', '\udfff\ud83d\ude00',
  '\u4e2d\u6587', 'a long text with no escape in it, longer than 32 units', 'a long text with one escape near its end, after 32 units: "'];
var EDGES = [0, -0, NaN, Infinity, -Infinity, 1e21, 1e-7, 1e20, 123456789012345680000, 0.000001, 5e-324, 1.7976931348623157e308, 2.2250738585072014e-308,
  2147483647, 2147483648, -2147483648, -2147483649, 4294967295, 9007199254740993, 900719925474099.25, 0.1, -0.5, 19.99, 1.005, 100, 99999, 1e5, -10];
var bits = new Uint32Array(2), double = new Float64Array(bits.buffer), sym = Symbol('s');
var LOG = '', live = [];

function put(o, k, v) {
  if (k === '__proto__') Object.defineProperty(o, k, { value: v, writable: true, enumerable: true, configurable: true });
  else o[k] = v;
}
function P(v) { this.v = v; this.w = rnd(9); }
P.prototype.m = function () { return 1; };
class C { #p = 1; constructor(v) { this.id = v; } get p() { return this.#p; } }
class D extends C { constructor(v) { super(v); this.name = 'd'; } toJSON(k) { LOG += 'D' + k; return rnd(2) ? { id: this.id } : this; } }

// A change of the object `o`: what makes another shape, a dictionary, an exotic property, or
// another prototype.
function change(o) {
  switch (rnd(15)) {
    case 0: put(o, pick(KEYS), rnd(100)); break;
    case 1: { var ks = Object.keys(o); delete o[ks[ks.length - 1]]; break; }
    case 2: delete o[Object.keys(o)[0]]; break;
    case 3: Object.defineProperty(o, pick(KEYS), { value: 5, enumerable: false, writable: true, configurable: true }); break;
    case 4: { var n = rnd(50); Object.defineProperty(o, pick(KEYS), { get: function () { LOG += 'g'; return n; }, enumerable: true, configurable: true }); break; }
    case 5: o[sym] = 1; break;
    case 6: if (rnd(4) === 0) Object.freeze(o); break;
    case 7: Object.setPrototypeOf(o, rnd(2) ? null : { name: 'from the prototype' }); break;
    case 8: o[rnd(3)] = 'index'; break;
    case 9: o.toJSON = rnd(2) ? 7 : function (k) { LOG += 'T' + k; return rnd(3); }; break;
    case 10: o.a = 1; delete o.a; break;
    case 11: { var v = pick(Object.keys(o)); if (v !== undefined) put(o, v, rnd(1000) / 8); break; }
    case 12: o.name = pick(TEXTS); break;
    case 13: Object.setPrototypeOf(o, new P(1)); break;
    case 14: chain(); break;
  }
}
// A toJSON that comes or goes on a prototype that many objects have.
function chain() {
  var p = pick([Object.prototype, Array.prototype, P.prototype, C.prototype]);
  if (rnd(2) || Object.hasOwn(p, 'toJSON')) { delete p.toJSON; return; }
  if (rnd(3) === 0) Object.defineProperty(p, 'toJSON', { get: function () { LOG += 'G'; return undefined; }, configurable: true });
  else if (rnd(2)) p.toJSON = 1;
  else p.toJSON = function (k) { LOG += 'J' + k; return rnd(4) ? 'json' : Object.keys(this).length; };
}
// User code in the middle of a walk: it changes an object that is live.
function user(v) { LOG += 'u'; if (live.length && rnd(3)) { try { change(pick(live)); } catch (e) { LOG += e.name; } } return v; }

function number() {
  if (rnd(3) === 0) return pick(EDGES);
  if (rnd(2)) { bits[0] = rnd(4294967296); bits[1] = rnd(4294967296); return double[0]; }
  return rnd(2) ? rnd(1000) / 100 : rnd(4294967296) - 2147483648;
}
// Fixed forms: many objects of one shape.
function form(i, d) {
  switch (i) {
    case 0: return { id: rnd(1000), name: pick(TEXTS), price: rnd(10000) / 100, active: rnd(2) === 0 };
    case 1: return { 'q"q': 1, b: null, '\ud800': true };
    case 2: return { '\u4e2d\u6587': rnd(9), k: rnd(9) };
    case 3: return new P(rnd(100));
    case 4: return rnd(2) ? new C(rnd(9)) : new D(rnd(9));
    case 5: return { u: undefined, f: function () {}, n: rnd(9), s: sym };
    case 6: return { '': 1, a: { x1: rnd(9) }, b: [rnd(9)] };
    default: return { a: value(d + 1), get b() { return user(rnd(9)); }, id: value(d + 1), name: 'n' };
  }
}
function value(d) {
  var r = rnd(d > 3 ? 9 : 24), o, a, i, n;
  if (r < 2) return rnd(200);
  if (r < 4) return number();
  if (r < 6) return pick(TEXTS);
  if (r === 6) return pick([true, false, null]);
  if (r === 7) return pick([undefined, change, sym]);
  if (r === 8) {
    o = pick([new Number(number()), new String(pick(TEXTS)), new Boolean(true), Object(sym)]);
    if (rnd(3) === 0) o.valueOf = o.toString = function () { return user('3'); };
    return o;
  }
  if (r < 13) {
    a = [];
    n = 1 + rnd(6);
    var f = rnd(8);
    for (i = 0; i < n; i++) { o = form(f, d); live.push(o); if (rnd(6) === 0) change(o); a.push(o); }
    return a;
  }
  if (r < 17) {
    o = {};
    live.push(o);
    for (n = rnd(7); n > 0; n--) put(o, pick(KEYS), value(d + 1));
    if (rnd(3) === 0) change(o);
    return o;
  }
  if (r === 17) { o = form(rnd(8), d); live.push(o); return o; }
  if (r === 18) return { toJSON: function (k) { return user({ id: k.length, name: 'x' }); } };
  if (r === 19) {
    var log = rnd(2);
    return new Proxy(rnd(3) ? form(rnd(8), d) : [1, form(0, d)], log ? { get: function (t, k, p) { LOG += 'p' + String(k).length; return Reflect.get(t, k, p); } } : {});
  }
  if (r === 20) { o = Object.create(new Proxy({}, { get: function () { LOG += 'q'; return undefined; } })); o.a = 1; return o; }
  if (r === 21) return rnd(4) ? new Date(rnd(1000000) * 1000) : 10n;
  if (r === 22 && live.length && rnd(4) === 0) return pick(live);
  return [value(d + 1), , value(d + 1)];
}
function hash(s) {
  var h = 0x811c9dc5;
  for (var i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(16);
}
function replacer() {
  var r = rnd(12);
  if (r === 0) return function (k, v) { LOG += 'r' + k.length; return typeof v === 'number' ? v + 1 : v; };
  if (r === 1) return function (k, v) { return rnd(20) ? v : user(undefined); };
  if (r === 2) return ['a', 'id', 'name', 'x1', 0, new String('b')];
  return rnd(2) ? undefined : null;
}
function gap() { return rnd(3) ? undefined : pick([0, 1, 2, 4, 20, '  ', '\t', '--\u00e9', '\u4e2d', 'longer than 10 units', new Number(3), new String('|')]); }
function text(f, messages) {
  try { return String(f()); } catch (e) {
    return e instanceof Error ? e.name + (messages ? ': ' + e.message.split('\n')[0] : '') : 'threw ' + String(e);
  }
}
// `calls` calls from `seed`; `show`: the number of a call whose texts are printed.
function run(seed, calls, messages, show) {
  S = seed;
  for (var i = 0; i < calls; i++) {
    LOG = '';
    live = [];
    var v = rnd(6) ? [value(1), value(1), value(1)] : value(0), r = replacer(), g = gap(), out = [];
    if (rnd(5) === 0) chain();
    if (rnd(6) === 0) BigInt.prototype.toJSON = function () { return 'big'; };
    // Twice: the first walk can change the value, and the second one sees shapes again.
    for (var n = 0; n < 2; n++) out.push(text(function () { return JSON.stringify(v, r, g); }, messages));
    [Object.prototype, Array.prototype, P.prototype, C.prototype, BigInt.prototype].forEach(function (p) { delete p.toJSON; });
    print(i, out.map(function (s) { return (/^\w*Error/.test(s) ? s : s.length) + ' ' + hash(s); }).join(' '), LOG.length, hash(LOG));
    if (i === show) { print(out[0]); print(out[1]); print(LOG); }
  }
}
// ---- RUNS ----
print('seed 1');
run(1, 25, false, -1);
print('seed 20261217');
run(20261217, 25, false, -1);
print('seed 777');
run(777, 25, false, -1);
