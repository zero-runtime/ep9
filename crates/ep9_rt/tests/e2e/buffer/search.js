// indexOf, lastIndexOf and includes against a slow form of the rule, on random bytes of 2 letters.
// stress-every: 209
'use strict';
let seed = 12345;
const rnd = (n) => (seed = (seed * 1103515245 + 12345) % 2147483648) % n;
const slow = (hay, needle, from, step, back) => {
  const fits = (i) => i >= 0 && i % step === 0 && i + needle.length <= hay.length && needle.every((c, k) => hay[i + k] === c);
  if (back) { for (let i = Math.min(from, hay.length - needle.length); i >= 0; i--) if (fits(i)) return i; } else for (let i = Math.max(from, 0); i < hay.length; i++) if (fits(i)) return i;
  return -1;
};
let count = 0, found = 0;
for (let round = 0; round < 400; round++) {
  const hay = Buffer.alloc(rnd(40)).map(() => 97 + rnd(2)), needle = Buffer.alloc(1 + rnd(4)).map(() => 97 + rnd(2)), from = rnd(hay.length + 3);
  for (const [name, value, enc] of [['bytes', needle], ['view', new Uint8Array(needle)], ['latin1', needle.toString('latin1'), 'latin1'], ['utf8', needle.toString()], ['hex', needle.toString('hex'), 'hex'], ['base64', needle.toString('base64'), 'base64'], ...(needle.length === 1 ? [['number', needle[0]], ['number+', needle[0] + 256]] : [])]) {
    const got = [hay.indexOf(value, from, enc), hay.lastIndexOf(value, from, enc), hay.includes(value, from, enc)];
    const want = [slow(hay, [...needle], from, 1, false), slow(hay, [...needle], from, 1, true), slow(hay, [...needle], from, 1, false) !== -1];
    if (got.join() !== want.join()) throw new Error(`${name} ${hay} ${needle} ${from}: ${got} not ${want}`);
    count++; if (got[0] >= 0) found++;
  }
}
console.log(count, found);
// utf16le compares whole units from the start of the buffer on.
const wide = Buffer.from('abcabd\u20acabc', 'utf16le');
for (const [s, from] of [['c', 0], ['c', 5], ['abd', 0], ['\u20ac', 0], ['abc', 2], ['abc', 1000], ['x', 0], ['bc', -8]]) console.log(JSON.stringify(s), from, wide.indexOf(s, from, 'utf16le'), wide.includes(s, from, 'ucs2'));
const h = Buffer.from('hello hello');
for (const a of [['hello'], ['hello', 1], ['hello', -5], ['hello', -100], ['hello', 100], ['', 3], ['', 100], ['o', undefined], ['o', null], ['o', NaN], ['o', {}], [111], [111.9], [-145], [Buffer.alloc(0)], [new Uint8Array([108, 108])]]) console.log(h.indexOf(...a), h.lastIndexOf(...a), h.includes(...a));
for (const v of [undefined, null, {}, [], true, Symbol('s')]) try { console.log(h.indexOf(v)); } catch (e) { console.log(e.name, e.code, e.message); }
try { h.indexOf('a', 0, 'nope'); } catch (e) { console.log(e.name, e.code, e.message); }
