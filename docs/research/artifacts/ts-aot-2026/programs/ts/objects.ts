// Object literals with optional fields, spread, destructuring, JSON.stringify and JSON.parse.
const ROUNDS = 5;
const ITEMS = 20000;
const TURNS = 10;

interface Item {
  id: number;
  name: string;
  price: number;
  count: number;
  tag?: string;
  discount?: number;
}

const TAGS: string[] = ["new", "sale", "old", "rare"];

function makeItems(seed: number): Item[] {
  const items: Item[] = [];
  for (let i = 0; i < ITEMS; i++) {
    const n = i + seed;
    const item: Item = { id: n, name: "item " + (n % 1000), price: (n % 500) + 0.25, count: (n % 7) + 1 };
    if (n % 3 === 0) {
      item.tag = TAGS[n % 4];
    }
    if (n % 5 === 0) {
      item.discount = 0.5;
    }
    items.push(item);
  }
  return items;
}

function total(items: Item[]): number {
  let sum = 0;
  for (const item of items) {
    const { price, count, discount = 0, tag } = item;
    sum += price * count * (1 - discount);
    if (tag !== undefined) {
      sum += tag.length;
    }
  }
  return sum;
}

function changeItems(items: Item[], turn: number): Item[] {
  const out: Item[] = [];
  for (const item of items) {
    if (item.id % 2 === turn % 2) {
      out.push({ ...item, price: item.price + 1, tag: "turn" });
    } else {
      out.push({ ...item, count: item.count + 1 });
    }
  }
  return out;
}

function throughJson(items: Item[]): Item[] {
  const text = JSON.stringify(items);
  const back = JSON.parse(text) as Item[];
  back[0].count += text.length;
  return back;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  let made = 0;
  let items: Item[] = [];
  for (let turn = 0; turn < TURNS; turn++) {
    items = makeItems(round + turn);
    made += total(items);
  }
  const t1 = performance.now();
  let changed = 0;
  for (let turn = 0; turn < TURNS; turn++) {
    items = changeItems(items, turn);
    changed += total(items);
  }
  const t2 = performance.now();
  let json = 0;
  for (let turn = 0; turn < TURNS; turn++) {
    items = throughJson(items);
    json += total(items);
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("part literal " + round + " " + (t1 - start).toFixed(4));
  console.log("part spread " + round + " " + (t2 - t1).toFixed(4));
  console.log("part json " + round + " " + (end - t2).toFixed(4));
  console.log("result " + round + " " + made + " " + changed + " " + json);
}
