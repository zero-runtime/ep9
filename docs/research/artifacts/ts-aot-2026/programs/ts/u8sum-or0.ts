// u8/sum with "| 0" after each step.
// Sum and xor are whole-number work: vector code is allowed. The histogram is not easy to do with vectors.
const ROUNDS = 5;
const SIZE = 32768;
const REPEATS = 4000;

function sumBytes(data: Uint8Array): number {
  let sum = 0;
  for (let i = 0; i < data.length; i++) {
    sum = (sum + data[i]) | 0;
  }
  return sum;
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

for (let round = 0; round < ROUNDS; round++) {
  const data = makeData(round);
  const start = performance.now();
  const sum = runSum(data);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + sum);
}
