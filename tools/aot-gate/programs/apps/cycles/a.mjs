import { oddB, order } from './b.mjs';
order.push('a');
export function evenA(n) { return n === 0 ? true : oddB(n - 1); }
export let count = 0;
export function bump() { count++; }
export const late = 'set';
export { readLate } from './b.mjs';
