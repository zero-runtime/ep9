// loopsum with a step of 0.5 from the clock: the numbers are doubles, and no closed form is allowed.
const ROUNDS = 5;
const N = 100000000;
const CALLS = 2;

function sumTo(n: number, step: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    sum += i * step;
  }
  return sum;
}

const half = Date.now() > 0 ? 0.3 : 0;

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  let result = 0;
  for (let call = 0; call < CALLS; call++) {
    result = sumTo(N + round * 10 + call, half) - result;
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
