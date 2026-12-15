// A .js entry in a "type": "module" scope runs as an ES module (rule R4).
import { where } from './lib/where.js';
print('entry', typeof require, typeof module, where);
await null;
print('top-level await');
