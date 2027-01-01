// Binary trees: many small objects, most of them dead soon.
const ROUNDS = 5;
const MAX_DEPTH = 17;

class Tree {
  left: Tree | null;
  right: Tree | null;
  constructor(left: Tree | null, right: Tree | null) {
    this.left = left;
    this.right = right;
  }
}

function build(depth: number): Tree {
  if (depth === 0) {
    return new Tree(null, null);
  }
  return new Tree(build(depth - 1), build(depth - 1));
}

function count(tree: Tree): number {
  if (tree.left === null || tree.right === null) {
    return 1;
  }
  return 1 + count(tree.left) + count(tree.right);
}

function run(extra: number): number {
  const longLived = build(MAX_DEPTH);
  let hash = extra;
  for (let depth = 5; depth <= MAX_DEPTH; depth += 4) {
    const turns = 2 ** (MAX_DEPTH - depth + 4) + extra;
    let nodes = 0;
    for (let i = 0; i < turns; i++) {
      nodes += count(build(depth));
    }
    hash = (hash * 31 + nodes) | 0;
  }
  return hash + count(longLived);
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = run(round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
