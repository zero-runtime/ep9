// Timers with the same delay run in the order they were set; a longer delay that is set later
// runs later; the extra arguments reach the callback. Each delay starts at its call, so this
// order holds at any speed (also with --gc-stress): no timer is set after a longer one.
for (let i = 0; i < 5; i++) setTimeout(() => print('t', i), 5);
setTimeout((a, b, c) => print('args', a, b, c), 5, 'x', 'y');
setTimeout(() => print('late'), 20);
setTimeout(() => print('later'), 30);
