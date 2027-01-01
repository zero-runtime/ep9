// TypeScript in several modules: type imports, generics, overloads, unions, declare, satisfies, private words.
import type { Shape, Visitor } from './types.ts';
import { Circle, Square, Group, type Named } from './shapes.ts';
import { sort, by } from './util.ts';

const shapes: Shape[] = [new Circle(1.5), new Square(2), new Group([new Circle(1), new Square(3)])];
const areas: Visitor<number> = {
  circle: (c) => Math.round(c.r * c.r * 314) / 100,
  square: (s) => s.side ** 2,
  group: (g): number => g.items.reduce<number>((sum, s) => sum + s.accept(areas), 0),
};
for (const s of shapes) console.log((s as Shape & Named).name, s.accept(areas));
const sorted = sort(shapes, by((s: Shape) => -s.accept(areas)));
console.log(sorted.map((s) => (s as unknown as Named).name).join());
const table = { a: 1, b: 2 } satisfies Record<string, number>;
let total = 0;
for (let i = 0; i < 20000; i++) total += (shapes[i % 3]!.accept(areas) * table.b) | 0;
console.log('total', total);
function pick(x: string): string;
function pick(x: number): number;
function pick(x: string | number): string | number { return typeof x === 'string' ? x.toUpperCase() : x + 1; }
console.log(pick('a'), pick(1), <T,>(x: T): T => x);
