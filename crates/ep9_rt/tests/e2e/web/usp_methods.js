// URLSearchParams methods (map M4 W7 piece P4a USP): append, delete and has (with the value
// argument), get, getAll, set, size, sort (stable, by UTF-16 code units; node's insertion sort
// below 50 pairs and its merge sort from 50 on), toString (node's form-urlencoded serializer
// for every code unit class), forEach, and the live iterators.
const j = (sp) => JSON.stringify([...sp]);
const esc = (s) => s.replace(/[^\x20-\x7e]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);

print('-- append, get, getAll, has, size');
const sp = new URLSearchParams();
print(sp.size, sp.get('a'), JSON.stringify(sp.getAll('a')), sp.has('a'), sp.toString() === '');
print(sp.append('a', '1'), sp.size);
sp.append('a', 2);
sp.append('b', undefined);
sp.append(null, '\uD800');
print(sp.size, sp.get('a'), JSON.stringify(sp.getAll('a')), sp.get('b'), esc(sp.get('null')), sp.get('A'));
print(sp.has('a'), sp.has('a', '2'), sp.has('a', 2), sp.has('a', '3'), sp.has('a', undefined), sp.has('b', 'undefined'));
print(sp.toString());

print('-- delete');
const d = new URLSearchParams('a=1&b=2&a=3&a=1&c=4');
d.delete('a', '1');
print(j(d), d.size);
d.delete('a', undefined);
print(j(d));
d.delete('zz');
d.delete('c', 'nope');
print(j(d));
d.delete('b');
d.delete('c');
print(j(d), d.size, JSON.stringify(d.toString()));
const d2 = new URLSearchParams('x=1');
d2.toString();
d2.delete('x');
print(JSON.stringify(d2.toString()));

print('-- set');
const s = new URLSearchParams('a=1&b=2&a=3&c=4&a=5');
s.set('a', 'x');
print(j(s));
s.set('d', 'new');
print(j(s));
s.set('b', null);
print(j(s), s.toString());

print('-- sort');
const so = new URLSearchParams('z=b&a=b&z=a&a=a&�=x&😀=y&ﬃ=z&=e&é=f&é=g');
so.sort();
print(esc(j(so)));
print(esc(so.toString()));
// Stable: the same name keeps the order of its values.
const st = new URLSearchParams();
for (let i = 0; i < 30; i++) st.append(['b', 'a', 'c'][i % 3], String(i));
st.sort();
print([...st.values()].join(','));
// 120 pairs: the merge sort path, stable too.
const big = new URLSearchParams();
for (let i = 0; i < 120; i++) big.append(`k${(i * 7) % 13}`, String(i));
const before = big.toString();
big.sort();
const keys = [...big.keys()];
print(keys.length, keys.slice(0, 5).join(','), keys.slice(-3).join(','));
print([...big].filter(([k]) => k === 'k5').map(([, v]) => v).join(','));
print(before === big.toString(), new URLSearchParams(before).size);
new URLSearchParams().sort();
const one = new URLSearchParams('b=1');
one.sort();
print(one.toString());

print('-- toString: the bytes that stay and the bytes that get %XX');
let all = '';
for (let c = 0; c < 128; c++) all += String.fromCharCode(c);
print(new URLSearchParams({ [all]: all }).toString());
print(new URLSearchParams([['éÿĀ߿ࠀ￿', '😀􏿿']]).toString());
print(new URLSearchParams([['a b', 'c+d'], ['', ''], ['&=', '?#']]).toString());
const t = new URLSearchParams('a=1');
print(t.toString(), t.toString() === t.toString());
t.append('b', ' ');
print(t.toString());
t.set('a', '~');
print(t.toString(), String(t), `${t}`, t + '');

print('-- forEach');
const fe = new URLSearchParams('a=1&b=2&c=3');
const seen = [];
fe.forEach(function (value, name, obj) {
  seen.push(`${name}=${value}`, this === undefined, obj === fe);
});
print(seen.join(' '));
const ctx = { tag: 'ctx' };
fe.forEach(function () { seen.push(this.tag); }, ctx);
print(seen.slice(-3).join(' '));
const live = [];
fe.forEach((v, k) => {
  live.push(k);
  if (k === 'a') { fe.append('d', '4'); fe.delete('b'); }
});
print(live.join(','), j(fe));
const fn = (...args) => args.length;
fe.forEach(fn);
print(fe.forEach(() => 1));

print('-- iterators');
const its = new URLSearchParams('a=1&b=2');
const e = its.entries();
print(JSON.stringify(e.next()));
its.append('c', '3');
print(JSON.stringify(e.next()), JSON.stringify(e.next()));
print(JSON.stringify(e.next()), JSON.stringify(e.next()));
its.append('d', '4');
print(JSON.stringify(e.next()));
const k = its.keys();
k.next();
its.delete('a');
print(JSON.stringify([...k]));
const v = its.values();
print(JSON.stringify(v.next()), JSON.stringify([...v]));
const pair = its.entries().next().value;
pair[0] = 'changed';
print(j(its), Array.isArray(pair));
const fresh = new URLSearchParams('x=1');
print(JSON.stringify(Array.from(fresh.keys())), JSON.stringify(Array.from(fresh)));
const [[n1, v1]] = new URLSearchParams('n=v');
print(n1, v1);
for (const [name, value] of new URLSearchParams('p=q&r=s')) print(name, value);
