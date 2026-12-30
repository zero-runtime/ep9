// A program makes timers.promises frozen before the first read of a function of it.
// node: 24.22.1
// stress-every: 5
const { promises } = require('timers');
Object.freeze(promises);
promises.setTimeout = 1;
console.log(Object.isFrozen(promises), typeof promises.setTimeout, promises.setTimeout === promises.setTimeout, delete promises.scheduler);
const child = Object.create(promises); child.setImmediate = 1; console.log(child.setImmediate === promises.setImmediate);
require('timers/promises').setTimeout(1, 'v').then((v) => console.log(v));
