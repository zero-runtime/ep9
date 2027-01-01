// A small ray tracer: a vector class, an abstract class with virtual methods, short-lived objects.
const ROUNDS = 5;
const WIDTH = 480;
const HEIGHT = 360;
const DEPTH = 3;

class Vec {
  readonly x: number;
  readonly y: number;
  readonly z: number;
  constructor(x: number, y: number, z: number) {
    this.x = x;
    this.y = y;
    this.z = z;
  }
  add(o: Vec): Vec {
    return new Vec(this.x + o.x, this.y + o.y, this.z + o.z);
  }
  sub(o: Vec): Vec {
    return new Vec(this.x - o.x, this.y - o.y, this.z - o.z);
  }
  scale(k: number): Vec {
    return new Vec(this.x * k, this.y * k, this.z * k);
  }
  dot(o: Vec): number {
    return this.x * o.x + this.y * o.y + this.z * o.z;
  }
  unit(): Vec {
    return this.scale(1 / Math.sqrt(this.dot(this)));
  }
}

class Ray {
  readonly from: Vec;
  readonly dir: Vec;
  constructor(from: Vec, dir: Vec) {
    this.from = from;
    this.dir = dir;
  }
  at(t: number): Vec {
    return this.from.add(this.dir.scale(t));
  }
}

abstract class Shape {
  readonly color: Vec;
  readonly shine: number;
  constructor(color: Vec, shine: number) {
    this.color = color;
    this.shine = shine;
  }
  // The distance to the shape, or -1.
  abstract hit(ray: Ray): number;
  abstract normal(p: Vec): Vec;
  colorAt(p: Vec): Vec {
    return this.color;
  }
}

class Sphere extends Shape {
  readonly center: Vec;
  readonly radius: number;
  constructor(center: Vec, radius: number, color: Vec, shine: number) {
    super(color, shine);
    this.center = center;
    this.radius = radius;
  }
  hit(ray: Ray): number {
    const oc = ray.from.sub(this.center);
    const b = oc.dot(ray.dir);
    const c = oc.dot(oc) - this.radius * this.radius;
    const d = b * b - c;
    if (d < 0) {
      return -1;
    }
    const s = Math.sqrt(d);
    if (-b - s > 0.0001) {
      return -b - s;
    }
    if (-b + s > 0.0001) {
      return -b + s;
    }
    return -1;
  }
  normal(p: Vec): Vec {
    return p.sub(this.center).scale(1 / this.radius);
  }
}

class Floor extends Shape {
  readonly height: number;
  constructor(height: number, color: Vec, shine: number) {
    super(color, shine);
    this.height = height;
  }
  hit(ray: Ray): number {
    if (ray.dir.y > -0.0001 && ray.dir.y < 0.0001) {
      return -1;
    }
    const t = (this.height - ray.from.y) / ray.dir.y;
    return t > 0.0001 ? t : -1;
  }
  normal(p: Vec): Vec {
    return new Vec(0, 1, 0);
  }
  colorAt(p: Vec): Vec {
    const odd = (Math.floor(p.x) + Math.floor(p.z)) % 2 !== 0;
    return odd ? this.color : this.color.scale(0.5);
  }
}

class Scene {
  readonly shapes: Shape[];
  readonly light: Vec;
  constructor(shapes: Shape[], light: Vec) {
    this.shapes = shapes;
    this.light = light;
  }

  trace(ray: Ray, depth: number): Vec {
    let best = -1;
    let found: Shape | null = null;
    for (const shape of this.shapes) {
      const t = shape.hit(ray);
      if (t > 0 && (found === null || t < best)) {
        best = t;
        found = shape;
      }
    }
    if (found === null) {
      const k = 0.5 * (ray.dir.y + 1);
      return new Vec(1 - k * 0.5, 1 - k * 0.3, 1);
    }
    const p = ray.at(best);
    const n = found.normal(p);
    const toLight = this.light.sub(p).unit();
    let bright = 0.1;
    if (!this.inShadow(new Ray(p, toLight))) {
      const d = n.dot(toLight);
      if (d > 0) {
        bright += 0.9 * d;
      }
    }
    let color = found.colorAt(p).scale(bright);
    if (found.shine > 0 && depth > 1) {
      const mirror = ray.dir.sub(n.scale(2 * ray.dir.dot(n)));
      const seen = this.trace(new Ray(p, mirror), depth - 1);
      color = color.scale(1 - found.shine).add(seen.scale(found.shine));
    }
    return color;
  }

  inShadow(ray: Ray): boolean {
    for (const shape of this.shapes) {
      if (shape.hit(ray) > 0) {
        return true;
      }
    }
    return false;
  }
}

function makeScene(move: number): Scene {
  const shapes: Shape[] = [
    new Floor(-1, new Vec(0.9, 0.9, 0.8), 0.1),
    new Sphere(new Vec(move, 0, -4), 1, new Vec(0.9, 0.2, 0.2), 0.3),
    new Sphere(new Vec(-2.2, 0.2, -5), 1.2, new Vec(0.2, 0.9, 0.2), 0.5),
    new Sphere(new Vec(2, -0.3, -3.5), 0.7, new Vec(0.2, 0.3, 0.9), 0),
    new Sphere(new Vec(0.5, 1.8, -6), 0.9, new Vec(0.8, 0.8, 0.2), 0.2),
  ];
  return new Scene(shapes, new Vec(5, 8, 2));
}

function render(scene: Scene): number {
  const eye = new Vec(0, 0.5, 1);
  let sum = 0;
  for (let y = 0; y < HEIGHT; y++) {
    for (let x = 0; x < WIDTH; x++) {
      const dir = new Vec((x * 2 - WIDTH) / HEIGHT, (HEIGHT - y * 2) / HEIGHT, -2).unit();
      const c = scene.trace(new Ray(eye, dir), DEPTH);
      sum += c.x + c.y * 2 + c.z * 3;
    }
  }
  return sum;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  let result = 0;
  for (let frame = 0; frame < 3; frame++) {
    result += render(makeScene(round * 0.1 + frame * 0.05));
  }
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
