// Timers with the same delay run in the order they were set; a longer delay that is set later
// runs later; the extra arguments reach the callback.
setTimeout(() => print('late'), 20);
for (let i = 0; i < 5; i++) setTimeout(() => print('t', i), 5);
setTimeout((a, b, c) => print('args', a, b, c), 5, 'x', 'y');
setTimeout(() => print('later'), 30);
