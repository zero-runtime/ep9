import * as self from "./names.mjs";
export { self as ns2 };
export let a = 1;
export const getA = () => a;
export function bump() { a++; return () => a; }
export const late = () => inner() + self.a;
const inner = () => a * 10;
export class K { static k = () => a; }
export const make = (n) => { let c = n; return () => { c += a; return [c, typeof self.make, K.k()]; }; };
export default function () { return (() => a + inner())(); }
const url = () => import.meta.url.split("/").slice(-2).join("/");
export { shared }; const shared = () => ({ url });
