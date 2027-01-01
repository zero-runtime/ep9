// The spectral norm of an endless matrix, from the Computer Language Benchmarks Game.
const ROUNDS = 5;
const N = 1000;
const TURNS = 40;

function a(i: number, j: number): number {
  return 1 / (((i + j) * (i + j + 1)) / 2 + i + 1);
}

function mulAv(v: number[], out: number[]): void {
  for (let i = 0; i < v.length; i++) {
    let sum = 0;
    for (let j = 0; j < v.length; j++) {
      sum += a(i, j) * v[j];
    }
    out[i] = sum;
  }
}

function mulAtv(v: number[], out: number[]): void {
  for (let i = 0; i < v.length; i++) {
    let sum = 0;
    for (let j = 0; j < v.length; j++) {
      sum += a(j, i) * v[j];
    }
    out[i] = sum;
  }
}

function norm(n: number): number {
  const u: number[] = [];
  const v: number[] = [];
  const t: number[] = [];
  for (let i = 0; i < n; i++) {
    u.push(1);
    v.push(0);
    t.push(0);
  }
  for (let turn = 0; turn < TURNS; turn++) {
    mulAv(u, t);
    mulAtv(t, v);
    mulAv(v, t);
    mulAtv(t, u);
  }
  let vBv = 0;
  let vv = 0;
  for (let i = 0; i < n; i++) {
    vBv += u[i] * v[i];
    vv += v[i] * v[i];
  }
  return Math.sqrt(vBv / vv);
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = norm(N + round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
