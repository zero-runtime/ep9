// stress-every: 1000
// Timers with the same delay are one list, and a list that is due runs before the next one starts: the order
// is not the one of the due times.
const spin = (ms) => {
  const end = performance.now() + ms;
  while (performance.now() < end);
};
const steps = [];
const step = (name, set) => steps.push([name, set]);
const next = () => {
  if (steps.length === 0) return;
  const [name, set] = steps.shift();
  const log = [];
  set((x, ms) => setTimeout(() => log.push(x), ms), log);
  spin(60);
  setTimeout(() => {
    print(name + ':', log.join(' '));
    next();
  }, 100);
};

step('list by list', (add) => {
  add('a1', 10);
  add('b1', 14);
  spin(6);
  add('a2', 10);
  add('b2', 14);
});
step('a list keeps its time when its first timer goes', (add) => {
  const first = add('never', 10);
  add('b', 13);
  spin(6);
  add('a', 10);
  clearTimeout(first);
});
step('a list that got empty starts again', (add) => {
  clearTimeout(add('never', 10));
  add('b', 13);
  spin(6);
  add('a', 10);
});
step('a refresh moves a timer to the end of its list', (add) => {
  const first = add('a1', 10);
  add('b', 13);
  add('a2', 10);
  spin(6);
  first.refresh();
});
step('an interval goes behind the timers of its delay', (add, log) => {
  let n = 0;
  const t = setInterval(() => {
    log.push(`run ${++n}`);
    if (n === 2) clearInterval(t);
  }, 10);
  add('a', 10);
  add('b', 11);
});
next();
