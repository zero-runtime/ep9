// A top-level await that a timer settles, in the entry and in a module it imports.
import { v } from './lib/tla_dep.mjs';
print('main', v);
await new Promise((r) => setTimeout(r, 5));
print('main after');
