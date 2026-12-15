// A timer's delay starts when setTimeout is called, not when the loop iteration began. After
// 150 ms of work, a 100 ms timer is not due in the first iteration, so the immediate (its
// check phase) runs first, and the timer waits its full delay.
const spin = (ms) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {}
};
spin(150);
setImmediate(() => print('immediate'));
const t0 = Date.now();
setTimeout(() => print('timeout 100, waited', Date.now() - t0 >= 99), 100);
