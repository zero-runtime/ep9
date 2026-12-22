set -u
O="$PWD/out"; mkdir -p "$O"
(lscpu 2>/dev/null || wmic cpu get name 2>/dev/null || powershell -c "(Get-CimInstance Win32_Processor).Name") > "$O/cpu.txt" 2>&1
grep -m1 "Model name" "$O/cpu.txt" || head -3 "$O/cpu.txt"
EXE=""; [ "${RUNNER_OS:-}" = Windows ] && EXE=.exe
N=$(which node)
cat > micro.js <<'MICROEND'
// One loop per operation; prints ns per turn (minimum of the rounds). Same file for both engines.
var P = typeof print === "function" ? print : console.log;
var K = {};
function A(x) { this.a = x; this.b = 2; this.c = 3; }
A.prototype.m0 = function () { return this; };
A.prototype.m1 = function (x) { return x; };
A.prototype.m2 = function (x, y) { return y; };
A.prototype.get = function () { return this.a; };
class B { constructor(x) { this.x = x; } g() { return this.x; } }
class C extends B { constructor(x) { super(x); this.y = 1; } }
var G = 5;
function id(x) { return x; }
function f0() { return 1; }
function f3(a, b, c) { return c; }
function fmiss(a, b) { return a; }
K.empty = function (n) { for (var i = 0; i < n; i++); };
K.add = function (n) { var s = 0; for (var i = 0; i < n; i++) s = (s + i) | 0; return s; };
K.moves = function (n) { var a = 1, b = 2, c = 3, t; for (var i = 0; i < n; i++) { t = a; a = b; b = c; c = t; } return a; };
K.dbl = function (n) { var s = 0.5; for (var i = 0; i < n; i++) s = s * 1.0000001 + 0.25; return s; };
K.cmp = function (n) { var s = 0; for (var i = 0; i < n; i++) if (i > 5) s++; return s; };
K.own1 = function (n) { var o = new A(1), s; for (var i = 0; i < n; i++) s = o.a; return s; };
K.own4 = function (n) { var o = new A(1), s, t, u, v; for (var i = 0; i < n; i++) { s = o.a; t = o.b; u = o.c; v = o.b; } return s; };
K.chain = function (n) { var o = { n: null }; o.n = o; for (var i = 0; i < n; i++) o = o.n.n.n.n; return o; };
K.chain16 = function (n) { var l = []; for (var j = 0; j < 16; j++) l.push({ n: null }); for (j = 0; j < 16; j++) l[j].n = l[(j + 1) & 15]; var o = l[0]; for (var i = 0; i < n; i++) o = o.n.n.n.n; return o; };
K.proto = function (n) { var o = new A(1), s; for (var i = 0; i < n; i++) s = o.m1; return s; };
K.poly2 = function (n) { var l = [{ a: 1 }, { b: 1, a: 2 }], s; for (var i = 0; i < n; i++) s = l[i & 1].a; return s; };
K.poly4 = function (n) { var l = [{ a: 1 }, { b: 1, a: 2 }, { c: 1, a: 2 }, { d: 1, a: 1 }], s; for (var i = 0; i < n; i++) s = l[i & 3].a; return s; };
K.mega = function (n) { var l = [], s; for (var j = 0; j < 16; j++) { var o = {}; o["k" + j] = 1; o.a = j; l.push(o); } for (var i = 0; i < n; i++) s = l[i & 15].a; return s; };
K.store = function (n) { var o = new A(1); for (var i = 0; i < n; i++) o.a = i; return o; };
K.len = function (n) { var o = [1, 2, 3], s; for (var i = 0; i < n; i++) s = o.length; return s; };
K.kget = function (n) { var o = [1, 2, 3, 4], s; for (var i = 0; i < n; i++) s = o[i & 3]; return s; };
K.kset = function (n) { var o = [1, 2, 3, 4]; for (var i = 0; i < n; i++) o[i & 3] = i; return o; };
K.kstr = function (n) { var o = { p: 1, q: 2 }, k = ["p", "q"], s; for (var i = 0; i < n; i++) s = o[k[i & 1]]; return s; };
K.glob = function (n) { var s; for (var i = 0; i < n; i++) s = G; return s; };
K.ctx = function (n) { var c = 0; function inc() { for (var i = 0; i < n; i++) c = i; return c; } return inc(); };
K.call0 = function (n) { var s; for (var i = 0; i < n; i++) s = f0(); return s; };
K.call1 = function (n) { var s; for (var i = 0; i < n; i++) s = id(i); return s; };
K.call3 = function (n) { var s; for (var i = 0; i < n; i++) s = f3(i, i, i); return s; };
K.callmiss = function (n) { var s; for (var i = 0; i < n; i++) s = fmiss(i); return s; };
K.meth0 = function (n) { var o = new A(1), s; for (var i = 0; i < n; i++) s = o.m0(); return s; };
K.meth1 = function (n) { var o = new A(1), s; for (var i = 0; i < n; i++) s = o.m1(i); return s; };
K.meth2 = function (n) { var o = new A(1), s; for (var i = 0; i < n; i++) s = o.m2(i, i); return s; };
K.methget = function (n) { var o = new A(1), s; for (var i = 0; i < n; i++) s = o.get(); return s; };
K.newA = function (n) { var s; for (var i = 0; i < n; i++) s = new A(i); return s; };
K.newC = function (n) { var s; for (var i = 0; i < n; i++) s = new C(i); return s; };
K.objlit = function (n) { var s; for (var i = 0; i < n; i++) s = { a: i, b: 2, c: 3 }; return s; };
K.arrlit = function (n) { var s; for (var i = 0; i < n; i++) s = [i, 2, 3]; return s; };
K.arr0 = function (n) { var s; for (var i = 0; i < n; i++) s = []; return s; };
K.closure = function (n) { var s; for (var i = 0; i < n; i++) s = () => i; return s; };
K.push = function (n) { var s = []; for (var i = 0; i < n; i++) { if ((i & 255) === 0) s = []; s.push(i); } return s; };
K.strcat = function (n) { var s = ""; for (var i = 0; i < n; i++) { if ((i & 63) === 0) s = ""; s += "ab"; } return s; };
K.streq = function (n) { var a = "abc", b = "abd", s = 0; for (var i = 0; i < n; i++) if (a === b) s++; return s; };
K.cca = function (n) { var a = "abcdefgh", s; for (var i = 0; i < n; i++) s = a.charCodeAt(i & 7); return s; };
K.charAt = function (n) { var a = "abcdefgh", s; for (var i = 0; i < n; i++) s = a[i & 7]; return s; };
K.mapget = function (n) { var m = new Map([["a", 1], ["b", 2]]), s; for (var i = 0; i < n; i++) s = m.get("a"); return s; };
K.maphas = function (n) { var m = new Map([["a", 1], ["b", 2]]), s; for (var i = 0; i < n; i++) s = m.has("c"); return s; };
K.setadd = function (n) { var m = new Set(); for (var i = 0; i < n; i++) m.add(i & 63); return m; };
K.floor = function (n) { var s; for (var i = 0; i < n; i++) s = Math.floor(i + 0.5); return s; };
K.isArr = function (n) { var a = [], s; for (var i = 0; i < n; i++) s = Array.isArray(a); return s; };
K.hasOwn = function (n) { var a = { x: 1 }, s; for (var i = 0; i < n; i++) s = a.hasOwnProperty("x"); return s; };
K.instof = function (n) { var o = new C(1), s; for (var i = 0; i < n; i++) s = o instanceof B; return s; };
K.typeofs = function (n) { var o = "x", s = 0; for (var i = 0; i < n; i++) if (typeof o === "string") s++; return s; };
K.forof = function (n) { var a = [1, 2, 3, 4, 5, 6, 7, 8], s; for (var i = 0; i < n; i += 8) for (var x of a) s = x; return s; };
K.forin = function (n) { var a = { a: 1, b: 2, c: 3, d: 4 }, s; for (var i = 0; i < n; i += 4) for (var x in a) s = x; return s; };
K.gen = function (n) { function* g(n) { for (var i = 0; i < n; i++) yield i; } var s; for (var x of g(n)) s = x; return s; };
K.map4 = function (n) { var a = [1, 2, 3, 4], s; for (var i = 0; i < n; i += 4) s = a.map(id); return s; };
K.getter = function (n) { var o = { v: 1, get x() { return this.v; } }, s; for (var i = 0; i < n; i++) s = o.x; return s; };
K.spread = function (n) { var a = [1, 2, 3], s; for (var i = 0; i < n; i++) s = f3(...a); return s; };
K.rest = function (n) { var r = (...x) => x, s; for (var i = 0; i < n; i++) s = r(1, 2, 3); return s; };
K.fcall = function (n) { var s; for (var i = 0; i < n; i++) s = id.call(null, i); return s; };
K.fapply = function (n) { var s, a = [1]; for (var i = 0; i < n; i++) s = id.apply(null, a); return s; };
K.trycatch = function (n) { var s; for (var i = 0; i < n; i++) { try { s = i; } catch (e) { s = 0; } } return s; };
K.throwc = function (n) { var s; for (var i = 0; i < n; i++) { try { throw i; } catch (e) { s = e; } } return s; };
K.sw = function (n) { var s; for (var i = 0; i < n; i++) switch (i & 7) { case 0: s = 1; break; case 3: s = 2; break; case 5: s = 5; break; case 7: s = 0; break; default: s = 9; } return s; };
K.reexec = function (n) { var r = /b(c)/, s; for (var i = 0; i < n; i++) s = r.exec("abcd"); return s; };
K.retest = function (n) { var r = /^[a-z]+$/, s; for (var i = 0; i < n; i++) s = r.test("abcd"); return s; };
K.split = function (n) { var s; for (var i = 0; i < n; i++) s = "a,b,c".split(","); return s; };
K.substr = function (n) { var a = "abcdefghijklmnopqrstuvwxyz", s; for (var i = 0; i < n; i++) s = a.substring(3, 20); return s; };
K.tolower = function (n) { var a = "ABCD", s; for (var i = 0; i < n; i++) s = a.toLowerCase(); return s; };
K.proxyget = function (n) { var o = new Proxy({ a: 1 }, { get(t, k) { return t[k]; } }), s; for (var i = 0; i < n; i++) s = o.a; return s; };
K.weakget = function (n) { var k = {}, w = new WeakMap([[k, 1]]), s; for (var i = 0; i < n; i++) s = w.get(k); return s; };
K.defprop = function (n) { var s; for (var i = 0; i < n; i++) { s = {}; Object.defineProperty(s, "a", { value: 1, enumerable: true }); } return s; };
K.objkeys = function (n) { var o = { a: 1, b: 2 }, s; for (var i = 0; i < n; i++) s = Object.keys(o); return s; };
K.dictget = function (n) { var o = {}; for (var j = 0; j < 40; j++) o["k" + j] = j; delete o.k3; var s; for (var i = 0; i < n; i++) s = o.k7; return s; };
K.newbig = function (n) { var l = null; for (var i = 0; i < n; i++) { if ((i & 0x3ffff) === 0) l = null; l = { n: l, a: i }; } return l; };
var names = Object.keys(K), R = {}, SINK;
var T = typeof TARGET_MS === "number" ? TARGET_MS : 25, ROUNDS = 5;
for (var k of names) {
  var f = K[k], n = 2000, t = 0;
  for (;;) { var a = Date.now(); SINK = f(n); t = Date.now() - a; if (t >= T) break; n = t < 3 ? n * 4 : Math.ceil(n * (T + 5) / t); }
  var best = t / n;
  for (var r = 1; r < ROUNDS; r++) { a = Date.now(); SINK = f(n); t = (Date.now() - a) / n; if (t < best) best = t; }
  R[k] = best * 1e6;
}
P(JSON.stringify(R));
MICROEND
cargo build --release --locked -p ep9_cli 2>&1 | tail -1
X="$PWD/target/release/ep9$EXE"
for i in 1 2 3 4 5 6; do "$X" micro.js >> "$O/micro.ep9.txt" 2>&1; "$N" --jitless micro.js >> "$O/micro.node.txt" 2>&1; done
wc "$O"/micro.*.txt
