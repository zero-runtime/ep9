// The sum of i in a counted loop. All values are whole numbers below 2^53.
// A compiler that proves this can use 64-bit integers, and LLVM then replaces the loop by n * (n - 1) / 2.
const ROUNDS = 5;
const N = 100000000;
const CALLS = 2;

function sumTo(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    sum += i;
  }
  return sum;
}

const one = Date.now() > 0 ? 1 : 0;

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  let result = 0;
  for (let call = 0; call < CALLS; call++) {
    result = sumTo(N + one + round * 10 + call) - result;
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
