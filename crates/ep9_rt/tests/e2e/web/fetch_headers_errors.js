// The errors of Headers (R40 W2-1), with undici's texts (node v24.22.1): the init conversions,
// the pair length, a bad name or value, the ByteString rule, the argument counts; the order of
// the record keys and of the conversions.
const show = (v) => JSON.stringify(v);
const err = (e) => [e.name, e.code, show(e.message)].join(' ');
function run(label, f) {
  try {
    print(label, 'gives', show(f()));
  } catch (e) {
    print(label, err(e));
  }
}
const all = (h) => [...h];
// The init.
for (const init of [null, 5, 'ab', true, Symbol('s'), 10n]) {
  run(`init ${typeof init} ${init === null ? 'null' : ''}`, () => all(new Headers(init)));
}
run('pair of 1', () => all(new Headers([['a']])));
run('pair of 3', () => all(new Headers([['a', '1', '2']])));
run('pair of 0 after a bad name', () => all(new Headers([['a b', '1'], []])));
run('bad name before a pair of 0', () => all(new Headers([[], ['a b', '1']])));
run('pair not iterable', () => all(new Headers([5])));
run('pair null', () => all(new Headers([null])));
run('pair object', () => all(new Headers([{}])));
run('pair string', () => all(new Headers(['ab'])));
run('iterator gives no object', () => all(new Headers({ [Symbol.iterator]() { return 5; } })));
run('iterator next not a function', () => all(new Headers({ [Symbol.iterator]() { return { next: 1 }; } })));
run('wide in a pair', () => all(new Headers([['a', 'xĀ']])));
run('symbol in a pair', () => all(new Headers([['a', Symbol('v')]])));
run('wide in a record key', () => all(new Headers({ 'aĀ': '1' })));
run('wide in a record value', () => all(new Headers({ a: 'Ā' })));
run('symbol record key', () => all(new Headers({ a: '1', [Symbol('k')]: '2' })));
run('symbol record value', () => all(new Headers({ a: Symbol('v') })));
// The order of the record: own names (also not enumerable) then symbols; the values are read
// in that order, all before the first check of a name.
const reads = [];
const rec = {};
Object.defineProperty(rec, 'hidden', { get() { reads.push('hidden'); return 'h'; }, enumerable: false });
Object.defineProperty(rec, 'b', { get() { reads.push('b'); return 'bad\nvalue'; }, enumerable: true });
Object.defineProperty(rec, '1', { get() { reads.push('1'); return 'one'; }, enumerable: true });
Object.defineProperty(rec, 'a b', { get() { reads.push('a b'); return 'x'; }, enumerable: true });
run('record order', () => all(new Headers(rec)));
print('reads', show(reads));
const proto = Object.create({ inherited: '1' });
proto.own = '2';
run('record own only', () => all(new Headers(proto)));
run('record __proto__', () => all(new Headers(JSON.parse('{"__proto__":"x","a":"1"}'))));
// The sequence: each inner pair is read in full before the next.
const seq = [];
const pair = (n, v) => ({ *[Symbol.iterator]() { seq.push(`${n} name`); yield n; seq.push(`${n} value`); yield v; } });
run('sequence order', () => all(new Headers([pair('a', '1'), pair('b c', '2'), pair('d', '4')])));
print('sequence reads', show(seq));
// Names and values.
const h = new Headers();
for (const [n, v] of [['a b', '1'], ['', '1'], ['a:', '1'], ['é', '1'], ['a', 'x\ny'], ['a', 'x\0y'], ['a', 'x\ry'], ['a', ' x\ny '], ['a b', 'x\ny'], ['aĀ', 'x'], ['a', 'Ā'], ['a b', 'Ā'], ['aĀ', 'x\ny']]) {
  run(`append ${show(n)} ${show(v)}`, () => h.append(n, v));
  run(`set ${show(n)} ${show(v)}`, () => h.set(n, v));
}
for (const n of ['a b', '', 'Ā', 'é']) {
  for (const m of ['get', 'has', 'delete']) run(`${m} ${show(n)}`, () => h[m](n));
}
run('append symbol name', () => h.append(Symbol('n'), 'v'));
run('append symbol value', () => h.append('a', Symbol('v')));
run('set symbol value', () => h.set('a', Symbol('v')));
run('get symbol', () => h.get(Symbol('n')));
// The conversions run in order: the name, then the value.
const conv = [];
const named = (s) => ({ toString() { conv.push(s); return s; } });
run('append conversion order', () => h.append(named('a b'), named('v')));
print('conversions', show(conv));
conv.length = 0;
run('set wide name, then value', () => h.set(named('Ā'), named('v')));
print('conversions', show(conv));
print('list after the errors', show(all(h)));
// The argument counts.
run('append()', () => h.append());
run('append(a)', () => h.append('a'));
run('set(a)', () => h.set('a'));
run('get()', () => h.get());
run('has()', () => h.has());
run('delete()', () => h.delete());
run('forEach()', () => h.forEach());
run('forEach(5)', () => h.forEach(5));
run('append(a, undefined)', () => { h.append('a', undefined); return h.get('a'); });
