// stress-every: 7
// Elements that go and come at index 0: the start of the elements store moves (shift, splice near the
// start), finds free places again (push, unshift), on a page and in a large object, with young elements in
// an old Array, holes, and iterators in the middle.
const out = [];
const sum = (a) => a.reduce((s, v) => s + (v && v.id !== undefined ? v.id : v === undefined ? 1000 : v), 0);
function queue(length, turns) {
  const a = [];
  for (let i = 0; i < length; i++) a.push({ id: i });
  for (let i = 0; i < turns; i++) {
    const v = a.shift();
    a.push(i % 5 === 0 ? { id: v.id + 1 } : v);
  }
  out.push(length + ': ' + a.length + ' ' + a[0].id + ' ' + a[length - 1].id + ' ' + sum(a));
  return a;
}
queue(3, 20);
queue(40, 300);
queue(200, 500);
const long = queue(1200, 2600);

let gone = 0;
while (long.length > 5) gone += long.shift().id;
out.push(gone, long.length, sum(long));
for (let i = 0; i < 1300; i++) long.unshift(i % 100 === 0 ? { id: i } : i);
out.push(long.length, sum(long), long[0], long[1299].id, long[1300].id);
out.push(long.splice(3, 1), long.splice(2, 2, 'a', 'b', 'c').length, long.slice(0, 7).join());
out.push(long.splice(0, 1200).length, long.length, long[0]);

const holes = [];
for (let i = 0; i < 100; i++) if (i % 10 !== 3) holes[i] = i;
for (let i = 0; i < 4; i++) out.push(holes.shift());
out.push(holes.length, 9 in holes, 8 in holes, Object.keys(holes).length);

const half = [];
for (let i = 0; i < 80; i++) half.push(i + 0.5);
let seen = 0;
for (const v of half) {
  seen += v;
  if (half.length > 20) half.shift();
}
out.push(half.length, seen, half[0]);

const list = [];
for (let i = 0; i < 70; i++) list.push('s' + i);
const it = list.values();
it.next();
list.splice(0, 30);
out.push(it.next().value, list.pop(), list.length);
// `length` past the elements, with no elements at all too.
for (const n of [1, 2, 60]) {
  const none = [];
  none.length = n;
  out.push(String(none.shift()) + none.length);
  const some = [7];
  some.length = n;
  out.push(some.shift() + ',' + some.shift() + ',' + some.length);
}
list.length = 0;
list.push('again');
list.unshift('first');
out.push(list.join());
print(out.join('\n'));
