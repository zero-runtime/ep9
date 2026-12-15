// events.on past many rings of its 2 queues (Codex r1 #2 on map M4 W6 piece P2 EVT). The
// queues are node's FixedQueue: rings of 2048 slots that hold 2047 items each, in a linked
// list, and a pool of empty rings. Checked against node: the FIFO order of a backlog that is
// read in part and filled again past a wrap in its ring, and then past 2 more rings; 3000
// next() calls that wait (2 rings), then 3 events and the close, in their order; a new iterator
// on rings from the pool; an error with 2100 next() calls that wait; and no call of
// Array.prototype.shift (node's FixedQueue makes none; an Array shift moves all the items that
// are left, so a drain of n items was O(n^2)). Plain mode only (tests/e2e.rs,
// events_on_queues_past_many_rings): with --gc-stress a collection runs before each
// allocation, and a backlog past one ring took minutes in a debug run.
// web/events_on_backlog.js has the small cases in both modes.
'use strict';
const { EventEmitter, on } = require('events');

const shift = Array.prototype.shift;
let shiftCalls = 0;
Array.prototype.shift = function () {
  shiftCalls++;
  return Reflect.apply(shift, this, arguments);
};

const kWatermarkData = Symbol.for('nodejs.watermarkData');
const size = (it) => it[kWatermarkData].size;

function emitRange(ee, from, count) {
  for (let i = 0; i < count; i++) ee.emit('x', from + i);
}

// Reads `count` events (an await on each next()); they must be the numbers from `from` on, in
// order. Gives the first bad number, or -1.
async function readInOrder(it, from, count) {
  for (let i = 0; i < count; i++) {
    const r = await it.next();
    if (r.done || r.value.length !== 1 || r.value[0] !== from + i) return from + i;
  }
  return -1;
}

// `count` next() calls that wait; each one, when it settles, must be the next in order.
function waiting(it, count) {
  const st = { settled: 0, firstBad: -1, values: 0, done: 0, errors: 0, sameDone: true, doneResult: null };
  for (let i = 0; i < count; i++) {
    it.next().then((r) => {
      if (st.firstBad === -1 && i !== st.settled) st.firstBad = i;
      st.settled++;
      if (!r.done) {
        if (r.value[0] !== st.values) st.firstBad = i;
        st.values++;
        return;
      }
      st.done++;
      if (st.doneResult === null) st.doneResult = r;
      else if (st.doneResult !== r) st.sameDone = false;
    }, () => {
      if (st.firstBad === -1 && i !== st.settled) st.firstBad = i;
      st.settled++;
      st.errors++;
    });
  }
  return st;
}

const show = (st) =>
  `settled ${st.settled}, first out of order ${st.firstBad}, values ${st.values}, done ${st.done} ` +
  `(one object: ${st.sameDone}), errors ${st.errors}`;

const tick = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  // 1. A backlog of 1500; 1000 read (the bottom of the ring moves); 1600 more (the top wraps,
  //    the ring is full at 2047 items, 53 go to a second ring); 3000 more (a third ring);
  //    then all 5100.
  const ee = new EventEmitter();
  const it = on(ee, 'x');
  emitRange(ee, 0, 1500);
  print('1. read 1000, first bad', await readInOrder(it, 0, 1000), 'left', size(it));
  emitRange(ee, 1500, 1600);
  print('1. backlog after the wrap', size(it));
  emitRange(ee, 3100, 3000);
  print('1. backlog', size(it));
  print('1. read 5100, first bad', await readInOrder(it, 1000, 5100), 'left', size(it));
  await it.return();

  // 2. 3000 next() calls wait (2 rings); 3 events go to the first 3; return() gives the other
  //    2997 the done result, in order.
  const ee2 = new EventEmitter();
  const it2 = on(ee2, 'x');
  const st2 = waiting(it2, 3000);
  emitRange(ee2, 0, 3);
  await it2.return();
  await tick();
  print('2. 3000 waiting, 3 events, return:', show(st2));

  // 3. A new iterator (rings from the pool): a backlog of 2100, read in order.
  const ee3 = new EventEmitter();
  const it3 = on(ee3, 'x');
  emitRange(ee3, 0, 2100);
  print('3. read 2100, first bad', await readInOrder(it3, 0, 2100), 'left', size(it3));
  await it3.return();

  // 4. An error with 2100 next() calls that wait: the first rejects, the rest are done.
  const ee4 = new EventEmitter();
  const it4 = on(ee4, 'x');
  const st4 = waiting(it4, 2100);
  ee4.emit('error', new Error('bad'));
  await tick();
  print('4. 2100 waiting, error:', show(st4));

  Array.prototype.shift = shift;
  print('Array.prototype.shift calls', shiftCalls);
})();
