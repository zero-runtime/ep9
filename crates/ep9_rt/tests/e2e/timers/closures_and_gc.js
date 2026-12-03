// Timer and immediate callbacks keep their closures and arguments alive across collections
// (only the runtime's keep table holds them).
const seen = [];
for (let i = 0; i < 40; i++) {
  const data = { i, list: [i, i * 2, 'item ' + i] };
  setTimeout((extra) => {
    gc();
    seen.push(data.list[2] + extra.tag + data.list[1]);
  }, 1, { tag: '/' + i + '/' });
}
gc();
setTimeout(() => {
  gc();
  print(seen.length, seen[0], seen[39]);
  setImmediate((o) => { gc(); print('immediate', o.k.join('')); }, { k: ['a', 'b', 'c'] });
}, 1);
