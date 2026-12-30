// The first call of a function where the stack ends: a RangeError at that call, and the function runs
// at a later call. Also where the compile of its text needs much more stack than the call.
const show = (...a) => print(a.map(String).join(" "));
const n = 200;
const text = (k) => `${"[".repeat(n)}${k}${"]".repeat(n)}`;
const { first, second, third } = require("./lib/deep.cjs");
let calls = 0;
function down(f) {
  try {
    down(f);
  } catch (e) {
    if (!(e instanceof RangeError)) throw e;
    if (calls++ > 40) return;
    try {
      f();
    } catch (e) {
      if (!(e instanceof RangeError)) throw e;
    }
    throw e;
  }
}
for (const [i, f] of [first, second, third].entries()) {
  calls = 0;
  try { down(f); } catch (e) { if (!(e instanceof RangeError)) throw e; }
  show(i, JSON.stringify(f()) === text(i + 1), f.length);
}
