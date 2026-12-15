// The link between a URL and its URLSearchParams (research 38 phase U4, node's design): the
// object is made at the first read of searchParams and is the same object after; a change of the
// list goes to the URL at its next read (href, search, toString, toJSON, a setter); a write of
// href or search makes the URL the source and gives the list its new search; other setters keep
// the list.
'use strict';
const u = new URL('https://example.com/p?a=1&b=2#h');
const sp = u.searchParams;
print(sp === u.searchParams, sp instanceof URLSearchParams, sp.size, String(sp));
sp.append('c', '3 4');
print(u.href);
print(u.search, u.toString(), u.toJSON());
sp.delete('a');
u.hash = '#new';
print(u.href);
sp.set('b', '~x');
u.pathname = '/q';
print(u.href);
u.search = '?z=9&z=8';
print(sp.size, sp.getAll('z').join(','), u.href);
u.href = 'http://example.org/?k=v';
print(sp.get('k'), sp.size, u.href);
u.search = '';
print(sp.size, JSON.stringify(u.search), u.href);
sp.append('e', '');
print(u.href);
for (const key of [...sp.keys()]) sp.delete(key);
print(JSON.stringify(u.search), u.href);

// An empty search: the "?" stays in the href until the list changes.
const q = new URL('http://example.com/?');
print(q.href, JSON.stringify(q.search), q.searchParams.size);
q.searchParams.sort();
print(q.href);
const q2 = new URL('http://example.com/?#h');
print(q2.href, JSON.stringify(q2.search));
q2.searchParams.append('x', 'y');
print(q2.href);

// A change of the list removes the URL's search at once (node's setURLSearchParamsModified), so a
// read of the href through another path still sees the list's search.
const r = new URL('http://example.com/?drop=1#keep');
r.searchParams.delete('drop');
print(r.href, r.search, r.hash);
r.searchParams.append('n', '1');
print(r.href);

// The list's serialization (application/x-www-form-urlencoded) and the URL's own encoding differ.
const t = new URL('https://example.org/?foo=~bar&sp ace=1');
print(t.search);
t.searchParams.sort();
print(t.search, t.href);

// Opaque paths and non-special URLs keep their search in step too.
const o = new URL('mailto:someone@example.com?subject=hi');
o.searchParams.append('body', 'a b');
print(o.href);
const ns = new URL('foo://host/path?x=1');
ns.searchParams.set('x', '2');
print(ns.href);

// A copy is not linked.
const copy = new URLSearchParams(u.searchParams);
copy.append('only', 'copy');
print(u.href, String(copy));
// The searchParams of a URL made by URL.parse.
const parsed = URL.parse('http://example.com/?p=1');
parsed.searchParams.append('p', '2');
print(parsed.href);
// No own property for the list on the URL, before and after.
const fresh = new URL('http://example.com/?a=1');
const before = Reflect.ownKeys(fresh).length;
void fresh.searchParams;
print(before, Reflect.ownKeys(fresh).length);
