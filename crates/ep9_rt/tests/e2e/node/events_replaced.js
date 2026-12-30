// What a program that replaced the members of the builtins sees of node:events (src/node/events/): each line is one
// operation and the calls of replaced members that it makes. node reaches its own copies of most of them.
'use strict';

const events = require('events');
const { EventEmitter } = events;
const nothing = () => {};

const owners = {
  'Array': [Array, ['from', 'isArray', 'of']],
  'Array.prototype': [Array.prototype, ['push', 'pop', 'shift', 'unshift', 'splice', 'slice', 'indexOf', 'lastIndexOf',
                                        'concat', 'forEach', 'map', 'includes', 'join', 'reverse', Symbol.iterator]],
  'Function.prototype': [Function.prototype, ['call', 'apply', 'bind']],
  'Map.prototype': [Map.prototype, ['get', 'set', 'has', 'delete', 'clear', 'forEach', 'keys', 'values']],
  'Number': [Number, ['isNaN', 'isInteger', 'isSafeInteger']],
  'Object': [Object, ['assign', 'create', 'defineProperty', 'defineProperties', 'keys', 'setPrototypeOf',
                      'getPrototypeOf', 'getOwnPropertyDescriptor', 'freeze']],
  'Promise': [Promise, ['resolve', 'reject', 'withResolvers']],
  'Promise.prototype': [Promise.prototype, ['then', 'catch', 'finally']],
  'Reflect': [Reflect, ['apply', 'ownKeys', 'construct', 'has', 'get']],
  'Set.prototype': [Set.prototype, ['add', 'has', 'delete']],
  'String.prototype': [String.prototype, ['startsWith', 'includes', 'slice', 'replace']],
  'WeakMap.prototype': [WeakMap.prototype, ['get', 'set', 'has']],
};
const calls = [];
const { apply, ownKeys } = Reflect;
const { defineProperty, getOwnPropertyDescriptor, getPrototypeOf } = Object;
const olds = [];
const push = (list, v) => { list[list.length] = v; };

function replace() {
  for (const name in owners) {
    const o = owners[name][0];
    const keys = owners[name][1];
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i];
      const d = getOwnPropertyDescriptor(o, key);
      const old = d.value;
      push(olds, [o, key, d]);
      const text = `${name}.${typeof key === 'symbol' ? 'iterator' : key}`;
      defineProperty(o, key, { ...d, value: function(...args) { push(calls, text); return apply(old, this, args); } });
    }
  }
}
function restore() {
  for (let i = 0; i < olds.length; i++) defineProperty(olds[i][0], olds[i][1], olds[i][2]);
  olds.length = 0;
}

// `make` runs before the members are replaced.
function calledBy(name, make, f) {
  const x = make();
  calls.length = 0;
  let r;
  replace();
  try {
    r = f(x);
  } catch (e) {
    r = `${e.name} ${e.code}`;
  } finally {
    restore();
  }
  console.log(`${name}: ${calls.join(' ')} -> ${typeof r === 'object' && r !== null ? getPrototypeOf(r)?.constructor?.name : typeof r === 'function' ? 'function' : r}`);
  return r;
}

