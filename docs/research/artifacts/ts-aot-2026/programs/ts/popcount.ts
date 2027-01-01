// The number of set bits, written as a loop. LLVM knows this loop as one instruction (popcnt, or a vector of them).
const ROUNDS = 5;
const SIZE = 4096;
const REPEATS = 500;

function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function makeData(seed: number): Int32Array {
  const data = new Int32Array(SIZE);
  let x = 31 + seed;
  for (let i = 0; i < SIZE; i++) {
    x = next(x);
    data[i] = x;
  }
  return data;
}

function countBits(data: Int32Array): number {
  let total = 0;
  for (let i = 0; i < data.length; i++) {
    let x = data[i];
    while (x !== 0) {
      x &= x - 1;
      total++;
    }
  }
  return total;
}

// The same count, but the loop also looks at the place of each bit: no single instruction does this.
function bitPlaces(data: Int32Array): number {
  let total = 0;
  for (let i = 0; i < data.length; i++) {
    let x = data[i];
    while (x !== 0) {
      total = (total * 3 + (x & -x)) | 0;
      x &= x - 1;
    }
  }
  return total;
}

function run(data: Int32Array, places: boolean): number {
  let all = 0;
  for (let r = 0; r < REPEATS; r++) {
    data[r] = r * 77;
    all = (all * 3 + (places ? bitPlaces(data) : countBits(data))) | 0;
  }
  return all;
}

for (let round = 0; round < ROUNDS; round++) {
  const data = makeData(round);
  const start = performance.now();
  const bits = run(data, false);
  const middle = performance.now();
  const places = run(data, true);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part bits " + round + " " + (middle - start).toFixed(4));
  console.log("part places " + round + " " + (end - middle).toFixed(4));
  console.log("result " + round + " " + bits + " " + places);
}
