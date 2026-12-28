// stress-every: 61
// The members of URL and URLSearchParams with a short form in ep9 (href, searchParams, size, toString, toJSON, next and
// the empty parts), in each form of a call: the same results before and after a change of the URL or its list, for a
// subclass, an object with more properties, a frozen one, one of another realm and a wrong receiver.
'use strict';
const vm = require('node:vm');

const getter = (C, key) => Object.getOwnPropertyDescriptor(C.prototype, key).get;
const attempt = (f) => {
  try {
    const v = f();
    return typeof v === 'string' ? JSON.stringify(v) : v instanceof URLSearchParams ? `list ${v}` : String(v);
  } catch (e) {
    return `${e.name}: ${e.message}`;
  }
};
// Each way to call the method `key` of `o`, which gives one text.
const calls = (C, o, key) => {
  const f = C.prototype[key];
  const bound = f.bind(o);
  const all = [
    () => o[key](), () => o[key](1), () => o[key](1, 2), () => o[key](1, 2, 3), () => o[key](...[]), () => o[key](...[1]),
    () => f.call(o), () => f.call(o, 1), () => f.apply(o), () => f.apply(o, [1, 2]), () => bound(), () => bound(1),
    () => Reflect.apply(f, o, []), () => o?.[key]?.(), () => [0].map(f, o)[0],
  ];
  const texts = new Set();
  for (let i = 0; i < 3; i++) for (const one of all) texts.add(attempt(one));
  return [...texts].join(' <> ');
};
const reads = (C, o, key) => {
  const f = getter(C, key);
  const texts = new Set();
  for (let i = 0; i < 3; i++) for (const one of [() => o[key], () => Reflect.get(C.prototype, key, o), () => f.call(o), () => f.bind(o)()]) texts.add(attempt(one));
  return [...texts].join(' <> ');
};
const parts = ['href', 'username', 'password', 'port', 'search', 'hash', 'searchParams', 'host', 'hostname', 'pathname', 'protocol', 'origin'];
const showUrl = (what, o) => {
  print(what, parts.map((key) => reads(URL, o, key)).join(' | '));
  print(what, calls(URL, o, 'toString'), calls(URL, o, 'toJSON'));
};
const showList = (what, o) => print(what, reads(URLSearchParams, o, 'size'), calls(URLSearchParams, o, 'toString'));

for (const text of ['http://h', 'http://u@h', 'http://u:p@h:81/a?q=1#f', 'http://:p@h/?#', 'mailto:a', 'file:///x', 'a://h?', 'blob:http://h:1/x']) showUrl(text, new URL(text));

const u = new URL('http://h/p');
for (const [key, value] of [['hash', 'x'], ['hash', ''], ['port', '99'], ['port', ''], ['username', 'n'], ['password', 'w'], ['username', ''], ['password', ''], ['search', 'a=1'], ['search', '?'], ['search', ''], ['href', 'https://k:9/?z#y'], ['host', 'q:7'], ['protocol', 'ws'], ['pathname', 'm n']]) {
  u[key] = value;
  showUrl(`${key}=${value}`, u);
}
const { searchParams: list } = u;
for (const change of [() => list.append('a', 'b c'), () => list.set('a', '\u20ac'), () => list.delete('a'), () => list.delete('z'), () => list.sort(), () => { u.search = '?k=v&k=w'; }]) {
  change();
  showList('list of the URL', list);
  showUrl('URL of the list', u);
}
for (const init of [undefined, '', 'a', 'a=1&b=2', [['x', 'y']], { k: 'v', l: 'w', m: '' }]) showList(`list of ${JSON.stringify(init)}`, new URLSearchParams(init));

