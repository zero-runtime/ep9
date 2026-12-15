// events.on: the order of its 2 queues (Codex r1 #2 on map M4 W6 piece P2 EVT). The queues are
// node's FixedQueue (rings of 2048 slots, an Array shift moved all the items that are left, so
// a drain of n items was O(n^2)). Checked against node, with small sizes for the --gc-stress
// run: the FIFO order of a backlog that is read, filled and read again; next() calls that
// wait, then get events, an error or the close, in their order; the queues do not call
// Array.prototype.shift (node's FixedQueue does not). tests/plain/events_on_rings.js has the
// cases past many rings (plain mode only).
'use strict';
const { EventEmitter, on } = require('events');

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

// `count` next() calls that wait. Each one, when it settles, must be the next in order; gives
// the state: the settled count, the first index out of order (-1: none), the results.
function waiting(it, count) {
  const st = { settled: 0, firstBad: -1, values: 0, done: 0, errors: 0, doneResult: null, sameDone: true };
  for (let i = 0; i < count; i++) {
    it.next().then((r) => {
      if (st.firstBad === -1 && i !== st.settled) st.firstBad = i;
      st.settled++;
      if (r.done) {
        st.done++;
        if (st.doneResult === null) st.doneResult = r;
        else if (st.doneResult !== r) st.sameDone = false;
      } else {
        st.values++;
      }
    }, (e) => {
      if (st.firstBad === -1 && i !== st.settled) st.firstBad = i;
      st.settled++;
      st.errors++;
      st.error = e.message;
    });
  }
  return st;
}

const show = (st) =>
  `settled ${st.settled}, first out of order ${st.firstBad}, values ${st.values}, done ${st.done} ` +
  `(one object: ${st.sameDone}), errors ${st.errors}${st.error ? ` (${st.error})` : ''}`;

const tick = () => new Promise((resolve) => setImmediate(resolve));

// Each case runs in its own function, so its iterator (2 rings of 2048 slots) is garbage
// when the case ends: a --gc-stress run collects before each allocation.
const cases = [
  // 1. A backlog of 6; 4 read; 4 more; then all 6, in order.
  async () => {
    const ee = new EventEmitter();
    const it = on(ee, 'x');
    emitRange(ee, 0, 6);
    print('1. backlog', size(it));
    print('1. read 4, first bad', await readInOrder(it, 0, 4), 'left', size(it));
    emitRange(ee, 6, 4);
    print('1. read 6, first bad', await readInOrder(it, 4, 6), 'left', size(it));
    print('1. return', JSON.stringify(await it.return()), 'listeners', ee.listenerCount('x'), ee.listenerCount('error'));
  },

  // 2. 5 next() calls wait; 2 events go to the first 2; return() gives the other 3 the done
  //    result (one object), in order.
  async () => {
    const ee = new EventEmitter();
    const it = on(ee, 'x');
    const st = waiting(it, 5);
    emitRange(ee, 0, 2);
    print('2. size', size(it));
    await tick();
    print('2. after 2 events:', show(st));
    const ret = await it.return();
    await tick();
    print('2. after return:', show(st), 'return is the done result', ret === st.doneResult);
    print('2. next after return', JSON.stringify(await it.next()));
  },

  // 3. An error with 3 next() calls that wait: the first one rejects, the other 2 are done.
  async () => {
    const ee = new EventEmitter();
    const it = on(ee, 'x');
    const st = waiting(it, 3);
    ee.emit('error', new Error('bad'));
    await tick();
    print('3. error with 3 waiting:', show(st));
    print('3. next after the error', JSON.stringify(await it.next()));
  },

  // 4. An error after a backlog of 2: the 2 events, then the error once, then done.
  async () => {
    const ee = new EventEmitter();
    const it = on(ee, 'x');
    emitRange(ee, 0, 2);
    ee.emit('error', new Error('late'));
    const r = [];
    for (let i = 0; i < 4; i++) {
      try {
        const v = await it.next();
        r.push(v.done ? 'done' : v.value[0]);
      } catch (e) {
        r.push(`error ${e.message}`);
      }
    }
    print('4. backlog then error:', r.join(', '));
  },

  // 5. The queues do not call Array.prototype.shift (a backlog of 3 read, 2 next() calls that
  //    wait, then the close).
  async () => {
    const shift = Array.prototype.shift;
    let shiftCalls = 0;
    Array.prototype.shift = function () {
      shiftCalls++;
      return Reflect.apply(shift, this, arguments);
    };
    const ee = new EventEmitter();
    const it = on(ee, 'x');
    emitRange(ee, 0, 3);
    const bad = await readInOrder(it, 0, 3);
    const st = waiting(it, 2);
    await it.return();
    await tick();
    Array.prototype.shift = shift;
    print('5. first bad', bad, show(st));
    print('5. Array.prototype.shift calls', shiftCalls);
  },
];

(async () => {
  for (const c of cases) await c();
})();
