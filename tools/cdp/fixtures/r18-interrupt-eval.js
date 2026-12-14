// M4 exit 5, R18 interrupt-poll probe: the client's Runtime.evaluate runs at an interrupt poll
// of a call-free loop and changes the field that the loop reads. "start" sets up stdout first
// (node loads its stream code at the first write, and an evaluation lands there). An evaluation
// can also land in the end of the "loop" log call, before the loop. So after each check that
// sees a number, the loop stores the count of such checks in count.n (a plain field store to
// another object, no call; the loop never writes box), and the script sends the write only after
// a read has seen count.n > 0. "ran" says that the loop ran with the old value before it saw
// the new one.
globalThis.box = { v: 1 };
globalThis.count = { n: 0 };
function region(b, c) {
  console.log("loop");
  let i = 0;
  for (; i < 1e15; i++) {
    if (typeof b.v !== "number") break;
    c.n = i + 1;
  }
  return { broke: i < 1e15, ran: i > 0, final: typeof b.v };
}
console.log("start");
console.log(JSON.stringify(region(globalThis.box, globalThis.count)));
