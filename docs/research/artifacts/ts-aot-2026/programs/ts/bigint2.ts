// splitmix with a state that depends on the number before: no vector code is possible. And products with a full 128-bit result.
const ROUNDS = 5;
const SIZE = 2000000;

const GOLDEN = 0x9e3779b97f4a7c15n;
const MIX1 = 0xbf58476d1ce4e5b9n;
const MIX2 = 0x94d049bb133111ebn;

function chained(seed: bigint, turns: number): bigint {
  let state = seed;
  let all = 0n;
  for (let i = 0; i < turns; i++) {
    state = BigInt.asUintN(64, (state ^ all) + GOLDEN);
    let z = state;
    z = BigInt.asUintN(64, (z ^ (z >> 30n)) * MIX1);
    z = BigInt.asUintN(64, (z ^ (z >> 27n)) * MIX2);
    all = all ^ z ^ (z >> 31n);
  }
  return all;
}

// The high half of a 64 x 64 bit product: needs more than 64 bits.
function wide(seed: bigint, turns: number): bigint {
  let x = seed + GOLDEN;
  for (let i = 0; i < turns; i++) {
    const p = x * MIX1;
    x = BigInt.asUintN(64, (p >> 64n) ^ p ^ BigInt(i));
  }
  return x;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const a = chained(BigInt(round), SIZE);
  const middle = performance.now();
  const b = wide(BigInt(round), SIZE);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part chained " + round + " " + (middle - start).toFixed(4));
  console.log("part wide " + round + " " + (end - middle).toFixed(4));
  console.log("result " + round + " " + a.toString() + " " + b.toString());
}
