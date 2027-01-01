// polymorph with 30000 shapes in place of 1200: the CPU cannot learn the order of the classes.
const ROUNDS = 5;
const SHAPES = 30000;
const TURNS = 400;

interface Shape {
  area(): number;
  grow(k: number): void;
}

class Square implements Shape {
  side: number;
  constructor(side: number) {
    this.side = side;
  }
  area(): number {
    return this.side * this.side;
  }
  grow(k: number): void {
    this.side += k;
  }
}

class Rect implements Shape {
  w: number;
  h: number;
  constructor(w: number, h: number) {
    this.w = w;
    this.h = h;
  }
  area(): number {
    return this.w * this.h;
  }
  grow(k: number): void {
    this.w += k;
  }
}

class Circle implements Shape {
  r: number;
  constructor(r: number) {
    this.r = r;
  }
  area(): number {
    return 3.141592653589793 * this.r * this.r;
  }
  grow(k: number): void {
    this.r += k * 0.5;
  }
}

class Triangle implements Shape {
  base: number;
  height: number;
  constructor(base: number, height: number) {
    this.base = base;
    this.height = height;
  }
  area(): number {
    return 0.5 * this.base * this.height;
  }
  grow(k: number): void {
    this.height += k;
  }
}

class Ellipse implements Shape {
  a: number;
  b: number;
  constructor(a: number, b: number) {
    this.a = a;
    this.b = b;
  }
  area(): number {
    return 3.141592653589793 * this.a * this.b;
  }
  grow(k: number): void {
    this.a += k;
    this.b += k;
  }
}

class Ring implements Shape {
  outer: number;
  inner: number;
  constructor(outer: number, inner: number) {
    this.outer = outer;
    this.inner = inner;
  }
  area(): number {
    return 3.141592653589793 * (this.outer * this.outer - this.inner * this.inner);
  }
  grow(k: number): void {
    this.outer += k;
  }
}

function makeShape(kind: number, size: number): Shape {
  switch (kind) {
    case 0:
      return new Square(size);
    case 1:
      return new Rect(size, size * 0.5);
    case 2:
      return new Circle(size);
    case 3:
      return new Triangle(size, size + 1.5);
    case 4:
      return new Ellipse(size, size + 0.5);
    default:
      return new Ring(size + 2, size);
  }
}

// A small random number maker on 32-bit whole numbers. The high bits are the good ones: use (x >> 8).
function next(x: number): number {
  return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff;
}

function run(seed: number): number {
  const shapes: Shape[] = [];
  let x = 23 + seed;
  for (let i = 0; i < SHAPES; i++) {
    x = next(x);
    shapes.push(makeShape((x >> 8) % 6, ((x >> 12) % 100) / 8 + 1));
  }
  let sum = 0;
  for (let turn = 0; turn < TURNS; turn++) {
    for (const shape of shapes) {
      sum += shape.area();
    }
    shapes[turn % SHAPES].grow(0.125);
  }
  return sum;
}

for (let round = 0; round < ROUNDS; round++) {
  const start = performance.now();
  const result = run(round);
  const end = performance.now();
  console.log("time " + round + " " + (end - start).toFixed(4));
  console.log("result " + round + " " + result);
}
