// mapset, only the number map, and its keys are not whole numbers.
const ROUNDS = 5;
const NUMBER_STEPS = 1000000;

// A small random number maker on 32-bit whole numbers. The high bits are the good ones: use (x >> 8).
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function countNumbers(seed: number): number {
  const sums = new Map<number, number>();
  let x = 13 + seed;
  for (let i = 0; i < NUMBER_STEPS; i++) {
    x = next(x);
    const key = ((x >> 8) % 50000) / 3 + 0.1;
    sums.set(key, (sums.get(key) ?? 0) + (i & 15));
  }
  let hash = sums.size;
  for (const [key, sum] of sums) {
    hash = (hash * 31 + Math.floor(key * 3) + sum) | 0;
  }
  return hash;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const b = countNumbers(round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + b);
}
