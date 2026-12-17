// Private fields on warm sites (E8 PRIVATE-NAME-IC): each site runs more than 2 times, on
// objects of one shape and of several shapes, with values of each kind.
class Point {
  #x; #y = 0;
  constructor(x, y) { this.#x = x; this.#y = y; }
  add(o) { return new Point(this.#x + o.#x, this.#y + o.#y); }
  set(v) { this.#x = v; return this.#x; }
  static x(o) { return o.#x; }
  static is(o) { return #x in o; }
  toString() { return "(" + this.#x + "," + this.#y + ")"; }
}
class Named extends Point {
  #name;
  constructor(x, y, name) { super(x, y); this.#name = name; }
  toString() { return this.#name + super.toString(); }
}
let p = new Point(0, 0);
for (let i = 0; i < 200; i++) p = p.add(new Point(i, 0.5));
print(p);
const list = [new Point(1, 2), new Named(3, 4, "n"), Object.assign(new Point(5, 6), { pad: 1 })];
for (let i = 0; i < 3; i++) print(list.join(" "), list.map(Point.x).join(), list.map(Point.is).join());
print([1, 2.5, "s", null, undefined, true, 7].map((v) => list[0].set(v)).join());
print(Point.is({}), Point.is([]), Object.keys(list[2]).join(), JSON.stringify(list[1]));
for (const bad of [{}, [], 1]) {
  for (let i = 0; i < 2; i++) {
    try { Point.x(bad); } catch (e) { print(e instanceof TypeError, e.message); }
  }
}
// 10 fields: more than the object holds in place.
class Wide {
  #a = 1; #b = 2; #c = 3; #d = 4; #e = 5; #f = 6; #g = 7; #h = 8; #i = 9; #j = 10;
  sum() { return this.#a + this.#b + this.#c + this.#d + this.#e + this.#f + this.#g + this.#h + this.#i + this.#j; }
  swap() { [this.#a, this.#j] = [this.#j, this.#a]; this.#j *= 2; return this; }
}
let total = 0;
for (let i = 0; i < 50; i++) total += new Wide().swap().sum();
print(total);
