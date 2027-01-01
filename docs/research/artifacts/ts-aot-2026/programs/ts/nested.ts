// Nested counted loops with a modulo: the "nested loops" program of many language comparisons.
const ROUNDS = 5;
const OUTER = 1000;
const INNER = 100000;

function loops(u: number, r: number): number {
  const a: number[] = [];
  for (let i = 0; i < OUTER; i++) {
    a.push(0);
  }
  for (let i = 0; i < OUTER; i++) {
    for (let j = 0; j < INNER; j++) {
      a[i] = a[i] + (j % u);
    }
    a[i] = a[i] + r + i;
  }
  let sum = 0;
  for (let i = 0; i < OUTER; i++) {
    sum += a[i];
  }
  return sum;
}

const one = Date.now() > 0 ? 1 : 0;

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = loops(39 + one + round, round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