class SubU extends URL {
  more = 1;
}
class SubP extends URLSearchParams {
  get size() { return `sub ${super.size}`; }
  toString() { return `sub ${super.toString()}`; }
}
showUrl('subclass', new SubU('http://h/?s=1'));
const sub = new SubP('a=1&b=2');
print('subclass', sub.size, sub.toString(), `${sub}`, getter(URLSearchParams, 'size').call(sub), URLSearchParams.prototype.toString.call(sub));
showUrl('more properties', Object.assign(new URL('http://h/?s=1'), { extra: 1 }));
showUrl('frozen', Object.freeze(new URL('http://h/?s=1#t')));
showList('frozen', Object.freeze(new URLSearchParams('a=1')));
const other = Object.setPrototypeOf(new URL('http://h/?s=1'), null);
print('no prototype', URL.prototype.toString.call(other), getter(URL, 'port').call(other) === '', getter(URL, 'hash').call(other) === '');

for (const o of [undefined, null, 1, 'x', {}, URL.prototype, URLSearchParams.prototype, new URLSearchParams('a'), new URL('http://h/'), Object.create(new URL('http://h/')), new Proxy(new URL('http://h/'), {})]) {
  const line = [];
  for (const key of ['toString', 'toJSON']) line.push(attempt(() => URL.prototype[key].call(o)), attempt(() => URL.prototype[key].bind(o)()));
  for (const key of ['href', 'port', 'username', 'password', 'hash', 'search', 'searchParams']) line.push(attempt(() => getter(URL, key).call(o)));
  line.push(attempt(() => URLSearchParams.prototype.toString.call(o)), attempt(() => getter(URLSearchParams, 'size').call(o)));
  print(line.join(' | '));
}

// The step of an iterator.
const step = Object.getPrototypeOf(new URLSearchParams().keys()).next;
const steps = (it, way = () => it.next(), n = 5) => {
  const got = [];
  for (let i = 0; i < n; i++) got.push(JSON.stringify(way(it)));
  return got.join(' ');
};
for (const kind of ['keys', 'values', 'entries']) {
  const made = (text = 'a=1&b=\u20ac&a=3') => new URLSearchParams(text)[kind]();
  const texts = new Set();
  for (const way of [(it) => it.next(), (it) => it.next(1), (it) => it.next(1, 2), (it) => it.next(1, 2, 3), (it) => it.next(...[]), (it) => step.call(it), (it) => step.bind(it)(), (it) => Reflect.apply(step, it, []), (it) => it?.next?.()]) texts.add(steps(made(), way));
  print(kind, [...texts].join(' <> '));
  print(kind, 'empty', steps(made(''), undefined, 2), 'frozen', steps(Object.freeze(made())), 'more', steps(Object.assign(made(), { more: 1 })));
  for (const change of [(l) => l.delete('a'), (l) => l.append('z', '9'), (l) => l.sort(), (l) => l.set('b', 'new'), (l) => { for (const k of [...l.keys()]) l.delete(k); }]) {
    const list = new URLSearchParams('c=1&a=2&b=3&a=4');
    const seen = [];
    for (const v of list[kind]()) if (seen.push(String(v)) === 2) change(list);
    const it = list[kind]();
    it.next();
    change(list);
    print(kind, seen.join(' '), '|', steps(it, undefined, 3), '|', [...list[kind]()].join(' '), '|', Array.from(list[kind](), String).length);
  }
  const twice = made();
  print(kind, [...twice].length, [...twice].length, JSON.stringify(twice.next()), JSON.stringify(Object.getOwnPropertyDescriptors(made().next())));
}
for (const o of [undefined, null, 1, {}, [], new URLSearchParams('a'), Object.create(new URLSearchParams('a').keys()), new Proxy(new URLSearchParams('a').keys(), {})]) print('step of another', attempt(() => step.call(o)), attempt(() => ({ next: step }).next()));

const inside = vm.runInNewContext('(o, f, g) => { const out = []; for (let i = 0; i < 3; i++) out.push(o.toString(), o.toJSON(), f.call(o), g.call(o), o.port, o.searchParams.size, `${o.searchParams}`); return out.join(); }', {});
print('another realm', inside(new URL('http://h/?a=1'), URL.prototype.toString, getter(URL, 'hash')));
