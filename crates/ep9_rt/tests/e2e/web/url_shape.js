// The URL class surface and the URLSearchParams link that R39 ticket A-2 (form B-3) keeps while it
// changes the shape of the class (now web/url/class.rs): own keys with symbols, each function's kind, a subclass,
// and the order of the user-visible calls (the size getter, toString) when a URLSearchParams
// change goes back to its URL. url_basics, url_errors, url_inspect and url_search_params pin the rest.
'use strict';
const skip = new Set(['prototype', 'constructor', 'length', 'name', 'createObjectURL', 'revokeObjectURL']);
const kind = (f) => {
  if (typeof f !== 'function') return String(f);
  let ctor = true;
  try { Reflect.construct(function () {}, [], f); } catch { ctor = false; }
  return `${JSON.stringify(f.name)}/${f.length}/own prototype ${Object.prototype.hasOwnProperty.call(f, 'prototype')}/ctor ${ctor}`;
};
print(Reflect.ownKeys(URL).filter((k) => k !== 'createObjectURL' && k !== 'revokeObjectURL').map(String).join(' | '));
print(Reflect.ownKeys(URL.prototype).map(String).join(' | '));
for (const [label, o] of [['URL', URL], ['URL.prototype', URL.prototype]]) {
  for (const k of Reflect.ownKeys(o)) {
    if (skip.has(k)) continue;
    const d = Object.getOwnPropertyDescriptor(o, k);
    print(label, String(k), 'value' in d ? `value ${kind(d.value)}` : `get ${kind(d.get)} set ${kind(d.set)}`);
  }
}
const u = new URL('http://example.com/p?a=1#f');
print(Reflect.ownKeys(u).length, Object.isExtensible(u), u instanceof URL, Object.prototype.toString.call(u));
class Sub extends URL { get extra() { return 'x'; } }
const s = new Sub('http://example.com/s?b=2');
print(s instanceof URL, s instanceof Sub, Object.prototype.toString.call(s), s.href, s.extra, String(s),
  JSON.stringify(s), s.searchParams.get('b'), URL.prototype.toString.call(s),
  Object.getOwnPropertyDescriptor(URL.prototype, 'href').get.call(s));
// The link: patch the 2 user-visible reads of the write-back, log their order.
const log = [];
const P = URLSearchParams.prototype;
const sizeD = Object.getOwnPropertyDescriptor(P, 'size');
const toStr = P.toString;
Object.defineProperty(P, 'size', { ...sizeD, get() { log.push('size'); return sizeD.get.call(this); } });
P.toString = function () { log.push('toString'); return toStr.call(this); };
const take = () => { const t = log.join(',') || '-'; log.length = 0; return t; };
const a = new URL('http://example.com/p?x=1#h');
const sp = a.searchParams;
print('link', sp === a.searchParams, take());
sp.append('y', '2');
print('append (with a search)', take(), a.href, take());
sp.set('x', '3');
print('set', take(), a.search, take(), String(a), take(), JSON.stringify(a), take());
const b = new URL('http://example.com/q#h');
const bp = b.searchParams;
bp.append('z', '1');
print('append (no search)', take(), b.href, take(), b.href, take());
b.search = '?w=5';
print('search=', take(), bp.get('w'), b.searchParams === bp, take());
b.href = 'http://example.com/r?v=6';
print('href=', take(), [...bp].join(';'), take());
bp.delete('v');
print('delete', take(), b.href, take());
try { b.href = 'not a url'; } catch (e) { print('bad href', e.code, take(), b.href, take()); }
Object.defineProperty(P, 'size', sizeD);
P.toString = toStr;
