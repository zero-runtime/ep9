// JSON.stringify twin "walk" (JSON-KEY-FAST, JSON-NUM-DIRECT): one big tree, many calls. The tree
// comes from a seeded generator. Its mix of object sizes, key lengths and value kinds is close to
// the JetStream json-stringify-inspector payload (counted, not copied). Counted in this tree: 3,000
// objects of 98 key orders, 3.9 keys of 7.6 units each; values 39% strings, 28% integers, 8% doubles
// (most of 16-17 digits), 21% objects, 5% arrays. It checks its own output.
let seed = 20261217;
function rnd(n) {
  seed ^= seed << 13;
  seed ^= seed >>> 17;
  seed ^= seed << 5;
  return (seed >>> 0) % n;
}

// 147 key names, mean about 7.4 units.
const SYLLABLES = ["re", "quest", "time", "stamp", "id", "node", "name", "type", "size", "url", "frame", "start", "end", "line", "ma", "lo"];
const names = [];
const seen = new Set();
while (names.length < 147) {
  let k = SYLLABLES[rnd(16)];
  const want = 2 + rnd(7);
  while (k.length < want) {
    const s = SYLLABLES[rnd(16)];
    k += s[0].toUpperCase() + s.slice(1);
  }
  if (!seen.has(k)) {
    seen.add(k);
    names.push(k);
  }
}

// 100 key orders: 1 to 7 keys, each with a fixed kind (0 string, 1 integer, 2 double, 3 object, 4 array).
const orders = [];
for (let i = 0; i < 100; i++) {
  const keys = [];
  const n = 1 + rnd(4) + rnd(4);
  while (keys.length < n) {
    const k = names[rnd(147)];
    if (keys.some((e) => e.k === k)) continue;
    const r = rnd(100);
    keys.push({ k, t: r < 37 ? 0 : r < 64 ? 1 : r < 74 ? 2 : r < 93 ? 3 : 4 });
  }
  orders.push(keys);
}

const WORDS = ["http://localhost:8080/", "Network", "GET", "script", "application/javascript", "main", "frame-", "0x7f", "\"quoted\""];
let objects = 0;
const queue = [];
function object() {
  const o = {};
  objects++;
  queue.push(o);
  return o;
}
function value(t) {
  if (t >= 3 && objects >= 3000) t = rnd(2);
  if (t === 0) return WORDS[rnd(rnd(60) === 0 ? 9 : 8)] + rnd(1000);
  if (t === 1) return rnd(8) === 0 ? rnd(100000) : rnd(500);
  if (t === 2) return 1e6 + rnd(1 << 30) / 1048573;
  if (t === 3) return object();
  const a = [];
  for (let i = rnd(3); i > 0 && objects < 3000; i--) a.push(object());
  return a;
}
const tree = [object()];
for (let at = 0; at < queue.length || objects < 3000; at++) {
  if (at === queue.length) tree.push(object());
  const r = rnd(100);
  for (const e of orders[(r * rnd(100)) / 100 | 0]) queue[at][e.k] = value(e.t);
}

let total = 0;
for (let r = 0; r < 40; r++) {
  const s = JSON.stringify(tree);
  total = (total * 31 + s.length) % 1000003;
  for (let i = r; i < s.length; i += 997) total = (total * 31 + s.charCodeAt(i)) % 1000003;
}
const want = 717167;
if (total !== want) throw new Error("t0-json-walk: got " + total + ", want " + want);
print(total);
