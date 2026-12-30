// exit: 4
// stress-every: 7
// process.exit(4) (RT call C1): the 'exit' event runs once with 4, nothing after the call
// runs (no tick, no job, no timer, no later line), and the status is 4.
process.on('exit', (code) => print('exit', code, process.exitCode));
process.on('beforeExit', () => print('never: beforeExit'));
setTimeout(() => print('never: timer'), 1);
Promise.resolve().then(() => print('never: job'));
process.nextTick(() => print('never: tick'));
print('before');
process.exit(4);
print('never: after');
