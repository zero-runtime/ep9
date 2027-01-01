// Recursive calls and small whole numbers.
const ROUNDS = 5;
const N = 37;

function fib(n: number): number {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

const one = Date.now() > 0 ? 1 : 0;

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = fib(N - 1 + one) + fib(20 + round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
