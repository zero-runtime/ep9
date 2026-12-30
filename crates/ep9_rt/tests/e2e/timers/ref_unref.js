// stress-every: 1000
// A timer or an immediate with unref() does not keep the process alive; ref() takes it back.
const never = (name) => () => print('never', name);
const a = setTimeout(never('a'), 60000);
print(a.hasRef(), a.unref() === a, a.hasRef(), a.unref().hasRef());
const b = setInterval(never('b'), 60000).unref();
print(b.hasRef());
setTimeout(never('c'), 60000).unref();
const d = setTimeout(never('d'), 60000);
d.unref();
d.ref();
d.ref();
print(d.hasRef());
clearTimeout(d);
print(d.hasRef());

// An unref'd timer runs while something else keeps the process alive.
const order = [];
const e = setTimeout(() => order.push('e'), 1);
e.unref();
const i = setInterval(() => order.push('i'), 1).unref();
const wait = setInterval(() => {
  if (order.length < 3) return;
  clearInterval(wait);
  print(order[0], order[1], e.hasRef(), e._destroyed);
  i.ref();
  const seen = order.length;
  const alive = setInterval(() => {
    if (order.length === seen) return;
    print('still alive');
    clearInterval(alive);
    i.unref();
    immediates();
  }, 1).unref();
}, 1);

// Immediates: one with no reference runs in the phase of the others.
function immediates() {
  const seen = [];
  setImmediate(() => seen.push('first')).unref();
  const m = setImmediate(() => seen.push('second'));
  setImmediate(() => {
    seen.push('third');
    print(seen.join());
    const last = setImmediate(() => print('last', last.hasRef()));
    print(last.hasRef(), last.unref().hasRef(), last.ref().hasRef());
  }).unref().ref();
  print(m.hasRef());
}
process.on('exit', () => {
  // (nothing waits any more but these)
  setImmediate(never('at exit'));
  print('exit');
});
