// The number of a timer that ran, started again and ended names no other timer.
'use strict';
let runs = 0;
let id;
const t = setTimeout(() => {
  if (++runs === 1) {
    setImmediate(() => { id = +t; t.refresh(); });
    return;
  }
  setImmediate(() => {
    const others = Array.from({ length: 4 }, (_, i) => setTimeout(() => {
      console.log('other', i);
      if (i === 3) second();
    }, 1));
    clearTimeout(id);
    clearTimeout(String(id));
    console.log(others.some((o) => o._destroyed));
  });
}, 1);

// The number of a timer that ended: clearTimeout(number) is for good, refresh() does not start it again.
// It begins after the last line of the first part: the order of the lines is no question of the time.
function second() {
  let ended = 0;
  const old = setTimeout(() => { ended++; }, 1);
  setTimeout(() => {
    clearTimeout(+old);
    old.refresh();
    setTimeout(() => console.log('ended', ended, old._idleTimeout, old._onTimeout), 30);
  }, 30);
}
