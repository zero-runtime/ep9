// clearTimeout and clearInterval take the object, its number and the text of the number; the number
// counts only when a program has read it.
const never = () => print('never');
clearTimeout(setTimeout(never, 1));
clearInterval(setTimeout(never, 1));
clearTimeout(setInterval(never, 1));
clearTimeout(+setTimeout(never, 1));
clearInterval(`${setInterval(never, 1)}`);
setTimeout(never, 1).close();
setInterval(never, 1)[Symbol.dispose]();
const map = {};
const t = setTimeout(never, 1);
map[t] = t;
for (const key in map) clearTimeout(key);
print(t._destroyed);

// Not a timer: nothing happens. (The number of an object that nobody converted is not known.)
let ran = 0;
const run = () => ran++;
const quiet = setTimeout(run, 1);
const id = quiet[Object.getOwnPropertySymbols(quiet).find((s) => s.description === 'asyncId')];
clearTimeout(id);
const loud = setTimeout(run, 1);
const n = +loud;
for (const v of [undefined, null, true, NaN, -1, 0, n + 0.5, `0${n}`, ` ${n}`, `${n}.0`, `${n}x`, '', {}, [], Symbol(), 1n, never]) {
  clearTimeout(v);
  clearInterval(v);
  clearImmediate(v);
}
clearImmediate(n);
clearImmediate(loud);
clearTimeout(setImmediate(run));
setTimeout(() => {
  setImmediate(() => {
    print('ran', ran);
    number();
  });
}, 5);

// A number that was read after the end of the timer names it still when refresh() started it again.
function number() {
  const old = +quiet;
  quiet.refresh();
  print(quiet._destroyed, +quiet > old);
  clearTimeout(old);
  print(quiet._destroyed, quiet.refresh()._destroyed);
  // (a number that was read before the end does not)
  const before = +loud;
  loud._onTimeout = () => print('runs', loud.hasRef());
  loud.refresh();
  clearTimeout(before);
  clearTimeout(+loud);
}

// An object that looks like a timer.
const like = { _onTimeout: never };
clearTimeout(like);
print(Object.keys(like).map((k) => `${k}: ${like[k]}`).join());
