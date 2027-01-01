// bigint64 with BigInt.asUintN(64, ...) around each operation: the same work and the same results, a form that V8 keeps in 64-bit registers.
const ROUNDS = 5;
const SIZE = 2000000;

const FNV_START = 0xcbf29ce484222325n;
const FNV_PRIME = 0x100000001b3n;
const GOLDEN = 0x9e3779b97f4a7c15n;
const MIX1 = 0xbf58476d1ce4e5b9n;
const MIX2 = 0x94d049bb133111ebn;

// A small random number maker on 32-bit whole numbers. The high bits are the good ones: use (x >> 8).
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function makeData(seed: number): Uint8Array {
  const data = new Uint8Array(SIZE);
  let x = 29 + seed;
  for (let i = 0; i < SIZE; i++) {
    x = next(x);
    data[i] = (x >> 8) & 255;
  }
  return data;
}

function fnv1a(data: Uint8Array): bigint {
  let h = FNV_START;
  for (let i = 0; i < data.length; i++) {
    h = BigInt.asUintN(64, h ^ BigInt.asUintN(64, BigInt(data[i])));
    h = BigInt.asUintN(64, h * FNV_PRIME);
  }
  return h;
}

function splitmix(seed: bigint, turns: number): bigint {
  let state = BigInt.asUintN(64, seed);
  let all = 0n;
  for (let i = 0; i < turns; i++) {
    state = BigInt.asUintN(64, state + GOLDEN);
    let z = state;
    z = BigInt.asUintN(64, z ^ BigInt.asUintN(64, z >> 30n));
    z = BigInt.asUintN(64, z * MIX1);
    z = BigInt.asUintN(64, z ^ BigInt.asUintN(64, z >> 27n));
    z = BigInt.asUintN(64, z * MIX2);
    z = BigInt.asUintN(64, z ^ BigInt.asUintN(64, z >> 31n));
    all = BigInt.asUintN(64, all ^ z);
  }
  return all;
}

for (let round = 0; round < ROUNDS; round++) {
  const data = makeData(round);
  const start = performance.now();
  const a = fnv1a(data);
  const middle = performance.now();
  const b = splitmix(BigInt(round), SIZE);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part fnv1a " + round + " " + (middle - start).toFixed(4));
  console.log("part splitmix " + round + " " + (end - middle).toFixed(4));
  console.log("result " + round + " " + a.toString() + " " + b.toString());
}
