// loopsum with one branch that depends on the sum so far: no closed form, the loop has to run.
const ROUNDS = 5;
const N = 100000000;
const CALLS = 2;

function sumTo(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    sum += i;
    if (sum > 1000000000000) {
      sum -= 1000000000000;
    }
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
