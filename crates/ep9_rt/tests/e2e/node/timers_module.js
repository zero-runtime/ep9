// node:timers: the timer globals.
const timers = require('timers');
print(timers === require('node:timers'));
print(timers.setTimeout === setTimeout, timers.clearInterval === clearInterval, timers.setImmediate === setImmediate);
timers.setImmediate(() => {
  print('immediate');
  timers.setTimeout(() => print('timeout'), 1);
});
