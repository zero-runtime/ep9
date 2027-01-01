// Count the set bits of 4096 whole numbers by the loop of Kernighan. LLVM knows this loop as one instruction (popcnt).
const ROUNDS = 5;
const SIZE = 4096;
const REPEATS = 1000;

function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function bits(value: number): number {
  let x = value;
  let count = 0;
  while (x !== 0) {
    x &= x - 1;
    count++;
  }
  return count;
}

function countAll(data: Int32Array): number {
  let sum = 0;
  for (let i = 0; i < data.length; i++) {
    sum = (sum + bits(data[i])) | 0;
  }
  return sum;
}

for (let round = 0; round < ROUNDS; round++) {
  const data = new Int32Array(SIZE);
  let x = 31 + round;
  for (let i = 0; i < SIZE; i++) {
    x = next(x);
    data[i] = x;
  }
  const start = performance.now();
  let sum = 0;
  for (let r = 0; r < REPEATS; r++) {
    data[r] = r * 77 + round;
    sum = (sum * 3 + countAll(data)) | 0;
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + sum);
}
