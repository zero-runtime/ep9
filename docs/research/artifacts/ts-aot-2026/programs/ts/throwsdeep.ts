// A small parser that gives up with its own error class, thrown through some calls, caught further up; the message is read.
const ROUNDS = 5;
const N = 100000;
class ParseError extends Error {
  at: number;
  constructor(message: string, at: number) {
    super(message);
    this.at = at;
  }
}
function digit(s: string, i: number): number {
  const c = s.charCodeAt(i);
  if (c < 48 || c > 57) throw new ParseError("not a digit at " + i, i);
  return c - 48;
}
function value(s: string, i: number, depth: number): number {
  if (depth > 0) return value(s, i, depth - 1) + 1;
  let v = 0;
  while (i < s.length) v = (v * 10 + digit(s, i++)) & 0xffffff;
  return v;
}
function run(texts: string[], n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    try {
      sum += value(texts[i & 7], 0, 4);
    } catch (e) {
      if (e instanceof ParseError) sum += e.at + e.message.length;
    }
    sum &= 0xffffff;
  }
  return sum;
}
for (let round = 0; round < ROUNDS; round++) {
  const texts = ["123", "45" + round, "9", "77x1", "8" + round, "1x", "31", "5" + round + "5"];
  const start = performance.now();
  const result = run(texts, N);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
