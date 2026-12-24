// stress-every: 61
// Long runs cross each poll and each collection; the saved values are numbers only, or cells.
const L = (...a) => print(a.map(x => typeof x === 'object' && x ? JSON.stringify(x) : String(x)).join(' '));
function* nums(n) { let s = 0; for (let i = 0; i < n; i++) s += yield i; return s; }
{ const i = nums(30000); let r = i.next(), k = 0; while (!r.done) { r = i.next(1); k++; } L(k, r.value); }
function* cells(n) { let l = []; for (let i = 0; i < n; i++) { l = [i, l.length ? l[0] : -1]; yield { i, l }; } }
{ let bad = 0, k = 0; for (const { i, l } of cells(20000)) { if (l[0] !== i || l[1] !== i - 1) bad++; k++; } L(k, bad); }
let alive = Array.from({ length: 200 }, (_, i) => nums(100 + i)); let left = 0; for (const g of alive) g.next();
for (let r = 0; r < 60; r++) for (const g of alive) if (!g.next(r).done) left++; L(left);
