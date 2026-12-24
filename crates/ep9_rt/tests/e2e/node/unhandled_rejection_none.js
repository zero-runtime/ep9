// exit: 1
// stderr: Error: no one
// No listener takes it: the monitor, then the 'exit' event, then the report; the next does not come.
process.on('exit', (c) => { print('exit', c); Promise.resolve().then(() => print('never')); });
process.on('uncaughtExceptionMonitor', (e, origin) => print('monitor', e.message, origin));
Promise.reject(new Error('no one'));
Promise.reject(new Error('the next'));