const bare = () => new EventEmitter();
const filled = (n) => () => {
  const e = bare();
  for (let i = 0; i < n; i++) e.on('a', nothing);
  return e;
};
calledBy('new', () => 0, () => new EventEmitter());
calledBy('new with options', () => 0, () => new EventEmitter({ captureRejections: true }));
calledBy('a subclass', () => class extends EventEmitter {}, (C) => new C());
for (const n of [0, 1, 2]) {
  calledBy(`on, ${n} before`, filled(n), (e) => e.on('a', nothing));
  calledBy(`prependListener, ${n} before`, filled(n), (e) => e.prependListener('a', nothing));
  calledBy(`once, ${n} before`, filled(n), (e) => e.once('a', nothing));
}
for (const n of [0, 1, 2, 3]) {
  calledBy(`emit, ${n} listeners`, filled(n), (e) => e.emit('a', 1, 2));
  calledBy(`off, ${n} listeners`, filled(n), (e) => e.off('a', nothing));
  calledBy(`listeners, ${n}`, filled(n), (e) => e.listeners('a').length);
  calledBy(`rawListeners, ${n}`, filled(n), (e) => e.rawListeners('a').length);
  calledBy(`listenerCount, ${n}`, filled(n), (e) => e.listenerCount('a'));
  calledBy(`eventNames, ${n}`, filled(n), (e) => e.eventNames().length);
  calledBy(`removeAllListeners, ${n}`, filled(n), (e) => e.removeAllListeners());
  calledBy(`static listenerCount, ${n}`, filled(n), (e) => events.listenerCount(e, 'a'));
  calledBy(`getEventListeners, ${n}`, filled(n), (e) => events.getEventListeners(e, 'a').length);
}
const middle = () => {
  const e = filled(2)();
  const f = () => 1;
  e.on('a', f);
  e.on('a', nothing);
  return [e, f];
};
calledBy('off in the middle', middle, ([e, f]) => e.off('a', f));
calledBy('emit of once', () => { const e = bare(); e.once('a', nothing); return e; }, (e) => e.emit('a', 1));
calledBy('on in an emit', filled(2), (e) => { e.prependOnceListener('a', () => e.on('a', nothing)); return e.emit('a'); });
calledBy('newListener', () => { const e = bare(); e.on('newListener', nothing); return e; }, (e) => e.on('a', nothing));
calledBy('removeListener', () => { const e = filled(2)(); e.on('removeListener', nothing); return e; },
         (e) => e.removeAllListeners('a'));
calledBy('removeListener, all', () => { const e = filled(2)(); e.on('removeListener', nothing); return e; },
         (e) => e.removeAllListeners());
calledBy('emit an Error', () => [bare(), new Error('x')], ([e, x]) => e.emit('error', x));
calledBy('a rejection', () => {
  const e = new EventEmitter({ captureRejections: true });
  e.on('error', nothing);
  e.on('a', async () => { throw new Error('x'); });
  return e;
}, (e) => e.emit('a'));
calledBy('setMaxListeners', bare, (e) => e.setMaxListeners(5));
calledBy('getMaxListeners', bare, (e) => e.getMaxListeners());

const target = () => {
  const t = new EventTarget();
  t.addEventListener('a', nothing);
  t.addEventListener('a', () => 1);
  t.addEventListener('b', nothing, { once: true });
  return t;
};
calledBy('getEventListeners of a target', target, (t) => events.getEventListeners(t, 'a').length);
calledBy('getEventListeners of a target, none', target, (t) => events.getEventListeners(t, 'c').length);
calledBy('getMaxListeners of a target', target, (t) => events.getMaxListeners(t));

// ---- setters and read-only properties above ----------------------------------------------------------------
function above(o, key, d, f) {
  defineProperty(o, key, { configurable: true, ...d });
  let r;
  try {
    r = f();
  } catch (e) {
    // (the message has the text of the function)
    r = `${e.name} ${e.message.split("'")[1]}`;
  }
  delete o[key];
  return r;
}
const places = { 'Object.prototype': Object.prototype, 'Function.prototype': Function.prototype };
for (const place in places) {
  const o = places[place];
  for (const key of ['listener', 'prototype', 'name', 'context', 'warned']) {
    if (Object.hasOwn(o, key)) continue;
    const log = [];
    const run = () => {
      const e = bare();
      for (let i = 0; i < 2; i++) {
        e.once('a', nothing);
        const w = e.rawListeners('a')[0];
        push(log, ownKeys(w).join());
        push(log, e.off('a', nothing).listenerCount('a'));
      }
      e.once('a', nothing);
      push(log, e.emit('a'));
      try {
        e.emit('error', 5);
      } catch (x) {
        push(log, Object.hasOwn(x, 'context'));
      }
      return 'end';
    };
    let r = above(o, key, { get() { return undefined; }, set(v) { push(log, `set ${typeof v}`); } }, run);
    console.log(`a setter ${place}.${key}: ${r} ${log.join(' ')}`);
    log.length = 0;
    r = above(o, key, { value: undefined, writable: false }, run);
    console.log(`read-only ${place}.${key}: ${r} ${log.join(' ')}`);
    log.length = 0;
    r = above(o, key, { value: 1, writable: true }, run);
    console.log(`a value ${place}.${key}: ${r} ${log.join(' ')}`);
  }
}
{
  const e = bare();
  e.once('a', nothing);
  console.log(`none above: ${ownKeys(e.rawListeners('a')[0]).join()}`);
}
