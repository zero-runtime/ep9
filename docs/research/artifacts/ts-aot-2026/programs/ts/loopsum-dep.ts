// loopsum, but each step needs the sum of the step before in a way that has no closed form.
const ROUNDS = 5;
const N = 100000000;
const CALLS = 2;

function sumTo(n: number, seed: number): number {
  let sum = seed;
  for (let i = 0; i < n; i++) {
    sum = (sum + (sum ^ i)) & 0x3fffffff;
  }
  return sum;
}

const one = Date.now() > 0 ? 1 : 0;

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  let result = 0;
  for (let call = 0; call < CALLS; call++) {
    result = sumTo(N + one + round * 10 + call, result + round);
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
