// refresh() starts a timer again from now: before it ran, after it ran, in its callback; not after a
// clear.
const order = [];
const log = (x) => {
  // (the 11th line is the last one)
  if (order.push(x) !== 11) return;
  print(order.indexOf('early') < order.indexOf('late'));
  for (const line of order.sort()) print(line);
};
const spin = (ms) => {
  const end = performance.now() + ms;
  while (performance.now() < end);
};
let runs = 0;
const again = setTimeout(function () {
  log(`again ${++runs} ${this === again} ${this._destroyed}`);
  if (runs === 1) {
    // (in the callback: it runs once more)
    this.refresh();
    log(`refreshed ${this._destroyed} ${this._idleNext !== null}`);
  } else {
    setTimeout(() => {
      log(`after ${again._destroyed} ${again._idleNext}`);
      if (runs < 3) {
        const number = +again;
        again.refresh();
        // (a timer that ran gets a new number)
        log(`anew ${again._destroyed} ${+again > number}`);
      }
    }, 1);
  }
}, 1);

// A refresh puts off the end. (A slow machine must not make both due at once.)
const late = setTimeout(() => log('late'), 400);
const early = setTimeout(() => log('early'), 420);
spin(300);
late.refresh();

const gone = setTimeout(() => log('never'), 5);
clearTimeout(gone);
print(gone.refresh() === gone, gone._destroyed, gone._idleTimeout);

// With another delay, and an object that nobody started.
const other = setTimeout(() => log('other'), 60000);
other._idleTimeout = 2;
other.refresh();
const made = new other.constructor(function (...args) {
  log(`made ${args} ${this === made}`);
}, 3, [1, 2], false, true);
print(made._idleStart, made._idleNext === made, made.hasRef(), made._destroyed);
made.refresh();
