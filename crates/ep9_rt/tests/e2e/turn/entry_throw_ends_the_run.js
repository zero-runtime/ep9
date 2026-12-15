// exit: 1
// stderr: RangeError: entry threw
// A CommonJS entry that throws ends the run at once (node's form; RT call R5): its ticks, jobs
// and timers never run, and nothing is printed to stdout.
setTimeout(() => print('timer'), 1);
Promise.resolve().then(() => print('job'));
process.nextTick(print, 'tick');
throw new RangeError('entry threw');
