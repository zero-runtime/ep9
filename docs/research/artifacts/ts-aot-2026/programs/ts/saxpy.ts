// a[i] = a[i] * k + b[i] on Float64Array and on number[]. No step depends on the one before: vector code is allowed.
const ROUNDS = 5;
const N = 2000;
const REPEATS = 100000;

function saxpyTyped(a: Float64Array, b: Float64Array, k: number): void {
  const n = a.length;
  for (let i = 0; i < n; i++) {
    a[i] = a[i] * k + b[i];
  }
}

function saxpyArray(a: number[], b: number[], k: number): void {
  const n = a.length;
  for (let i = 0; i < n; i++) {
    a[i] = a[i] * k + b[i];
  }
}

function runTyped(seed: number): number {
  const a = new Float64Array(N);
  const b = new Float64Array(N);
  for (let i = 0; i < N; i++) {
    a[i] = i * 0.5 + seed;
    b[i] = 1 / (i + 1);
  }
  for (let r = 0; r < REPEATS; r++) {
    saxpyTyped(a, b, 0.999);
  }
  let sum = 0;
  for (let i = 0; i < N; i++) {
    sum += a[i];
  }
  return sum;
}

function runArray(seed: number): number {
  const a: number[] = [];
  const b: number[] = [];
  for (let i = 0; i < N; i++) {
    a.push(i * 0.5 + seed + 0.25);
    b.push(1 / (i + 1.5));
  }
  for (let r = 0; r < REPEATS; r++) {
    saxpyArray(a, b, 0.999);
  }
  let sum = 0;
  for (let i = 0; i < N; i++) {
    sum += a[i];
  }
  return sum;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const typed = runTyped(round);
  const middle = performance.now();
  const array = runArray(round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part f64 " + round + " " + (middle - start).toFixed(4));
  console.log("part array " + round + " " + (end - middle).toFixed(4));
  console.log("result " + round + " " + typed + " " + array);
}
