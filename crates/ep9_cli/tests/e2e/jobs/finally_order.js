// Nested async levels with a finally each, as the dispatch of a middleware chain makes them
// (the PROMISE-FINALLY-FAST path of ep9), beside a tick chain: the jobs interleave as in node.
var index = -1;
function next(level, last) {
  return (async function () {
    index = level;
    if (level === last) {
      print("handler");
      return { level: level };
    }
    var before = index;
    var res = await next(level + 1, last).finally(function () { return (index = before); });
    print("after", level, index, res.level);
    return res;
  })();
}
var t = Promise.resolve();
for (let i = 0; i < 24; i++) t = t.then(function () { print("t" + i); });
next(0, 3).then(function (res) { print("done", res.level, index); });
Promise.reject("no")
  .finally(function () { print("rejected: callback"); })
  .catch(function (e) { print("rejected:", e); });
Promise.resolve("v")
  .finally(function () { print("waits"); return Promise.resolve("not used"); })
  .then(function (v) { print("value", v); });
Promise.resolve("v")
  .finally(function () { throw "thrown"; })
  .then(null, function (e) { print("caught", e); });
print("sync");
