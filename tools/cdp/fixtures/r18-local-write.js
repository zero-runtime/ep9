// M4 exit 5, R18 probes B28 (let) and B28c (const): a debugger write to a strict local.
// Frame 0 pauses at `debugger` (a T0 frame by H24); frame 1 can run in any tier.
"use strict";
function f() {
  const x = 1;
  debugger;
  return [typeof x, x];
}
function g() {
  let y = 10;
  const r = f();
  return [r, typeof y, y];
}
console.log(JSON.stringify(g()));
