// RT call R3: a pending Atomics.waitAsync waiter does not keep the run alive (node exits at
// once; the then never runs).
const r = Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 2000);
print('async', r.async);
r.value.then((v) => print('then', v));
