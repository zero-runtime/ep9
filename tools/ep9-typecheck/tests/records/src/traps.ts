// Nodes that oxc parses as another kind: no record on their span (tests/records.rs).
import type { Point } from "./kinds";
export const lazy = () => import("./kinds");
export class Holder {
  #x = 1;
  has(o: object): boolean {
    return #x in o;
  }
}
export function first(p: Point | undefined): number {
  let s = 0;
  for (let i = 0, j = 1; i < 2; i++, j++) s += j;
  return p ? p.x + s : s;
}
