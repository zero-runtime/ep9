// Handlers that return native promises: each settle takes a thenable job, then a reaction job
// (the THENABLE-JOB-SHORTCUT path of ep9), so three chains and a tick chain interleave as in node.
Promise.resolve(1)
  .then(function (v) { print("a1", v); return Promise.resolve(v + 1); })
  .then(function (v) { print("a2", v); return new Promise(function (r) { r(v + 1); }); })
  .then(function (v) { print("a3", v); });
Promise.resolve(10)
  .then(function (v) { print("b1", v); return Promise.reject(v + 1); })
  .then(null, function (e) { print("b2", e); return (async function () { return e + 1; })(); })
  .then(function (v) { print("b3", v); });
var later;
var pending = new Promise(function (r) { later = r; });
Promise.resolve(100)
  .then(function (v) { print("c1", v); return pending; })
  .then(function (v) { print("c2", v); });
Promise.resolve()
  .then(function () { print("t1"); later(101); })
  .then(function () { print("t2"); })
  .then(function () { print("t3"); })
  .then(function () { print("t4"); })
  .then(function () { print("t5"); })
  .then(function () { print("t6"); });
print("sync");
