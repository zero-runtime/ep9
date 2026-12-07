// removeEventListener(type, listener, true) in node v24.22.1 (map M4 W6 piece P2 EVT): it reads
// `options?.capture`, so a boolean `true` removes the listener with capture false. node v26
// reads the boolean (`capture` true), so a node bump changes this .out (the port then moves).
const { listenerCount } = require('events');
const t = new EventTarget();
const log = [];
const f = () => log.push('f');
t.addEventListener('x', f);
t.addEventListener('x', f, true);
print('count', listenerCount(t, 'x'));
t.removeEventListener('x', f, true);
print('count after remove(true)', listenerCount(t, 'x'));
t.removeEventListener('x', f, true);
print('count after a second remove(true)', listenerCount(t, 'x'));
t.removeEventListener('x', f, { capture: true });
print('count after remove({ capture: true })', listenerCount(t, 'x'));
t.dispatchEvent(new Event('x'));
print('calls', log.length);
