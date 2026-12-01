// The R12 class-receiver base (tests/r12.rs): 4 `a.b` accesses, 2 on an own class instance.
// `this.x` (polymorphic `this`) and `pt.y` are own; `p.x` (a type parameter `T extends Point`,
// R12 "generic") and `ext.v` (a class declared in a .d.ts file, R12 "lib") are not.
export class Point {
  x = 1;
  y = 2;
  getX(): number {
    return this.x;
  }
}
export function viaT<T extends Point>(p: T): number {
  return p.x;
}
declare const ext: Ext;
export const fromDts = ext.v;
const pt = new Point();
export const own = pt.y;
