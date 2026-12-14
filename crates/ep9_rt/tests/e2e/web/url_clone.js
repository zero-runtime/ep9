// structuredClone refuses a URL and a URLSearchParams as node does (node marks both as not
// cloneable): a DataCloneError "Cannot clone object of unsupported type.", also inside another
// value and for a subclass. An object that only has URL.prototype is cloned as a plain object.
'use strict';
function tryClone(label, v) {
  try {
    const c = structuredClone(v);
    print(label, 'cloned', Object.prototype.toString.call(c), JSON.stringify(c));
  } catch (e) {
    print(label, e.name, e.message, e.code, e instanceof DOMException);
  }
}
const u = new URL('http://example.com/?a=1');
tryClone('url', u);
tryClone('searchParams', u.searchParams);
tryClone('params', new URLSearchParams('x=1'));
tryClone('nested', { a: [1, { u }] });
tryClone('in a Map', new Map([['k', new URLSearchParams()]]));
tryClone('subclass', new (class extends URL {})('http://example.com/'));
tryClone('USP subclass', new (class extends URLSearchParams {})('q=1'));
tryClone('proto only', Object.create(URL.prototype));
tryClone('USP proto only', Object.create(URLSearchParams.prototype));
tryClone('href', u.href);
tryClone('duck', { href: 'http://example.com/', protocol: 'http:' });
