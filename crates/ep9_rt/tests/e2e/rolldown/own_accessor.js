// A program defines an accessor of its own on timers.promises before the first read of a function of it.
// node: 24.22.1
// stress-every: 5
const { promises } = require('timers');
Object.defineProperty(promises, 'setTimeout', { get: () => 'mine', configurable: true, enumerable: true });
console.log(typeof promises.scheduler, promises.setTimeout, require('timers/promises').setTimeout);
