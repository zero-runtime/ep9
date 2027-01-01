// A recursive generator over a tree: yield* at each level. The usual way to walk a tree lazily.
const ROUNDS = 5;
interface Tree { key: number; left: Tree | null; right: Tree | null; }
function build(depth: number, key: number): Tree {
  return depth === 0 ? { key, left: null, right: null } : { key, left: build(depth - 1, key * 2), right: build(depth - 1, key * 2 + 1) };
}
function* walk(t: Tree | null): Generator<number> {
  if (t !== null) {
    yield* walk(t.left);
    yield t.key;
    yield* walk(t.right);
  }
}
function run(t: Tree, k: number): number {
  let sum = 0;
  for (const v of walk(t)) sum += (v ^ k) & 1023;
  return sum;
}
for (let round = 0; round < ROUNDS; round++) {
  const tree = build(15, 1);
  const start = performance.now();
  const r = run(tree, round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + r);
}
