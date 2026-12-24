// JSON.stringify twin "list" (JSON-KEY-FAST, JSON-NUM-DIRECT): an array of 100 objects of one
// shape with 100 prices of 2 decimals that repeat from call to call; new objects every 10 calls.
// It checks its own output.
const prices = [];
for (let i = 0; i < 100; i++) prices.push((100 + i * 137 + (i % 7) * 11) / 100);
const titles = [];
for (let i = 0; i < 100; i++) titles.push("Product " + i);

function list(r) {
  const a = [];
  for (let i = 0; i < 100; i++) a.push({ id: r * 100 + i, name: titles[i], price: prices[i], active: (i + r) % 3 !== 0 });
  return a;
}

let total = 0;
let items = null;
for (let r = 0; r < 2000; r++) {
  if (r % 10 === 0) items = list(r / 10);
  const s = JSON.stringify(items);
  total = (total * 31 + s.length * 7 + s.charCodeAt((r * 13) % s.length)) % 1000003;
}
const want = 501766;
if (total !== want) throw new Error("t0-json-list: got " + total + ", want " + want);
print(total);
