// Do sandbox and context global stay in sync? (checks that a fast path does not skip semantics)
const vm = require('node:vm');
const c = vm.createContext({});
const r = {};
vm.runInContext('var g = 0; for (var i = 0; i < 10; i++) g++; function inc() { g++; return g; }', c);
r.afterLoop = c.g;                       // node: 10
c.g = 100; r.innerSeesOuterWrite = vm.runInContext('g', c);  // node: 100
r.incReturns = c.inc(); r.sandboxAfterInc = c.g;             // node: 101, 101
vm.runInContext('implicit = 5', c); r.implicit = c.implicit; // node: 5
c.fromOutside = 7; r.innerSeesNew = vm.runInContext('typeof fromOutside === "number" ? fromOutside : "missing"', c); // node: 7
r.mathFromSandbox = (c.Math = { PI: 3 }, vm.runInContext('Math.PI', c)); // node: 3 (sandbox shadows builtins)
console.log(JSON.stringify(r));
