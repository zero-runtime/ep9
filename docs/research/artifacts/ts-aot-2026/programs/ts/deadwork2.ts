// deadwork with every element and every field read: the work has to be done.
const ROUNDS = 5;
const N = 2000000;
const CALLS = 20;

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}

function roots(n: number, seed: number): number[] {
  const out = new Array<number>(n);
  for (let i = 0; i < n; i++) {
    out[i] = Math.sqrt(i * 1.5 + seed) * 0.5;
  }
  return out;
}

function total(values: number[]): number {
  let sum = 0;
  for (let i = 0; i < values.length; i++) {
    sum += values[i];
  }
  return sum;
}

function points(n: number, seed: number): number {
  let count = 0;
  for (let i = 0; i < n; i++) {
    const p = new Point(i + seed, i * 0.5);
    const q = new Point(p.x * p.y, Math.sqrt(p.x + 1) / (p.y + 1));
    if (q.y * p.x > p.y + q.x) {
      count++;
    }
  }
  return count;
}

const one = Date.now() > 0 ? 1 : 0;

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  let result = 0;
  for (let call = 0; call < CALLS; call++) {
    result += total(roots(N + one + round, call));
  }
  const middle = performance.now();
  for (let call = 0; call < CALLS; call++) {
    result += points(N + one + round, call);
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part array " + round + " " + (middle - start).toFixed(4));
  console.log("part objects " + round + " " + (end - middle).toFixed(4));
  console.log("result " + round + " " + result);
}
