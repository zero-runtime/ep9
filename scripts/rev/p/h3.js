function add(a, b) { return (a + b) | 0; }
function heavy(n) { let s = 0; for (let i = 0; i < n; i++) { s = add(s, i); } return s; }
let t = Date.now(); const r = heavy(3000000); console.log(r, Date.now() - t);
