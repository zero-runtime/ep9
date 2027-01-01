import type { Shape, Visitor } from './types.ts';
export interface Named { readonly name: string; }
abstract class Base implements Named {
  readonly name: string;
  protected constructor(name: string) { this.name = name; }
}
export class Circle extends Base implements Shape {
  r: number;
  constructor(r: number) { super('circle'); this.r = r; }
  accept<R>(v: Visitor<R>): R { return v.circle(this); }
}
export class Square extends Base implements Shape {
  side: number;
  constructor(side: number) { super('square'); this.side = side; }
  accept<R>(v: Visitor<R>): R { return v.square(this); }
}
export class Group extends Base implements Shape {
  items: Shape[];
  #count: number;
  constructor(items: Shape[]) { super('group'); this.items = items; this.#count = items.length; }
  get size(): number { return this.#count; }
  accept<R>(v: Visitor<R>): R { return v.group(this); }
}
