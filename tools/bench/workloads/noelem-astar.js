// No-elements fuse twins "noelem-astar" and "noelem-astar-proxy" (E1 NOELEM-SCOPED): A* on a
// 64 x 64 grid with a binary heap, in the shape of a path-finding benchmark (own text): `push`,
// `pop` and `indexOf` on the heap's array, and one short neighbour list per node made with
// `push`. It checks its output.
//
// The 2 files differ in one line, the one that sets `roots`. Both make the 3 proxies of the
// JetStream 3 driver and both build `globalThis.JetStream`. In the -proxy file the proxies are
// the prototypes of its 3 objects, as in the driver, so a Proxy is a prototype in this realm; in
// the other file those prototypes are null. No object of the search has a Proxy on its chain.
const throwOnAccess = (name) =>
  new Proxy(
    {},
    {
      get(target, property) {
        throw new Error(name + "." + String(property) + " is not defined.");
      },
    },
  );
const proxies = [throwOnAccess("JetStream"), throwOnAccess("JetStream.preload"), throwOnAccess("JetStream.resources")];
const roots = [null, null, null];
globalThis.JetStream = {
  __proto__: roots[0],
  preload: { __proto__: roots[1] },
  resources: { __proto__: roots[2] },
};

const SIZE = 64;

class BinaryHeap {
  constructor() {
    this.content = [];
  }
  size() {
    return this.content.length;
  }
  push(node) {
    this.content.push(node);
    this.sinkDown(this.content.length - 1);
  }
  pop() {
    const content = this.content;
    const result = content[0];
    const end = content.pop();
    if (content.length > 0) {
      content[0] = end;
      this.bubbleUp(0);
    }
    return result;
  }
  rescore(node) {
    this.sinkDown(this.content.indexOf(node));
  }
  sinkDown(n) {
    const content = this.content;
    const node = content[n];
    while (n > 0) {
      const parentN = ((n + 1) >> 1) - 1;
      const parent = content[parentN];
      if (node.f >= parent.f) break;
      content[parentN] = node;
      content[n] = parent;
      n = parentN;
    }
  }
  bubbleUp(n) {
    const content = this.content;
    const length = content.length;
    const node = content[n];
    for (;;) {
      const child2 = (n + 1) << 1;
      const child1 = child2 - 1;
      let swap = -1;
      let best = node.f;
      if (child1 < length && content[child1].f < best) {
        swap = child1;
        best = content[child1].f;
      }
      if (child2 < length && content[child2].f < best) swap = child2;
      if (swap < 0) break;
      content[n] = content[swap];
      content[swap] = node;
      n = swap;
    }
  }
}

function makeGrid(seed) {
  const grid = [];
  let r = seed;
  for (let x = 0; x < SIZE; x++) {
    grid[x] = [];
    for (let y = 0; y < SIZE; y++) {
      r = (r * 1103 + 12345) % 1048573;
      const open = (x === 0 && y === 0) || (x === SIZE - 1 && y === SIZE - 1) || r % 10 > 1;
      grid[x][y] = { x, y, cost: 1 + (r % 7), open, f: 0, g: 0, h: 0, visited: false, closed: false, parent: null };
    }
  }
  return grid;
}

function reset(grid) {
  for (let x = 0; x < SIZE; x++) {
    const column = grid[x];
    for (let y = 0; y < SIZE; y++) {
      const node = column[y];
      node.f = 0;
      node.g = 0;
      node.h = 0;
      node.visited = false;
      node.closed = false;
      node.parent = null;
    }
  }
}

function neighbours(grid, node) {
  const out = [];
  const x = node.x;
  const y = node.y;
  if (x > 0) out.push(grid[x - 1][y]);
  if (x < SIZE - 1) out.push(grid[x + 1][y]);
  if (y > 0) out.push(grid[x][y - 1]);
  if (y < SIZE - 1) out.push(grid[x][y + 1]);
  return out;
}

function search(grid, start, end) {
  reset(grid);
  const heap = new BinaryHeap();
  heap.push(start);
  let steps = 0;
  while (heap.size() > 0) {
    const node = heap.pop();
    steps++;
    if (node === end) {
      const path = [];
      for (let cur = node; cur.parent !== null; cur = cur.parent) path.push(cur);
      return steps * 1000 + path.length + node.g;
    }
    node.closed = true;
    const list = neighbours(grid, node);
    for (let i = 0; i < list.length; i++) {
      const next = list[i];
      if (next.closed || !next.open) continue;
      const g = node.g + next.cost;
      const first = !next.visited;
      if (!first && g >= next.g) continue;
      next.visited = true;
      next.parent = node;
      if (first) next.h = Math.abs(next.x - end.x) + Math.abs(next.y - end.y);
      next.g = g;
      next.f = g + next.h;
      if (first) heap.push(next);
      else heap.rescore(next);
    }
  }
  return steps;
}

const grid = makeGrid(7);
const last = SIZE - 1;
const trips = [
  [grid[0][0], grid[last][last]],
  [grid[last][last], grid[0][0]],
  [grid[0][0], grid[last][last >> 1]],
  [grid[last][last], grid[last >> 1][0]],
  [grid[0][0], grid[last >> 1][last]],
  [grid[last][last], grid[0][last >> 1]],
];
let total = 0;
for (const [start, end] of trips) total = (total * 31 + search(grid, start, end)) % 1000003;
const want = 156394;
if (total !== want) throw new Error("noelem-astar: got " + total + ", want " + want);
print(total);
