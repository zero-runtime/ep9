// A GC may run between two jobs when one job is queued. The turns below allocate more than
// the first young budget (8 MiB) in a few large strings, so it does. What the queued job and the
// suspended function hold stays, a WeakRef keeps its target to the end of the checkpoint, and
// two chains keep their order.
function fill(turn) {
  let n = 0;
  for (let i = 0; i < 10; i++) n += ("t" + turn + "-" + i).padEnd(1 << 20, "x").length;
  return n;
}
async function loop(name, turns) {
  let first = null;
  for (let t = 0; t < turns; t++) {
    const own = { text: name + " " + t, list: [t, [t + 1]] };
    const ref = new WeakRef({ id: name + t });
    first ??= ref;
    const n = await Promise.resolve(fill(t)).then((v) => v + own.list[1][0]);
    print(own.text, n, ref.deref().id, first.deref().id);
  }
  return name + " done";
}
loop("one", 5)
  .then((v) => {
    print(v);
    return Promise.all([loop("a", 2), loop("b", 3)]);
  })
  .then((v) => print(v.join(", ")));
print("script");
