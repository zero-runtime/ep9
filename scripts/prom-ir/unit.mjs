// ep9 code (route L1-B): the operations that scripts/prom-ir.sh counts, one per run.
//
//   <node | ep9rt> unit.mjs <op> <n>     runs operation <op> n times, then prints "unit <op> <n> ok"
//   <node | ep9rt> unit.mjs list         prints the names of the operations
//
// The shell binary ep9 has no process.argv: prom-ir.sh puts the line
// `globalThis.PROM_ARGS = ["<op>", <n>];` before this text and runs the copy with --module. A
// run there ends with 2 calls of gc(): the second one first ends the lazy sweep of the first, so
// the freed cells of `ep9 --gc-stats` are the cells that the run made.
const resolved = Promise.resolve(1);
const ten = Array.from({ length: 10 }, (_, i) => Promise.resolve(i));
const id = (x) => x;
let sink;
const ops = {
  // The loop alone.
  async empty(n) { for (let i = 0; i < n; i++) sink = i; },
  // An await of a settled promise.
  async awaitRes(n) { for (let i = 0; i < n; i++) sink = await resolved; },
  // A then on a settled promise, and an await of its pending result.
  async thenRes(n) { for (let i = 0; i < n; i++) sink = await resolved.then(id); },
  // A call of an async function, and an await of its settled promise.
  async asyncCall(n) { const f = async () => 1; for (let i = 0; i < n; i++) sink = await f(); },
  // An await of a promise that a later job settles: an async function that awaits once.
  async awaitPending(n) {
    const f = async () => { await resolved; return 1; };
    for (let i = 0; i < n; i++) sink = await f();
  },
  // A then on a pending promise that is settled after the call.
  async thenPending(n) {
    let res;
    const ex = (r) => { res = r; };
    for (let i = 0; i < n; i++) {
      const d = new Promise(ex).then(id);
      res(i);
      sink = await d;
    }
  },
  // new Promise(executor) with a resolve in the executor; no job.
  async newPromise(n) { const ex = (r) => { r(1); }; for (let i = 0; i < n; i++) sink = new Promise(ex); },
  // Promise.all of 10 settled promises, and an await of its result.
  async all10(n) { for (let i = 0; i < n; i++) sink = await Promise.all(ten); },
};
const args = globalThis.PROM_ARGS ?? process.argv.slice(2);
const say = globalThis.PROM_ARGS ? print : (s) => console.log(s);
if (args[0] === 'list') say(Object.keys(ops).join(' '));
else {
  ops[args[0]](Number(args[1])).then(() => {
    sink = undefined;
    if (globalThis.PROM_ARGS) { gc(); gc(); }
    say(`unit ${args[0]} ${args[1]} ok`);
  });
}
