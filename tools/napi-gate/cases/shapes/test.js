'use strict';
const { inspect, types } = require('util');
const m = require('./build/Release/shapes.node');
const tries = (f) => { try { return f(); } catch (e) { return e.name; } };

const e = m.external();
console.log(types.isExternal(e), types.isExternal({}), Object.isExtensible(e), Object.getPrototypeOf(e));
console.log(inspect({ e }).replace(/: [0-9a-f]+\]/, ': …]'), tries(() => { e.a = 1; }), tries(() => Object.setPrototypeOf(e, {})));

const traps = [];
const proxy = new Proxy([], { getPrototypeOf(t) { traps.push('getPrototypeOf'); return Reflect.getPrototypeOf(t); } });
console.log(m.prototype([]) === Array.prototype, m.prototype(proxy), traps);

const { both, method } = Object.getOwnPropertyDescriptors(m.classWithAccessor().prototype);
console.log([both.get.name, both.set.name, method.value.name]);

globalThis.take = (status, error) => console.log(status, error.name, error.code, error.message);
m.tooLarge();
console.log(m.script("function f() { return new Error('q').stack.split('\\n').slice(1, 3); } f()"));
console.log([undefined, null, 1, {}].map(m.tags).join(' '));

process.on('warning', (w) => console.log(w.name, w.code, w.message));
m.callLater(() => { throw new Error('later'); });
