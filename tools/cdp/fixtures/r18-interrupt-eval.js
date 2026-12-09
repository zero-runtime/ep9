// M4 exit 5, R18 interrupt-poll probe: the client's Runtime.evaluate runs at an interrupt poll
// of a call-free loop and changes the field that the loop reads. "start" sets up stdout first
// (node loads its stream code at the first write, and an evaluation lands there). "loop" is the
// last call before the loop, so "ran" says that the loop ran with the old value before it saw
// the new one: an evaluation that lands before the loop does not give the golden.
globalThis.box = { v: 1 };
function region(b) {
  console.log("loop");
  let i = 0;
  for (; i < 1e15; i++) {
    if (typeof b.v !== "number") break;
  }
  return { broke: i < 1e15, ran: i > 0, final: typeof b.v };
}
console.log("start");
console.log(JSON.stringify(region(globalThis.box)));
