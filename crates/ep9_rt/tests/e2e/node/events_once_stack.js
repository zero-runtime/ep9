// stress-every: 8192
// Chaining deeply nested `once` wrappers must throw a catchable RangeError instead of overflowing the
// native stack, both through `emit` and through a direct call of the wrapper.
'use strict';

const EventEmitter = require('events');

function chain(depth) {
  const e = new EventEmitter();
  let f = () => {};
  for (let i = 0; i < depth; i++) {
    e.once('x', f);
    f = e._events.x;
    e._events.x = undefined;
    e._eventsCount = 0;
  }
  return [e, f];
}

function untilOverflow(label, run) {
  for (let depth = 8192; depth <= 262144; depth *= 2) {
    try {
      run(depth);
    } catch (err) {
      console.log(`${label}:`, err.name, err.message);
      return;
    }
  }
  console.log(`${label}: no throw`);
}

untilOverflow('emit', (depth) => {
  const [e, f] = chain(depth);
  e.on('x', f);
  e.emit('x');
});

untilOverflow('direct', (depth) => {
  const [, f] = chain(depth);
  f();
});

{
  const e = new EventEmitter();
  let ran = 0;
  e.once('ok', () => { ran++; });
  e.emit('ok');
  console.log('after:', ran);
}
