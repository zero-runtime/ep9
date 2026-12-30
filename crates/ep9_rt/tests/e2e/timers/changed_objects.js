// stress-every: 1000
// A program can change a timer as any object: a new property, a frozen one, a getter, a subclass, a
// prototype. The timer still works, and clearTimeout still finds it.
'use strict';
const never = () => print('never');
const log = [];
const make = (name) => setTimeout(function (x) {
  log.push(`${name} ${x} ${this._destroyed} ${this._idleNext}`);
}, 1, 'arg');
const a = make('extra');
a.extra = { deep: 1 };
const b = make('deleted');
delete b._idleStart;
delete b._idlePrev;
const c = make('proto');
Object.setPrototypeOf(c, null);
const d = make('getter');
let reads = 0;
Object.defineProperty(d, '_onTimeout', {
  get() {
    reads++;
    return () => log.push('from a getter');
  },
  set() {},
  configurable: true,
});
const e = make('used as a prototype');
const child = Object.create(e);
print(child.hasRef(), child._idleTimeout);
const f = make('many');
for (let i = 0; i < 40; i++) f[`p${i}`] = i;
const g = make('sealed');
Object.seal(g);
const stops = [a, b, f, g].map((_, i) => {
  const t = setTimeout(never, 1);
  if (i === 0) t.extra = 1;
  if (i === 1) delete t._repeat;
  if (i === 2) for (let j = 0; j < 40; j++) t[`p${j}`] = j;
  if (i === 3) Object.seal(t);
  return t;
});
for (const t of stops) clearTimeout(t);
print(stops.map((t) => t._destroyed).join());
const frozen = Object.freeze(setTimeout(never, 60000));
try {
  clearTimeout(frozen);
} catch (e) {
  print(e.name);
}
try {
  frozen.unref();
} catch (e) {
  print(e.name, frozen.hasRef());
}
const Timeout = a.constructor;
class Mine extends Timeout {
  constructor(...args) {
    super(...args);
    this.mine = true;
  }
}
const m = new Mine(function () {
  log.push(`mine ${this.mine} ${this instanceof Mine}`);
}, 1, undefined, false, true);
print(m.refresh() === m, m.constructor === Mine);
Timeout.prototype.unref = () => 'patched';
print(make('patched').unref());
setTimeout(() => {
  for (const line of log) print(line);
  print(reads > 0, a._destroyed, c._destroyed, f._destroyed);
  process.exit();
}, 20);
