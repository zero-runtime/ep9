// util.inspect and console.log of a URL, its URLSearchParams and their iterators, through the
// [util.inspect.custom] methods of node's lib/internal/url.js (research 38 phase U4).
'use strict';
const util = require('util');
const u = new URL('https://user:pw@example.com:8443/a/b?x=1&y=2&y=3#frag');
print(util.inspect(u));
print(util.inspect({ nested: { u } }, { depth: 1 }));
print(util.inspect({ nested: { u } }, { depth: 0 }));
print(util.inspect([u.searchParams, u.searchParams.entries()]));
print(util.inspect(new URL('file:///dir/x')));
print(util.inspect(new URL('blob:https://example.com/id')));
class Named extends URL {}
print(util.inspect(new Named('http://example.com/')));
const Anonymous = (() => class extends URL {})();
print(util.inspect(new Anonymous('http://example.com/')).split('\n')[0]);
const sp = new URLSearchParams([['long key '.repeat(4), 'long value '.repeat(4)], ['b', 'c']]);
print(util.inspect(sp));
print(util.inspect(sp.values()));
print(util.inspect(new URLSearchParams([['nested', 'x']]).entries(), { depth: 0 }));
print(util.inspect(new URLSearchParams('a=%27quote%27&b="dq"')));
console.log(new URL('http://example.com/log?q=1'));
console.log('%s', new URL('http://example.com/s'));
console.log(new URLSearchParams('c=1'));
print(String(new URL('http://example.com/str')), `${new URLSearchParams('t=1')}`);
const custom = Symbol.for('nodejs.util.inspect.custom');
print(typeof URL.prototype[custom], URL.prototype[custom].length,
  URLSearchParams.prototype[custom].length, Object.getOwnPropertyDescriptor(URL.prototype, custom).enumerable);
// A direct call of the methods (review r1): node's methods call their own util.inspect, so 2
// arguments give the text, and a third argument is never called (with showHidden too).
const d = new URL('http://example.com/d?k=v');
print(d[custom](2, {}));
let called = 0;
const notCalled = () => { called++; return 'fn'; };
print(d[custom](2, {}, notCalled) === d[custom](2, {}), called);
print(d[custom](2, { showHidden: true }, notCalled), called);
print(d.searchParams[custom](2, {}), d.searchParams.keys()[custom](2, {}, notCalled), called);
