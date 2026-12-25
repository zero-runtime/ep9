let stop = false, n = 0, hits = 0;
function g(x) { n = (n + x) | 0; return n; }
function hot(m) { let s = 0; for (let i = 0; i < m; i++) { s = (s + g(i)) | 0; } return s; }
function catcher() { try { hot(2e6); thrower(); } catch (e) { hits++; } return hits; }
function thrower() { throw new Error('t'); }
class P { constructor(v) { this.v = v; } get w() { return this.v; } }
function round() {
  hot(3e6);
  const p = new P(3); let t = p.w;
  catcher();
  return t;
}
const end = Date.now() + 6000;
let r = 0;
while (Date.now() < end) { r += round(); }
console.log('done', r > 0, hits > 0);
