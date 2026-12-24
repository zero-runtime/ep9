// T0 kernel "private" (E8 PRIVATE-NAME-IC): private names in a small ray loop, the shape of
// raytrace-private-class-fields: 3 small classes with private fields, a private method (a brand),
// a private accessor pair, a static private field and `#x in o`. No class is evaluated in the
// loop. t0-private-pub.js is the same text with public names (`_x` for `#x`): its public twin.
// It checks its own output.
class Vec {
  #x;
  #y;
  #z;
  constructor(x, y, z) {
    this.#x = x;
    this.#y = y;
    this.#z = z;
  }
  #dot(o) {
    return this.#x * o.#x + this.#y * o.#y + this.#z * o.#z;
  }
  hit(o) {
    return this.#dot(o) & 1023;
  }
  step(d, t) {
    return new Vec((this.#x + d.#x * t) & 1023, (this.#y + d.#y * t) & 1023, (this.#z + d.#z * t) & 1023);
  }
  static is(o) {
    return #x in o;
  }
}

class Color {
  #r = 0;
  #g = 0;
  #b = 0;
  static #mixes = 0;
  get #sum() {
    return this.#r + this.#g + this.#b;
  }
  set #sum(v) {
    this.#r = v & 255;
    this.#g = (v >> 2) & 255;
    this.#b = (v >> 4) & 255;
  }
  mix(k) {
    this.#sum = this.#sum + k;
    Color.#mixes = (Color.#mixes + 1) & 0xffff;
    return this.#sum;
  }
  static mixes() {
    return Color.#mixes;
  }
}

class Ray {
  #origin;
  #dir;
  constructor(origin, dir) {
    this.#origin = origin;
    this.#dir = dir;
  }
  at(t) {
    return this.#origin.step(this.#dir, t);
  }
  shade(t) {
    return this.#origin.hit(this.#dir) + t;
  }
}

function run(n) {
  const dirs = [];
  for (let i = 0; i < 16; i++) dirs.push(new Vec(i & 3, (i >> 1) & 3, (i >> 2) & 3));
  const plain = { a: 1 };
  let o = new Vec(1, 2, 3);
  let s = 0;
  for (let i = 0; i < n; i++) {
    const ray = new Ray(o, dirs[i & 15]);
    const p = ray.at(i & 7);
    const c = new Color();
    s = (s + c.mix(ray.shade(i & 15)) + c.mix(i & 63)) % 1000003;
    if (Vec.is(p)) o = p;
    if ((i & 4095) === 0 && Vec.is(plain)) s = -1;
  }
  return (s + o.hit(dirs[7]) + Color.mixes()) % 1000003;
}

let total = 0;
for (let r = 0; r < 4; r++) total = (total * 31 + run(16000 + r)) % 1000003;
const want = 396486;
if (total !== want) throw new Error("t0-private: got " + total + ", want " + want);
print(total);
