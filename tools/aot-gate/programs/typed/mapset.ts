// Map and Set with string keys and with number keys.
const ROUNDS = 5;
const STRING_STEPS = 400000;
const NUMBER_STEPS = 1000000;

// A small random number maker on 32-bit whole numbers. The high bits are the good ones: use (x >> 8).
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

// Count keys that are made while the program runs.
function countStrings(seed: number): number {
  const counts = new Map<string, number>();
  let x = 11 + seed;
  for (let i = 0; i < STRING_STEPS; i++) {
    x = next(x);
    const key = "user:" + ((x >> 8) % 20000);
    const old = counts.get(key);
    counts.set(key, old === undefined ? 1 : old + 1);
  }
  let hash = counts.size;
  for (const [key, count] of counts) {
    hash = (hash * 31 + key.length * 7 + count) | 0;
  }
  return hash;
}

function countNumbers(seed: number): number {
  const sums = new Map<number, number>();
  let x = 13 + seed;
  for (let i = 0; i < NUMBER_STEPS; i++) {
    x = next(x);
    const key = (x >> 8) % 50000;
    sums.set(key, (sums.get(key) ?? 0) + (i & 15));
  }
  let hash = sums.size;
  for (const [key, sum] of sums) {
    hash = (hash * 31 + key + sum) | 0;
  }
  return hash;
}

function useSets(seed: number): number {
  const seen = new Set<number>();
  const names = new Set<string>();
  let x = 17 + seed;
  let hits = 0;
  for (let i = 0; i < NUMBER_STEPS; i++) {
    x = next(x);
    const key = (x >> 8) % 100000;
    if (seen.has(key)) {
      hits++;
      if (i % 8 === 0) {
        seen.delete(key);
      }
    } else {
      seen.add(key);
    }
    if (i % 8 === 0) {
      names.add("n" + (key % 5000));
    }
  }
  let hash = hits;
  for (const key of seen) {
    hash = (hash * 31 + key) | 0;
  }
  for (const name of names) {
    hash = (hash * 31 + name.length) | 0;
  }
  return hash;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const a = countStrings(round);
  const t1 = performance.now();
  const b = countNumbers(round);
  const t2 = performance.now();
  const c = useSets(round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part mapstring " + round + " " + (t1 - start).toFixed(4));
  console.log("part mapnumber " + round + " " + (t2 - t1).toFixed(4));
  console.log("part set " + round + " " + (end - t2).toFixed(4));
  console.log("result " + round + " " + a + " " + b + " " + c);
}
