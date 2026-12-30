import { value } from './value.js';
import data from './data.json' with { type: 'json' };
import { basename } from 'node:path';
import { count } from './count.mjs';
import './uses_count.mjs';
export const result = [value, data.a, basename('/a/b'), count].join();
export { count };
