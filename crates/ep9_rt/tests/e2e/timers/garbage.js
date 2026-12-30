// stress-every: 1000
// node-flag: --expose-gc
// Timers that ran or were cleared are garbage when nobody holds them, with their callbacks and
// arguments; one that waits is not. (50 of each, made in 25 turns: a word that is left on the native
// stack can keep one of them, or those of one turn.)
const refs = {};
const watch = (name, o) => (refs[name] ??= []).push(new WeakRef(o));
const kinds = [
  ['timeout', setTimeout, clearTimeout],
  ['interval', setInterval, clearInterval],
  ['immediate', (f, ms, ...args) => setImmediate(f, ...args), clearImmediate],
];
function make() {
  for (const [name, set, clear] of kinds) {
    const big = { name };
    const t = set(function () {
      if (name === 'interval') clearInterval(this);
    }, 1, big);
    watch(`${name} that ran`, t);
    watch(`${name} argument`, big);
    const f = () => {};
    const c = set(f, 1, f);
    watch(`${name} cleared`, c);
    clear(c);
  }
  const read = setTimeout(() => {}, 1);
  watch('number read', read);
  if (!(+read > 0)) print('no number');
  const waits = setTimeout(() => {}, 60000);
  watch('waits', waits);
  waits.unref();
}
let turns = 0;
const wait = setInterval(() => {
  if (++turns <= 25) {
    make();
    make();
    return;
  }
  globalThis.gc();
  if (turns < 30) return;
  clearInterval(wait);
  for (const name in refs) {
    const gone = refs[name].filter((ref) => ref.deref() === undefined).length;
    print(name, gone >= 40 ? 'gone' : gone === 0 ? 'there' : gone);
  }
}, 2);
