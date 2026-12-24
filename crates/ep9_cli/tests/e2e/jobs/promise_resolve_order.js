// Promise.resolve and Promise.reject of Promise, await and finally (the PROMISE-RESOLVE-FAST
// path of ep9: no capability) keep the job order of node, also for a thenable and a subclass.
var p = Promise.resolve(1);
print(Promise.resolve(p) === p);
Promise.resolve(2).then(function (v) { print("value", v); });
Promise.resolve({ then: function (r) { print("thenable then"); r(3); } }).then(function (v) { print("thenable", v); });
Promise.reject(4).then(null, function (e) { print("rejected", e); });
(async function () { print("await", await 5, await p, await { then: function (r) { r(6); } }); })();
Promise.resolve(7).finally(function () { print("finally"); }).then(function (v) { print("after finally", v); });
class Sub extends Promise { constructor(ex) { print("Sub"); super(ex); } }
Sub.resolve(p).then(function (v) { print("sub", v); });
Promise.resolve()
  .then(function () { print("t1"); })
  .then(function () { print("t2"); })
  .then(function () { print("t3"); })
  .then(function () { print("t4"); })
  .then(function () { print("t5"); });
print("sync");
