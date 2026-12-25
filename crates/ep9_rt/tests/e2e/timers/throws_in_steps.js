// stress-every: 1000
// A step of a timer throws outside its callback (a field that a program froze or made an accessor): with a
// listener for the error the timer is over, the others run, and the process ends.
const log = [];
process.on('uncaughtException', (e) => log.push(`caught ${e.name}`));
const every = (ms, name) => setInterval(() => log.push(name), ms);
const accessor = (t, name, get, set) => Object.defineProperty(t, name, { get, set });
const fail = () => {
  throw new RangeError('step');
};
Object.freeze(every(1, 'never: frozen'));
const later = setInterval(() => {
  log.push('frozen in its callback');
  Object.freeze(later);
}, 2);
const symbol = setInterval(() => {
  log.push('a symbol for _repeat');
  symbol._repeat = Symbol('s');
}, 3);
accessor(every(4, 'never: a getter'), '_onTimeout', fail);
const start = every(5, '_idleStart');
accessor(start, '_idleStart', () => 0, fail);
const next = every(6, '_idleNext');
// (node writes null there first, then the list)
let link = next._idleNext;
accessor(next, '_idleNext', () => link, (x) => (x === null ? (link = x) : fail()));
accessor(setTimeout(() => log.push('never: arguments'), 7), '_timerArgs', fail);
const reads = setInterval(() => {
  log.push('a getter for _idlePrev');
  accessor(reads, '_idlePrev', fail, () => {});
}, 10);

// refresh() of a timer that waits: a throw at the first step leaves it as it was.
const old = setTimeout(() => log.push('still waits'), 8);
let bad = true;
let at = old._idleStart;
accessor(old, '_idleStart', () => at, (x) => (bad ? fail() : (at = x)));
try {
  old.refresh();
} catch (e) {
  log.push(`refresh ${e.name}`);
}
bad = false;
setTimeout(() => log.push('behind them'), 11);
process.on('exit', () => {
  for (const line of log.sort()) print(line);
});
