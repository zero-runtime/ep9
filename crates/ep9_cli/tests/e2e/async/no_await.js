// Calls of async functions with no await point: they settle a plain promise, with no async
// function object (ASYNC-NO-AWAIT). Beside them the forms that must keep their object.
function show(tag, p) { p.then(function (v) { print(tag, "ok", v); }, function (e) { print(tag, "no", e && e.message || e); }); }
var ticks = Promise.resolve();
for (let i = 0; i < 8; i++) ticks = ticks.then(function () { print("t" + i); });

// The values and the throws.
async function id(x) { return x; }
async function fail(x) { throw x; }
show("id", id(1));
show("fail", fail("f"));
show("default", (async function (a = (function () { throw "d"; })()) { print("never"); })());
show("this", (async function () { return this.x + arguments.length; }).call({ x: 10 }, 1, 2));
show("finally", (async function () { try { return "r"; } finally { print("cleanup"); } })());
show("promise", id(Promise.resolve("p")));
show("thenable", id({ then: function (r) { print("then"); r("t"); } }));
show("getter", id({ get then() { throw "g"; } }));

// An await point only in a nested function, or one that does not run.
show("arrow", (async function () { var g = async () => { await null; return "in"; }; return g(); })());
show("field", (async function () { return new (class { x = async () => { await null; return "x"; }; })().x(); })());
show("skipped", (async function (a) { if (a) await 1; return "s"; })(0));
show("dead", (async function () { return "e"; await 1; })());

// The other await points.
show("for await", (async function () { var s = 0; for await (var x of [1, id(2), 3]) s += x; return s; })());
show("key", (async function () { return Object.keys({ [await "k"]: 1 })[0]; })());
show("heritage", (async function () { return new (class extends (await Date) { })() instanceof Date; })());

// A function that reaches 2 contexts out keeps its entry context, so its first opcode differs.
var K = (function (x) {
  return (function (y) {
    return class {
      async plain() { return x + y; }
      async waits() { await null; y++; await null; return x + y; }
    };
  })(2);
})(1);
show("plain", new K().plain());
show("waits", new K().waits());

// The code of an eval: direct eval in a body, a lazy text (over 1 KiB), and the constructor.
show("eval", (async function (a) { var b = 2; return eval("a + b"); })(1));
(0, eval)("var lazy = { async a(x) { return x; }, async b(x) { return await x + 1; }, async c() { throw 'lazy'; } };" + " ".repeat(2000));
show("lazy a", lazy.a(5));
show("lazy b", lazy.b(5));
show("lazy c", lazy.c());
var AsyncFunction = id.constructor;
show("made", new AsyncFunction("a", "return a * 2")(21));
show("made waits", new AsyncFunction("a", "return await a * 2")(id(4)));

// Many calls, so that both kinds get hot.
(async function () {
  var sum = 0, errors = 0;
  for (var i = 0; i < 3000; i++) {
    sum += await id(i);
    if (i % 100 === 0) { try { await fail(i); } catch (e) { errors += e; } }
  }
  print("hot", sum, errors);
})();
print("sync");
