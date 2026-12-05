// A timer's delay starts when setTimeout is called: `a` (10 ms) is set before 30 ms of work
// and `b` (1 ms) after it, so `a` is due first, at any speed of the work.
const spin = (ms) => {
  const end = Date.now() + ms;
  while (Date.now() < end) {}
};
setTimeout(() => print('a'), 10);
spin(30);
setTimeout(() => print('b'), 1);
