// The graph of this import has b.mjs, which c.cjs requires while this module runs.
import './c.cjs';
import { b } from './b.mjs';
export const a = `a ${b}`;
