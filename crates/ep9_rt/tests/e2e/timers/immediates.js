// Immediates run in the order they were set, each with its jobs after it. An immediate that an
// immediate sets runs in the next loop iteration, after the ones that were queued. A cleared
// immediate does not run, also when it is cleared by an immediate of the same pass.
let b;
setImmediate(() => {
  print('i1');
  Promise.resolve().then(() => print('i1 job'));
  setImmediate(() => print('i4 (set by i1)'));
  clearImmediate(b);
});
b = setImmediate(() => print('never b'));
setImmediate((x, y) => print('i2', x, y), 'x', 'y');
const c = setImmediate(() => print('never c'));
clearImmediate(c);
setImmediate(() => print('i3'));
