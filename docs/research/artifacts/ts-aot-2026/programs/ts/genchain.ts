// A line of generators, as in a data pipeline: 1, 3 and 6 stages behind one source.
const ROUNDS = 5;
const N = 400000;

function* source(n: number, seed: number): Generator<number> {
  let x = 29 + seed;
  for (let i = 0; i < n; i++) {
    x = (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
    yield x >> 8;
  }
}
function* add(it: Generator<number>, k: number): Generator<number> {
  for (const v of it) yield (v + k) & 0xffff;
}
function* odd(it: Generator<number>): Generator<number> {
  for (const v of it) if ((v & 7) !== 3) yield v;
}
function one(n: number, seed: number): number {
  let sum = 0;
  for (const v of add(source(n, seed), 5)) sum += v;
  return sum;
}
function three(n: number, seed: number): number {
  let sum = 0;
  for (const v of add(odd(add(source(n, seed), 5)), 7)) sum += v;
  return sum;
}
function six(n: number, seed: number): number {
  let sum = 0;
  for (const v of add(odd(add(add(odd(add(source(n, seed), 5)), 7), 11)), 13)) sum += v;
  return sum;
}
for (let round = 0; round < ROUNDS; round++) {
  const t0 = performance.now();
  const a = one(N, round);
  const t1 = performance.now();
  const b = three(N, round);
  const t2 = performance.now();
  const c = six(N, round);
  const t3 = performance.now();
  console.log("time " + round + " " + (t3 - t0).toFixed(4));
  console.log("part one " + round + " " + (t1 - t0).toFixed(4));
  console.log("part three " + round + " " + (t2 - t1).toFixed(4));
  console.log("part six " + round + " " + (t3 - t2).toFixed(4));
  console.log("result " + round + " " + a + " " + b + " " + c);
}
