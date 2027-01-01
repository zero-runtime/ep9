// Sum, xor and byte histogram of a Uint8Array.
// Sum and xor are whole-number work: vector code is allowed. The histogram is not easy to do with vectors.
const ROUNDS = 5;
const SIZE = 32768;
const REPEATS = 4000;

function sumBytes(data: Uint8Array): number {
  let sum = 0;
  for (let i = 0; i < data.length; i++) {
    sum += data[i];
  }
  return sum;
}

function xorBytes(data: Uint8Array): number {
  let x = 0;
  for (let i = 0; i < data.length; i++) {
    x ^= data[i];
  }
  return x;
}

function countBytes(data: Uint8Array, counts: Uint32Array): void {
  for (let i = 0; i < data.length; i++) {
    counts[data[i]]++;
  }
}

// A small random number maker on 32-bit whole numbers. The high bits are the good ones: use (x >> 8).
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function makeData(seed: number): Uint8Array {
  const data = new Uint8Array(SIZE);
  let x = 12345 + seed;
  for (let i = 0; i < SIZE; i++) {
    x = next(x);
    data[i] = (x >> 8) & 255;
  }
  return data;
}

// One byte changes before each pass, so that no pass can be left out.
function runSum(data: Uint8Array): number {
  let sum = 0;
  for (let r = 0; r < REPEATS; r++) {
    data[r] = r & 255;
    sum += sumBytes(data);
  }
  return sum;
}

function runXor(data: Uint8Array): number {
  let xor = 0;
  for (let r = 0; r < REPEATS; r++) {
    data[r] = (r * 7) & 255;
    xor = (xor * 3 + xorBytes(data)) & 0xffffff;
  }
  return xor;
}

function runCounts(data: Uint8Array): number {
  const counts = new Uint32Array(256);
  for (let r = 0; r < REPEATS; r++) {
    data[r] = (r * 5) & 255;
    countBytes(data, counts);
  }
  let hash = 0;
  for (let i = 0; i < 256; i++) {
    hash = (hash * 31 + counts[i]) | 0;
  }
  return hash;
}

for (let round = 0; round < ROUNDS; round++) {
  const data = makeData(round);
  const start = performance.now();
  const sum = runSum(data);
  const t1 = performance.now();
  const xor = runXor(data);
  const t2 = performance.now();
  const hist = runCounts(data);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part sum " + round + " " + (t1 - start).toFixed(4));
  console.log("part xor " + round + " " + (t2 - t1).toFixed(4));
  console.log("part histogram " + round + " " + (end - t2).toFixed(4));
  console.log("result " + round + " " + sum + " " + xor + " " + hist);
}
