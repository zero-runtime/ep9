function add(a, b) { return (a + b) | 0; }
function heavy(n) { let s = 0; for (let i = 0; i < n; i++) { s = add(s, i); } return s; }
function cb(x) {
  const q = 1;
  const r = heavy(3000000);
  return r + x + q;
}
function direct() {
  const q = 1;
  const r = heavy(3000000);
  return r + q;
}
const end = Date.now() + 15000;
while (Date.now() < end) { [1].forEach(cb); direct(); }
