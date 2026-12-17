// The promise set of ep9 (reactions, jobs, awaits and Promise.all in fewer cells): settled and
// pending promises, 2 and more reactions of one promise, rejections, finally, async functions
// and Promise.all beside a tick chain. The jobs interleave as in node.
function defer() {
  var d = {};
  d.p = new Promise(function (r, j) { d.res = r; d.rej = j; });
  return d;
}
function show(name, p) {
  p.then(function (v) { print(name, "ok", v); }, function (e) { print(name, "no", e); });
}
var t = Promise.resolve();
for (let i = 0; i < 12; i++) t = t.then(function () { print("t" + i); });

var a = defer(), b = defer(), settled = Promise.resolve("s");
show("chain", settled.then(function (v) { return v + 1; }).then(function (v) { return v + 2; }));
a.p.then(function (v) { print("first", v); a.p.then(function () { print("added in a job"); }); });
(async function () { print("await", await a.p); print("await settled", await settled); })();
a.p.finally(function () { print("finally"); });
show("adopted", Promise.resolve().then(function () { return a.p; }));
show("thenable", settled.then(function () { return { then: function (r) { print("then called"); r("T"); } }; }));
show("throws", settled.then(function () { throw "thrown"; }));
b.p.then(null, function (e) { print("rejected", e); });
(async function () { try { await b.p; } catch (e) { print("caught", e); } })();
show("through", b.p.then(function () { print("never"); }));
show("all", Promise.all([settled, a.p, 3, settled.then(function () { return 4; })]).then(String));
show("all rejects", Promise.all([a.p, b.p]));
show("all empty", Promise.all([]).then(function (v) { return v.length; }));
show("nested", (async function () {
  async function f(n) { return n === 0 ? settled : (await f(n - 1)) + n; }
  return f(3);
})());
settled.then(function () { print("settle"); a.res("A"); b.rej("B"); });
print("sync");
