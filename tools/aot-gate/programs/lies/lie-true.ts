// the same loop, with values that are numbers for sure
class Item {
  price: number;
  qty: number;
  constructor(price: number, qty: number) { this.price = price; this.qty = qty; }
}
const N: number = 200000;
const items: Item[] = [];
for (let i: number = 0; i < N; i++) items.push(new Item(i % 100, i % 7));
function total(list: Item[], k: number): number {
  let s: number = 0;
  for (let i: number = 0; i < list.length; i++) { const it: Item = list[i]; s += it.price * it.qty + k; }
  return s;
}
const times: string[] = [];
let all: number = 0;
for (let r: number = 0; r < 10; r++) {
  const t0: number = performance.now();
  for (let k: number = 0; k < 100; k++) all += total(items, k);
  times.push((performance.now() - t0).toFixed(2));
}
console.log("WARM " + times.join(" "));
console.log("RESULT " + all);
