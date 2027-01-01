// fib with an argument that depends on the result of the round before: the call cannot be moved out of the loop.
const ROUNDS = 5;
const N = 37;

function fib(n: number): number {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

const one = Date.now() > 0 ? 1 : 0;

let last = one;
for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = fib(N - 1 + (last > 0 ? 1 : 0)) + fib(20 + round);
  last = result;
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
