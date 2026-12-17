// T0 kernel "private-pub" (E8 PRIVATE-NAME-IC): the public twin of t0-private.js: the same text
// with `_x` for `#x` and `"_x" in o` for `#x in o`. The ratio t0-private / t0-private-pub is the
// cost of a private name. It checks its own output (the same value).
class Vec {
  _x;
  _y;
  _z;
  constructor(x, y, z) {
    this._x = x;
    this._y = y;
    this._z = z;
  }
  _dot(o) {
    return this._x * o._x + this._y * o._y + this._z * o._z;
  }
  hit(o) {
    return this._dot(o) & 1023;
  }
  step(d, t) {
    return new Vec((this._x + d._x * t) & 1023, (this._y + d._y * t) & 1023, (this._z + d._z * t) & 1023);
  }
  static is(o) {
    return "_x" in o;
  }
}

class Color {
  _r = 0;
  _g = 0;
  _b = 0;
  static _mixes = 0;
  get _sum() {
    return this._r + this._g + this._b;
  }
  set _sum(v) {
    this._r = v & 255;
    this._g = (v >> 2) & 255;
    this._b = (v >> 4) & 255;
  }
  mix(k) {
    this._sum = this._sum + k;
    Color._mixes = (Color._mixes + 1) & 0xffff;
    return this._sum;
  }
  static mixes() {
    return Color._mixes;
  }
}

class Ray {
  _origin;
  _dir;
  constructor(origin, dir) {
    this._origin = origin;
    this._dir = dir;
  }
  at(t) {
    return this._origin.step(this._dir, t);
  }
  shade(t) {
    return this._origin.hit(this._dir) + t;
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
if (total !== want) throw new Error("t0-private-pub: got " + total + ", want " + want);
print(total);
