// The call of a listener (src/node/events/): `emit` reads `handler.apply` for one listener and not for a list, the
// function that `once` adds is a `function` with a `prototype`, and the largest count can be any value.
'use strict';

const EventEmitter = require('events');
const nothing = () => 0;

function say(name, f) {
  let r;
  try {
    r = f();
  } catch (e) {
    r = `${e.name} ${e.message.split('\n')[0]}`;
  }
  console.log(`${name}: ${r}`);
}

function emitter(f, count = 1) {
  const e = new EventEmitter();
  for (let i = 0; i < count; i++) e.on('a', f);
  return e;
}

// ---- apply -----------------------------------------------------------------------------------------------
say('an apply of its own', () => {
  const f = () => 'plain';
  const e = emitter(f);
  const log = [];
  f.apply = (that, args) => log.push(that === e, Array.isArray(args), args.join());
  return `${e.emit('a', 1, 2)} ${log}`;
});
say('in a list', () => {
  const log = [];
  const f = () => log.push('ran');
  f.apply = () => log.push('apply');
  return `${emitter(f, 2).emit('a', 1)} ${log}`;
});
for (const [name, change] of [
  ['undefined', (f) => { f.apply = undefined; }],
  ['a number', (f) => { f.apply = 1; }],
  ['no prototype', (f) => { Object.setPrototypeOf(f, null); }],
  ['another one with the same steps', (f) => { f.apply = function(a, b) { return Reflect.apply(this, a, b); }; }],
]) {
  say(`apply: ${name}`, () => {
    let ran = 0;
    const f = () => { ran++; };
    change(f);
    let r;
    try {
      r = emitter(f).emit('a');
    } catch (e) {
      r = `${e.name} ${e.message}`;
    }
    return `${r} ${ran}`;
  });
}
say('a getter', () => {
  const log = [];
  const f = (x) => log.push(x);
  Object.defineProperty(f, 'apply', { get() { log.push('get'); return Function.prototype.apply; } });
  return `${emitter(f).emit('a', 5)} ${log}`;
});
say('a proxy', () => {
  const log = [];
  const p = new Proxy(() => 1, {
    get(o, k) { log.push(`get ${String(k)}`); return o[k]; },
    apply(o, that, args) { log.push(`apply ${args.length}`); return 2; },
  });
  const e = emitter(p);
  e.emit('a', 1);
  e.off('a', p);
  return log;
});
say('of Function.prototype', () => {
  const old = Function.prototype.apply;
  let n = 0;
  Function.prototype.apply = function(a, b) { n++; return Reflect.apply(this, a, b); };
  try {
    const e = emitter(nothing);
    e.once('a', nothing);
    e.once('b', nothing);
    e.emit('a', 1);
    e.emit('b');
    e.emit('a');
  } finally {
    Function.prototype.apply = old;
  }
  return n;
});
say('a throw of apply', () => {
  const f = () => 1;
  f.apply = () => { throw new Error('from apply'); };
  return emitter(f).emit('a');
});
say('a result of apply', () => {
  const log = [];
  const f = () => 1;
  f.apply = () => ({ get then() { log.push('then'); return undefined; } });
  const e = new EventEmitter({ captureRejections: true });
  e.on('a', f);
  return `${e.emit('a')} ${log}`;
});
say('other kinds of functions', () => {
  const log = [];
  const e = emitter(log.push.bind(log, 'bound'));
  e.emit('a', 7);
  const far = require('vm').runInNewContext('(function (x) { return [x, this].length; })');
  const other = emitter(far).emit('a', 1);
  const later = emitter(async (x) => { log.push(x); }).emit('a', 8);
  return `${log} ${other} ${later}`;
});
say('a class', () => emitter(class C {}).emit('a'));

