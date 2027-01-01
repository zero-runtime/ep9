// Item.price is declared as a number, but the data can hold strings. The kind of the data is known at run time only.
class Item {
  price: number;
  qty: number;
  constructor(price: number, qty: number) { this.price = price; this.qty = qty; }
}
type Raw = { price: number; qty: number };
const N: number = 200000;
const mode: number = Number(process.argv[2] ?? "0"); // 0 no lie, 1 the last item, 2 one of 100, 3 every second
function text(): string {
  const p: string[] = [];
  for (let i: number = 0; i < N; i++) {
    const lie: boolean = mode === 1 ? i === N - 1 : mode === 2 ? i % 100 === 0 : mode === 3 ? i % 2 === 0 : false;
    p.push(lie ? '{"price":"' + (i % 100) + '","qty":' + (i % 7) + "}" : '{"price":' + (i % 100) + ',"qty":' + (i % 7) + "}");
  }
  return "[" + p.join(",") + "]";
}
const raw: Raw[] = JSON.parse(text()) as Raw[];
const items: Item[] = [];
for (let i: number = 0; i < raw.length; i++) items.push(new Item(raw[i].price, raw[i].qty));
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
