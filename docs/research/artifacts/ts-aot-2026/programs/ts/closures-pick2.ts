// closures-pick, with a small callback written at each call, because scriptc needs that. The callbacks are chosen at run time: no compiler knows which function it calls.
const ROUNDS = 5;
const N = 100000;
const TURNS = 20;

type Fn = (x: number, i: number) => number;
type Test = (x: number, i: number) => boolean;

function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function numbers(seed: number): number[] {
  const out: number[] = [];
  let x = 19 + seed;
  for (let i = 0; i < N; i++) {
    x = next(x);
    out.push((x >> 8) % 1000000);
  }
  return out;
}

function makeMaps(k: number): Fn[] {
  return [(x) => x * 3 + k, (x, i) => x - i, (x) => x + k];
}

function makeTests(k: number): Test[] {
  return [(x) => x % 4 !== k % 4, (x) => x % 5 !== k % 5];
}

function chain(input: number[], k: number, pick: number): number {
  const maps = makeMaps(k);
  const tests = makeTests(k);
  const first = maps[(k + pick) % 3];
  const test = tests[(k + pick) % 2];
  const second = maps[(k + pick + 1) % 3];
  return input
    .map((x, i) => first(x, i))
    .filter((x, i) => test(x, i))
    .map((x, i) => second(x, i))
    .reduce((sum, x) => sum + x, 0);
}

const one = Date.now() > 0 ? 1 : 0;

for (let round = 0; round < ROUNDS; round++) {
  const input = numbers(round);
  const start = performance.now();
  let chained = 0;
  for (let turn = 0; turn < TURNS; turn++) {
    chained += chain(input, turn, one);
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + chained);
}
