// map, filter, reduce and sort with callbacks; callbacks that use variables from outside.
const ROUNDS = 5;
const N = 100000;
const TURNS = 20;

interface Person {
  id: number;
  age: number;
  score: number;
}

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

function sortNumbers(input: number[]): number {
  const copy = input.slice();
  copy.sort((a, b) => a - b);
  let hash = 0;
  for (let i = 0; i < copy.length; i += 97) {
    hash = (hash * 31 + copy[i]) | 0;
  }
  return hash;
}

function sortPeople(input: number[]): number {
  const people: Person[] = input.map((x, id) => ({ id, age: x % 90, score: x % 1000 }));
  people.sort((a, b) => (a.age !== b.age ? a.age - b.age : b.score - a.score));
  let hash = 0;
  for (let i = 0; i < people.length; i += 97) {
    hash = (hash * 31 + people[i].id) | 0;
  }
  return hash;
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
  const sorted = sortNumbers(input) * 3 + sortPeople(input);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part chain " + round + " " + (t1 - start).toFixed(4));
  console.log("part calls " + round + " " + (t2 - t1).toFixed(4));
  console.log("part sort " + round + " " + (end - t2).toFixed(4));
  console.log("result " + round + " " + chained + " " + called + " " + sorted);
}
