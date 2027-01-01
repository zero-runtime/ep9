// 300 x 300 matrix product, three ways:
//   array: number[][], row by column (the plain way; the sum is a chain of additions, JS rules forbid vector code)
//   f64:   one Float64Array, row by column
//   f64row: one Float64Array, loop order i, k, j (no chain: vector code is allowed)
const ROUNDS = 5;
const N = 300;
const REPEATS = 2;

function makeArray(seed: number): number[][] {
  const m: number[][] = [];
  for (let i = 0; i < N; i++) {
    const row: number[] = [];
    for (let j = 0; j < N; j++) {
      row.push((i * 3 + j * 7 + seed) / 11 + 0.5);
    }
    m.push(row);
  }
  return m;
}

function zeroArray(): number[][] {
  const m: number[][] = [];
  for (let i = 0; i < N; i++) {
    const row: number[] = [];
    for (let j = 0; j < N; j++) {
      row.push(0);
    }
    m.push(row);
  }
  return m;
}

function mulArray(a: number[][], b: number[][], c: number[][]): void {
  for (let i = 0; i < N; i++) {
    const rowA = a[i];
    const rowC = c[i];
    for (let j = 0; j < N; j++) {
      let sum = 0;
      for (let k = 0; k < N; k++) {
        sum += rowA[k] * b[k][j];
      }
      rowC[j] = sum;
    }
  }
}

function makeTyped(seed: number): Float64Array {
  const m = new Float64Array(N * N);
  for (let i = 0; i < N; i++) {
    for (let j = 0; j < N; j++) {
      m[i * N + j] = (i * 3 + j * 7 + seed) / 11 + 0.5;
    }
  }
  return m;
}

function mulTyped(a: Float64Array, b: Float64Array, c: Float64Array): void {
  for (let i = 0; i < N; i++) {
    for (let j = 0; j < N; j++) {
      let sum = 0;
      for (let k = 0; k < N; k++) {
        sum += a[i * N + k] * b[k * N + j];
      }
      c[i * N + j] = sum;
    }
  }
}

function mulTypedRow(a: Float64Array, b: Float64Array, c: Float64Array): void {
  c.fill(0);
  for (let i = 0; i < N; i++) {
    for (let k = 0; k < N; k++) {
      const x = a[i * N + k];
      for (let j = 0; j < N; j++) {
        c[i * N + j] += x * b[k * N + j];
      }
    }
  }
}

function runArray(seed: number): number {
  const a = makeArray(seed);
  const b = makeArray(seed + 1);
  const c = zeroArray();
  let sum = 0;
  for (let r = 0; r < REPEATS; r++) {
    a[r][r] += 1;
    mulArray(a, b, c);
    for (let i = 0; i < N; i++) {
      sum += c[i][(i * 7) % N];
    }
  }
  return sum;
}

function runTyped(seed: number, byRow: boolean): number {
  const a = makeTyped(seed);
  const b = makeTyped(seed + 1);
  const c = new Float64Array(N * N);
  let sum = 0;
  for (let r = 0; r < REPEATS; r++) {
    a[r * N + r] += 1;
    if (byRow) {
      mulTypedRow(a, b, c);
    } else {
      mulTyped(a, b, c);
    }
    for (let i = 0; i < N; i++) {
      sum += c[i * N + ((i * 7) % N)];
    }
  }
  return sum;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const array = runArray(round);
  const t1 = performance.now();
  const typed = runTyped(round, false);
  const t2 = performance.now();
  const typedRow = runTyped(round, true);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part array " + round + " " + (t1 - start).toFixed(4));
  console.log("part f64 " + round + " " + (t2 - t1).toFixed(4));
  console.log("part f64row " + round + " " + (end - t2).toFixed(4));
  console.log("result " + round + " " + array + " " + typed + " " + typedRow);
}
