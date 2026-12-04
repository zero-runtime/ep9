// M4 exit 6: a JS recursion 100k calls deep gives a catchable RangeError; the process stays
// alive. Each form recurses toward depth N and stops at the RangeError. JS-to-JS calls only,
// with no allocation per level (the file also runs under --gc-stress); the forms with a native
// frame per level are in tests/cli.rs (deep_recursion_100k_through_native_frames).
var N = 100000;
var depth = 0;
function report(name, start) {
  depth = 0;
  var r;
  try { start(); r = "no error"; } catch (e) { r = e instanceof RangeError ? e.name + ": " + e.message : "other: " + e; }
  print(name, r, depth > 1000, depth < N);
}
function plain(n) { depth++; return n === 0 ? 0 : 1 + plain(n - 1); }
function tail(n) { depth++; return n === 0 ? 0 : tail(n - 1); }
function ping(n) { depth++; return n === 0 ? 0 : pong(n - 1); }
function pong(n) { depth++; return n === 0 ? 0 : ping(n - 1); }
var obj = { m: function (n) { depth++; return n === 0 ? 0 : this.m(n - 1) + 1; } };
var closure = function (n) { depth++; return n === 0 ? 0 : closure(n - 1) + 1; };
function args(n, a, b, c, d, e, f, g) { depth++; return n === 0 ? 0 : args(n - 1, a, b, c, d, e, f, g) + 1; }
function deepTry(n) { depth++; try { return n === 0 ? 0 : deepTry(n - 1) + 1; } finally { depth += 0; } }
report("plain", function () { plain(N); });
report("tail", function () { tail(N); });
report("mutual", function () { ping(N); });
report("method", function () { obj.m(N); });
report("closure", function () { closure(N); });
report("args", function () { args(N, 1, 2, 3, 4, 5, 6, 7); });
report("try-finally", function () { deepTry(N); });
report("plain again", function () { plain(N); });
print("alive", plain(1000), tail(1000));
