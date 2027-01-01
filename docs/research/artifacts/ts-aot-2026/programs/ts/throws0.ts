// Every 8th call throws a new Error, and the caller catches it at once.
Error.stackTraceLimit = 0;
const ROUNDS = 5;
const N = 400000;

function check(x: number): number {
  if (x % 8 === 0) {
    throw new Error("bad number");
  }
  return x * 2;
}

function run(n: number, seed: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    try {
      sum += check(i + seed);
    } catch {
      sum += 1;
    }
  }
  return sum;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = run(N, round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
