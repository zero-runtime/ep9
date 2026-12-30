// stress-every: 1000
// Many timers and immediates at once, in order; places given out again; clears in the middle.
const N = 5000;
let sum = 0;
let last = -1;
let ordered = true;
const all = [];
for (let i = 0; i < N; i++) {
  all.push(setImmediate((k) => {
    sum += k;
    ordered &&= k > last;
    last = k;
    if (k === 10) for (let j = 11; j < N - 5; j++) clearImmediate(all[j]);
    if (k < 20) setImmediate(() => (sum += 1e6));
  }, i));
}
// (2 more turns of the loop: the immediates and those that they made have run)
setImmediate(() => setImmediate(() => {
  print(sum, ordered);
  const order = [];
  const timers = [];
  for (let i = 0; i < N; i++) timers.push(setTimeout((k) => order.push(k), 1 + (i % 7), i));
  for (let i = 0; i < N; i += 2) clearTimeout(timers[i]);
  const spare = [];
  for (let i = 0; i < 100; i++) spare.push(setTimeout(() => order.push(-1), 60000));
  setTimeout(() => {
    print(order.length, order.every((k) => k % 2 === 1));
    // (equal delays run in the order of the calls)
    const same = order.filter((k) => k % 7 === 3);
    print(same.length, same.every((k, i) => i === 0 || k > same[i - 1]));
    for (const t of spare) t.close();
    print(timers.every((t) => t._destroyed));
  }, 50);
}));
