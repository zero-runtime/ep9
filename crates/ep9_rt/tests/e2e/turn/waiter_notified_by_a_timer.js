// RT call R3: a waiter that a timer's notify ends resolves in that turn.
const ia = new Int32Array(new SharedArrayBuffer(4));
Atomics.waitAsync(ia, 0, 0, 2000).value.then((v) => print('then', v));
setTimeout(() => print('notify', Atomics.notify(ia, 0)), 5);
