// M4 exit 5: the target of tools/cdp/scripts/busy-builtins.json. The program spends its time in
// builtins, or in callbacks of builtins that have no loop and no call. The client sets `kind`.
globalThis.kind = "indexOf";
const holes = [];
holes.length = 20000;
const big = Array.from({ length: 3000 }, (_, i) => ({ id: i, name: "n" + i }));
const text = JSON.stringify(big);
const endless = { length: 1e9 };
// (2^18 ways. A request waits for the end of a match, also in a build with no optimization.)
const tries = "a".repeat(18) + "b";
const map = new Map(big.map((x) => [x.id, x]));
class Next extends Error {}
let count = 0;
const work = {
  indexOf: () => holes.indexOf(1),
  join: () => holes.join(""),
  parse: () => JSON.parse(text),
  stringify: () => JSON.stringify(big),
  sort: () => big.map((x) => x.id).sort(),
  compare: () => big.slice().sort((a, b) => b.id - a.id),
  mapEach: () => map.forEach((x) => { count += x.id; }),
  replace: () => text.replace(/n/g, () => ""),
  match: () => /^(a+)+$/.test(tries),
  from: () => {
    Array.from(endless, () => {
      if (kind !== "from") throw new Next();
    });
  },
  eval: () => eval("count + 1"),
};
console.log("start");
while (kind !== "end") {
  try {
    work[kind]();
  } catch (e) {
    if (!(e instanceof Next)) throw e;
  }
}
console.log("end");
