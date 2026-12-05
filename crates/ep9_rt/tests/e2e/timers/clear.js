// clearTimeout and clearInterval stop a timer; an interval can clear itself; a clear with a
// value that is not a timer does nothing.
const a = setTimeout(() => print('never a'), 1);
clearTimeout(a);
clearTimeout(undefined);
clearTimeout(null);
clearTimeout('x');
clearInterval({});
clearImmediate(undefined);
let n = 0;
const iv = setInterval(() => {
  n++;
  print('interval', n);
  if (n === 3) {
    clearInterval(iv);
    const t = setTimeout(() => print('never t'), 1);
    // The check phase of this iteration runs before the timer t is due.
    setImmediate(() => clearTimeout(t));
    setTimeout(() => print('done'), 5);
  }
}, 1);
