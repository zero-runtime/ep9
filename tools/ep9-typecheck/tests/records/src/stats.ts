// The --stats counts (tests/records.rs). The any share: one value typed any, one typed
// unknown, and one unresolved name (the error type). So this file has a type error.
// The R12 class-receiver base: `pt.x` (an own class) and `plain.n` count; the static, namespace
// and enum accesses of `left` do not.
import { Point } from "./kinds";

declare const loose: any;
declare const opaque: unknown;
export const viaAny = loose;
export const viaUnknown = opaque;
export const viaError = missing;

export namespace Space {
  export const k = 1;
}
export enum Tint {
  Red,
}
const pt = new Point(1, 2);
const plain = { n: 1 };
export const own = pt.x;
export const other = plain.n;
export const left = [Point.prototype, Space.k, Tint.Red];
