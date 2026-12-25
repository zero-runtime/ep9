class Point {
  x = 0;
  constructor(x, y) {
    this.x = x;
    this.y = y;
  }
  norm() { return this.x + this.y; }
  long() {
    return this.x;
  }
}
class Plain {
  constructor(v) {
    this.v = v;
  }
  get() { return this.v; }
  set(v) { this.v = v; }
}
const api = {
  one() { return 1; },
  two: () => new Point(1, 2),
  three(a) {
    return a;
  },
};
module.exports = {
  helper: (a) => a + 1,
};
const p = new Point(1, 2);
p.norm(); p.long();
new Plain(3).get();
api.one(); api.two(); api.three(1); module.exports.helper(1);
