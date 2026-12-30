// The `on..` attributes: the wrapper that events.getEventListeners shows, its place in the list, values that are no
// functions, and the members that the setter calls.
'use strict';
const { getEventListeners } = require('events');
const show = (label, f) => {
  try {
    print(label, String(f()));
  } catch (e) {
    print(label, 'throws', e?.name, e?.code, e?.message);
  }
};
const log = [];
const flush = (label) => print(label, log.splice(0).join(' '));
const { get, set } = Object.getOwnPropertyDescriptor(AbortSignal.prototype, 'onabort');
for (const f of [get, set])
  print(f.name, f.length, Reflect.ownKeys(f).map(String).join(), typeof f.prototype, Object.getOwnPropertyDescriptor(f, 'prototype').writable);
const { signal } = new AbortController();
print(signal.onabort);
for (const v of [undefined, null, 1, {}, 'x']) {
  signal.onabort = v;
  print(typeof v, String(signal.onabort), getEventListeners(signal, 'abort').length);
}
const one = () => { log.push('one'); }, two = function() { log.push(`two ${this === signal}`); return 7; };
signal.onabort = one;
signal.addEventListener('abort', () => { log.push('listener'); });
signal.onabort = two;
print(signal.onabort === two, getEventListeners(signal, 'abort').length);
const wrapper = getEventListeners(signal, 'abort')[0];
print(wrapper.name, wrapper.length, Reflect.ownKeys(wrapper).map(String).join(), wrapper.handler === two, typeof wrapper.prototype);
print(JSON.stringify(Object.getOwnPropertyDescriptor(wrapper, 'handler')));
print(wrapper.call(signal), String(new wrapper() instanceof wrapper));
wrapper.handler = 5;
print(String(wrapper()), signal.onabort);
wrapper.handler = two;
flush('wrapper');
signal.removeEventListener('abort', wrapper);
print(getEventListeners(signal, 'abort').length, signal.onabort === two);
signal.onabort = one;
print(getEventListeners(signal, 'abort').length, getEventListeners(signal, 'abort')[1] === wrapper);

for (const v of [undefined, null, 1, {}, () => {}, new EventTarget(), Object.create(signal), new Proxy(signal, {})]) {
  show('get', () => get.call(v));
  show('set', () => set.call(v, one));
}

// addEventListener by its public name, and the hooks.
const other = new AbortController().signal;
other.addEventListener = function(...a) { log.push(`add ${a.length} ${a[0]} ${a[1].name}`); return EventTarget.prototype.addEventListener.apply(this, a); };
const symbol = (name) => Object.getOwnPropertySymbols(EventTarget.prototype).find((s) => EventTarget.prototype[s].name === name);
const added = symbol('[kNewListener]'), removed = symbol('[kRemoveListener]');
other[added] = function(...a) { log.push(`added ${a.length} ${a[0]} ${typeof a[2]} ${a.slice(3)}`); };
other[removed] = function(...a) { log.push(`removed ${a.length} ${a[0]} ${typeof a[2]} ${a[3]}`); };
other.onabort = one;
other.onabort = two;
other.onabort = null;
other.onabort = null;
other.onabort = one;
flush('hooks');
show('new get', () => new get());

// One hook of one prototype is replaced, for each change of the handler.
for (const where of [AbortSignal.prototype, EventTarget.prototype]) {
  for (const hook of [added, removed]) {
    const { signal } = new AbortController();
    signal.onabort = null;
    const old = Object.getOwnPropertyDescriptor(where, hook);
    Object.defineProperty(where, hook, { ...old, value(size, type, listener) { log.push(`${size} ${type} ${listener.name}`); return old.value.apply(this, arguments); } });
    for (const v of [one, two, null, null, one]) {
      signal.onabort = v;
      log.push('|');
    }
    Object.defineProperty(where, hook, old);
    signal.onabort = two;
    flush(where === EventTarget.prototype ? 'above' : 'signal');
  }
}
