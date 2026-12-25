function heavy(n) { let s = 0; for (let i = 0; i < n; i++) { s = add(s, i); } return s; }
function add(a, b) { return (a + b) | 0; }
function cb(x) {
  debugger;
  const r = heavy(300000);
  return r + x;
}
function plain() {
  debugger;
  const r = heavy(300000);
  return r;
}
plain();
[1].forEach(cb);
