// closures without the sort, and with a chain of callbacks that are picked at run time.
const ROUNDS = 5;
const N = 100000;
const TURNS = 20;

// A small random number maker on 32-bit whole numbers. The high bits are the good ones: use (x >> 8).
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function numbers(seed: number): number[] {
  const out: number[] = [];
  let x = 19 + seed;
  for (let i = 0; i < N; i++) {
    x = next(x);
    out.push((x >> 8) % 1000000);
  }
  return out;
}

function chain(input: number[], k: number): number {
  return input
    .map((x) => x * 3 + k)
    .filter((x) => x % 4 !== k % 4)
    .map((x, i) => x - i)
    .reduce((sum, x) => sum + x, 0);
}

function makeAdder(k: number): (x: number) => number {
  return (x) => x + k;
}

function twice(f: (x: number) => number): (x: number) => number {
  return (x) => f(f(x));
}

function calls(input: number[], k: number): number {
  const f = twice(twice(makeAdder(k)));
  let sum = 0;
  input.forEach((x) => {
    sum += f(x);
  });
  return sum;
}

// The first callback is picked while the program runs, so no compiler can join the loops through it.
const PICK: ((x: number) => number)[] = [(x) => x * 3 + 1, (x) => x * 5 - 2, (x) => x + 7, (x) => 9 - x];

function picked(input: number[], k: number): number {
  const f = PICK[k % 4];
  const g = PICK[(k >> 2) % 4];
  return input
    .map((x) => f(x))
    .filter((x) => g(x) % 4 !== 0)
    .map((x) => g(x))
    .reduce((sum, x) => sum + x, 0);
}

for (let round = 0; round < ROUNDS; round++) {
  const input = numbers(round);
  const start = performance.now();
  let chained = 0;
  for (let turn = 0; turn < TURNS; turn++) {
    chained += chain(input, turn);
  }
  const t1 = performance.now();
  let called = 0;
  for (let turn = 0; turn < TURNS; turn++) {
    called += calls(input, turn);
  }
  const t2 = performance.now();
  let sorted = 0;
  for (let turn = 0; turn < TURNS; turn++) {
    sorted += picked(input, turn + round);
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part chain " + round + " " + (t1 - start).toFixed(4));
  console.log("part calls " + round + " " + (t2 - t1).toFixed(4));
  console.log("part picked " + round + " " + (end - t2).toFixed(4));
  console.log("result " + round + " " + chained + " " + called + " " + sorted);
}
