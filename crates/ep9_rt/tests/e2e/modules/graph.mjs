// A graph of 3 modules with a cycle (a <-> b): each module runs once, after the modules it
// imports, and the bindings are live.
import { a, useB } from './lib/a.mjs';
import { c } from './lib/c.mjs';
print('main', a, useB(), c);
