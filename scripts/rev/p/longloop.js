class P { constructor(x) { this.x = x; this.y = 1; } add(o) { return this.x + o.y; } }
const o = new P(1), q = { get v() { return 3; }, z: 4 }, arr = Array.from({ length: 64 }, (_, i) => i);
let last = Date.now(), n = 0;
function main() {
  let s = 0;
  for (let i = 0; ; i++) {
    s = (s + o.x + q.z + arr[i & 63] + o.y) | 0;
    if ((i & 0x1fffff) === 0 && i) { const t = Date.now(); console.log(n, t - last); last = t; if (++n >= 24) return s; }
  }
}
console.log('end', main());
