import { evenA, late } from './a.mjs';
export var order = [];
export function oddB(n) { return n === 0 ? false : evenA(n - 1); }
let early;
try { early = late; } catch (e) { early = e.name; } // a.mjs did not run yet
order.push('b', early);
export function readLate() { return `${late} (was ${early}; order ${order.join()})`; }
export default function (x) { return x * 2; }
export { oddB as named };
