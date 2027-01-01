// Five async functions, one inside the other, and the value is ready at once. The usual form of layered service code.
const ROUNDS = 5;
const N = 100000;
async function l5(x: number): Promise<number> { return (x * 3) & 0xffff; }
async function l4(x: number): Promise<number> { return (await l5(x + 1)) + 1; }
async function l3(x: number): Promise<number> { return (await l4(x + 1)) + 1; }
async function l2(x: number): Promise<number> { return (await l3(x + 1)) + 1; }
async function l1(x: number): Promise<number> { return (await l2(x + 1)) + 1; }
async function run(seed: number): Promise<number> {
  let sum = 0;
  for (let i = 0; i < N; i++) sum = (sum + (await l1(i ^ sum ^ seed))) & 0xffffff;
  return sum;
}
async function main(): Promise<void> {
  for (let round = 0; round < ROUNDS; round++) {
    const start = performance.now();
    const r = await run(round);
    const end = performance.now();
    console.log("time " + round + " " + (end - start).toFixed(4));
    console.log("result " + round + " " + r);
  }
}
main();