// ---- the function that once adds ---------------------------------------------------------------------------
const wrapperOf = (e) => e.rawListeners('a')[0];
say('its members', () => {
  const e = new EventEmitter();
  e.once('a', nothing);
  const w = wrapperOf(e);
  return Reflect.ownKeys(w).map((k) => {
    const d = Object.getOwnPropertyDescriptor(w, k);
    return `${k}=${typeof d.value}${d.writable ? 'w' : ''}${d.enumerable ? 'e' : ''}${d.configurable ? 'c' : ''}`;
  }).join(' ');
});
say('its prototype', () => {
  const e = new EventEmitter();
  e.once('a', nothing);
  e.once('a', nothing);
  const [v, w] = e.rawListeners('a');
  const d = Object.getOwnPropertyDescriptor(w.prototype, 'constructor');
  return [d.value === w, d.enumerable, Reflect.ownKeys(w.prototype), v.prototype !== w.prototype,
          Object.getPrototypeOf(w.prototype) === Object.prototype, Object.getPrototypeOf(w) === Function.prototype];
});
say('new', () => {
  const e = new EventEmitter();
  let that;
  e.once('a', function(x) { that = this; return { x }; });
  const w = wrapperOf(e);
  const r = new w(5);
  const second = new w();
  return [r.x, that === e, e.listenerCount('a'), second instanceof w, w()];
});
say('new with another target', () => {
  const e = new EventEmitter();
  class Other {}
  e.once('a', () => 1);
  return Reflect.construct(wrapperOf(e), [], Other) instanceof Other;
});
say('a changed one', () => {
  const e = new EventEmitter();
  const log = [];
  e.once('a', () => log.push('first'));
  const w = wrapperOf(e);
  w.listener = () => log.push('other');
  delete w.name;
  w.prototype = null;
  w.more = 1;
  e.emit('a');
  e.once('a', () => log.push('second'));
  const next = wrapperOf(e);
  return `${log} ${Reflect.ownKeys(w)} ${Reflect.ownKeys(next)} ${next.name}`;
});

// ---- the largest count -------------------------------------------------------------------------------------
const warned = [];
process.emitWarning = (w) => warned.push(w.count);
for (const max of [1, 2, 0, -1, NaN, 1n, 2n, 0n, -1n, 1n << 200n, -(1n << 200n), '1', '2', 'x', null, true, [1],
                   { valueOf: () => 1 }, Infinity, 1.5]) {
  const text = typeof max === 'bigint' ? `${max}`.slice(0, 5) + 'n' : JSON.stringify(max) ?? String(max);
  say(`max ${text}`, () => {
    warned.length = 0;
    const e = new EventEmitter();
    e._maxListeners = max;
    for (let i = 0; i < 3; i++) e.on('a', nothing);
    return `${e.listenerCount('a')} ${warned}`;
  });
}
say('max is a symbol', () => {
  const e = emitter(nothing);
  e._maxListeners = Symbol('s');
  return e.on('a', nothing);
});

// The counter of the events, which a program can write too.
for (const n of [1n, 9n, 0n, -1n, (1n << 127n) - 1n, 1n << 127n, 10n ** 40n - 1n, 10n ** 40n, -(10n ** 40n), 1.5, '7',
                 undefined, 2147483647]) {
  const text = typeof n === 'bigint' ? `${n}n` : JSON.stringify(n);
  say(`count ${text}`, () => {
    const e = new EventEmitter();
    e._eventsCount = n;
    e.on('a', nothing);
    const more = e._eventsCount;
    e.on('b', nothing);
    e._events.removeListener = undefined;
    e.removeAllListeners('a');
    return `${typeof more} ${more} ${e._eventsCount}`;
  });
}

// ---- members of a list that a program replaced ---------------------------------------------------------------
say('push', () => {
  const e = emitter(nothing, 2);
  const log = [];
  e._events.a.push = (f) => log.push(f === nothing);
  e.on('a', nothing);
  return `${log} ${e._events.a.length}`;
});
say('a list that is a number', () => {
  const e = new EventEmitter();
  e._events.a = 5;
  return e.emit('a');
});
say('a listener with a getter', () => {
  let n = 0;
  const f = () => 0;
  Object.defineProperty(f, 'listener', { get() { n++; return undefined; } });
  const e = emitter(f);
  e.off('a', () => 1);
  e.listeners('a');
  e.off('a', f);
  return n;
});
say('no fields', () => {
  const o = Object.create(Object.create(EventEmitter.prototype));
  const count = EventEmitter.prototype.listenerCount;
  return [o.listenerCount('a'), o.listenerCount('a', nothing), count.call({}, 'a'), count.call({ _events: 0 }, 'a'),
          Reflect.ownKeys(o).length];
});
