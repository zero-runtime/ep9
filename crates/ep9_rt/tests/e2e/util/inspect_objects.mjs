// stress-every: 7
// Objects that `inspect` knows by more than their class: namespaces of modules, `arguments`, a URL.
import { inspect } from 'node:util';
import * as self from './inspect_objects.mjs';
import * as both from './lib/namespaces/one.mjs';

export { early, late };
const early = { a: 1 };
print(inspect(self));
print(inspect(self, { colors: true }));
print(inspect({ in: [self] }, { depth: 0 }), inspect({ in: { self } }, { depth: 0 }));
const late = 2;
print(inspect(self), inspect(self, { showHidden: true }));
print(inspect(both), inspect({ deep: { both } }, { depth: 1 }));
print(inspect(Object.freeze({ __proto__: null, [Symbol.toStringTag]: 'Other', a: 1 })));

function sloppy() { return arguments; } // eslint-disable-line prefer-rest-params
const given = sloppy(1, 'a', { b: [2] });
print(inspect(given), inspect(sloppy()), inspect([given]), inspect(given, { depth: -1 }));
given.more = 1;
print(inspect(given), inspect(given, { showHidden: true }));

class Own extends URL {}
const url = new URL('https://user:word@example.org:81/a/b?c=d#e');
print(inspect(url));
for (const options of [{ customInspect: false }, { customInspect: false, depth: 0 }]) {
  print(inspect(new Own('data:x'), options), inspect({ url: { url } }, options));
}
// (one with another prototype is no URL for node, and a getter of that name is asked)
for (const proto of [{}, Object.prototype]) {
  print(inspect(Object.setPrototypeOf(new URL('a:b'), proto), { customInspect: false }));
}
print(inspect(Object.assign(new URL('a:b'), { x: 1 }), { customInspect: false }), inspect({ href: 'a:b', protocol: 'a:' }));
class Link { get href() { print('asked'); return 'a:b'; } }
print(inspect(new Link()), inspect(Object.assign(new Link(), { x: 1 })));
class Bad { get href() { throw new Error('from the getter'); } }
try { inspect(new Bad()); } catch (e) { print(e.message); }
