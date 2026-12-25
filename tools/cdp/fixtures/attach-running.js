// M4 exit 5: the target of tools/cdp/scripts/attach-running.json. A client attaches while the loop
// of spin runs: no debugger was there when the code started. The loop has no call. It ends when the
// client sets flag.stop.
globalThis.flag = { stop: false, n: 0 };
function spin(flag) {
  let turns = 0;
  while (!flag.stop) {
    turns++;
    flag.n = turns;
  }
  return typeof turns;
}
console.log("start");
console.log(spin(globalThis.flag));
