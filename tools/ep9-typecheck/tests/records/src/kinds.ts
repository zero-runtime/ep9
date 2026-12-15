// Record keys and hints (tests/records.rs). A clean file: no type error.
export class Point {
  x: number;
  y: number;
  #tag = 0;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  tag(): number {
    return this.#tag;
  }
}

export function norm(p: Point): number {
  return Math.sqrt(p.x * p.x + p.y * p.y);
}

const pt = new Point(3, 4);
export const n1 = norm(pt);
export const shorthand = { pt };
let a = 1;
let b = 2;
[a, b] = [b, a];
({ a, b } = { a: b, b: a });
[a = 5] = [b];
export const logical = a > 0 && b > 0;
a += 1;
a++;
--b;
export const kind = typeof a;
export const cond = a ? b : 0;
export const tmpl = `v${a}`;
export const arrow = (v: number): number => v * 2;
export const fn = function (w: number): number {
  return w;
};
export const asc = (a as number) + pt!.x;
export async function waits(): Promise<number> {
  return await Promise.resolve(a);
}
label: for (const v of [1, 2]) {
  if (v > 1) break label;
}
export { a as renamed };
