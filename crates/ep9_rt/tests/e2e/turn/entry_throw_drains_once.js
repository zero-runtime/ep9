// exit: 1
// stderr: Uncaught RangeError: entry threw
// An entry script that throws: its ticks and jobs still run once (as the ep9 CLI), then the
// run ends with status 1 and no timer runs.
const K = globalThis[Symbol.for('ep9.rt')];
// ep9rt stage 1 has no process.nextTick: a tick is an entry of the keep table's list.
const tick = K ? (f, ...a) => { K.ticks.push([f, ...a]); } : (f, ...a) => process.nextTick(f, ...a);
setTimeout(() => print('timer'), 1);
Promise.resolve().then(() => print('job'));
tick(print, 'tick');
throw new RangeError('entry threw');
