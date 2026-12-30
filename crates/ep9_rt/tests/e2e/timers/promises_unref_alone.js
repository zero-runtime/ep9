// The first promises of a program, of an immediate and a timer with no reference: they do not run.
// node: 24.22.1
const { setImmediate, setTimeout } = require('timers/promises');
setImmediate('never', { ref: false }).then(print);
setTimeout(1, 'never', { ref: false }).then(print);
process.on('exit', (code) => print('exit', code));
