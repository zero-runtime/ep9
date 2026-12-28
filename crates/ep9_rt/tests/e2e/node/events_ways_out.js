// The ways out of the short paths of an EventEmitter (src/node/events/): an object with other fields, a changed
// prototype, a replaced member, an accessor or a proxy takes the steps of node's JS code. Each block says what
// node says.
'use strict';

const EventEmitter = require('events');
const P = EventEmitter.prototype;
const symbolOf = (o, text) => Object.getOwnPropertySymbols(o).find((s) => s.description === text);
const kCapture = symbolOf(P, 'kCapture');
const kShapeMode = symbolOf(new EventEmitter(), 'shapeMode');
const nothing = () => 0;

function say(name, f) {
  let r;
  try {
    r = f();
  } catch (e) {
    r = `${e.name} ${e.code ?? ''} ${e.message.split('\n')[0]}`;
  }
  console.log(`${name}: ${r}`);
}

// The own properties in order, with their attributes.
function show(e) {
  return Reflect.ownKeys(e).map((k) => {
    const d = Object.getOwnPropertyDescriptor(e, k);
    let v = 'accessor';
    if ('value' in d) {
      v = typeof d.value;
      if (v === 'object' && d.value !== null) v = Object.getPrototypeOf(d.value) === null ? 'bare' : 'object';
      else if (v !== 'function') v = String(d.value);
    }
    return `${String(k)}=${v}${d.writable ? 'w' : ''}${d.enumerable ? 'e' : ''}${d.configurable ? 'c' : ''}`;
  }).join(' ');
}

// The last of a few runs: the later ones find the caches full.
function again(f, n = 5) {
  let r;
  for (let i = 0; i < n; i++) r = f(i);
  return r;
}

// Defines `o[k]` while `f` runs.
function during(o, k, d, f) {
  const old = Object.getOwnPropertyDescriptor(o, k);
  Object.defineProperty(o, k, { configurable: true, ...d });
  f();
  if (old) Object.defineProperty(o, k, old);
  else delete o[k];
}
const data = (value, writable = true) => ({ value, writable, enumerable: true });

class S extends EventEmitter {
  constructor() {
    super();
    this.a = 1;
  }
}
function F() {
  this.b = 2;
  EventEmitter.call(this);
}
Object.setPrototypeOf(F.prototype, P);

say('plain', () => again(() => show(new EventEmitter())));
say('subclass', () => again(() => show(new S())));
say('function form', () => again(() => show(new F())));

// The receivers of `init`.
say('called twice', () => again(() => {
  const e = new EventEmitter();
  e.on('x', nothing);
  const events = e._events;
  EventEmitter.call(e);
  return show(e) + (e._events === events);
}));
say('null', () => EventEmitter.call(null));
say('a number', () => EventEmitter.call(5));
say('a frozen object', () => again(() => {
  try {
    EventEmitter.call(Object.freeze({}));
  } catch (e) {
    return e.message;
  }
}));
for (const [name, make] of Object.entries({
  'a function': () => nothing.bind(null),
  'an array': () => [1],
  'an object with an element': () => ({ 0: 1 }),
  'no prototype': () => Object.create(null),
  'fields before': () => {
    const o = Object.create(P);
    o._events = { a: undefined };
    o.z = 1;
    return o;
  },
})) {
  say(name, () => again(() => {
    const o = make();
    EventEmitter.call(o);
    P.on.call(o, 'x', nothing);
    return show(o);
  }));
}
{
  const log = [];
  EventEmitter.call(new Proxy({}, {
    get(o, k) {
      log.push(`get ${String(k)}`);
      return o[k];
    },
    set(o, k, v) {
      log.push(`set ${String(k)}`);
      o[k] = v;
      return true;
    },
    getPrototypeOf(o) {
      log.push('proto');
      return Object.getPrototypeOf(o);
    },
  }));
  console.log('a proxy:', log.join(', '));
}

// The prototypes.
{
  const log = [];
  during(P, '_maxListeners', {
    get() {
      log.push(`get ${this._events !== undefined}`);
      return 0;
    },
    set(v) {
      log.push(`set ${v}`);
    },
  }, () => {
    say('an accessor above', () => again(() => show(new EventEmitter()), 3));
    say('an accessor above a subclass', () => show(new S()));
  });
  console.log(log.join(', '));
}
during(P, '_maxListeners', data(5), () => {
  say('5 above', () => again(() => show(new EventEmitter()) + new EventEmitter().getMaxListeners()));
});
say('back', () => again(() => show(new EventEmitter())));
during(P, '_eventsCount', data(0, false), () => say('read-only above', () => new EventEmitter()));
say('back', () => again(() => show(new S())));
during(P, '_events', data({ q: 1 }), () => say('_events above', () => again(() => show(new EventEmitter()))));
during(P, '_events', data(NaN), () => say('NaN above', () => again(() => show(new EventEmitter()))));
during(Object.prototype, 'other', data(1), () => {
  say('another key above', () => again(() => show(new EventEmitter())));
});
{
  const log = [];
  during(Object.prototype, kShapeMode, { set: (v) => log.push(v) }, () => {
    say('a setter for the symbol', () => again(() => show(new EventEmitter())));
  });
  console.log(log.join());
}
say('a change between', () => again((i) => {
  if (i === 2) P.extra = 1;
  if (i === 3) delete P.extra;
  return show(new EventEmitter()) + show(new S());
}));
P[kCapture] = true;
say('capture above', () => again(() => show(new EventEmitter())));
P[kCapture] = false;
say('capture off', () => again(() => show(new EventEmitter())));
{
  function G() {
    EventEmitter.call(this);
  }
  Object.setPrototypeOf(G.prototype, P);
  say('a prototype that was set', () => again(() => show(new G()) + new G().getMaxListeners()));
  G.prototype._maxListeners = 7;
  say('then with a key', () => again(() => show(new G()) + new G().getMaxListeners()));
  delete G.prototype._maxListeners;
  Object.defineProperty(G.prototype, '_eventsCount', { value: 9, writable: false });
  say('then read-only', () => again(() => {
    try {
      return show(new G());
    } catch (e) {
      return e.message;
    }
  }));
}
say('a frozen prototype', () => {
  class T extends EventEmitter {}
  Object.freeze(T.prototype);
  return again(() => show(new T()));
});

// The class: `init` and `prototype` are members that a program can replace.
{
  const old = EventEmitter.init;
  EventEmitter.init = function(options) {
    this.mine = options;
  };
  say('init replaced', () => show(new EventEmitter(3)));
  EventEmitter.init.call = () => console.log('call of init');
  say('init with a call of its own', () => show(new EventEmitter(3)));
  EventEmitter.init = undefined;
  say('no init', () => new EventEmitter());
  EventEmitter.init = old;
  say('init back', () => again(() => show(new EventEmitter())));

  const other = Object.create(P);
  other[kCapture] = 'mine';
  during(EventEmitter, 'init', {
    get() {
      EventEmitter.prototype = other;
      return old;
    },
  }, () => {
    say('a getter init that changes the prototype', () => again(() => {
      const text = show(new EventEmitter());
      EventEmitter.prototype = P;
      return text;
    }, 3));
  });

  EventEmitter.prototype = { hello: 1 };
  say('prototype replaced', () => {
    const e = new EventEmitter();
    return show(e) + e.hello + e.on;
  });
  EventEmitter.prototype = 5;
  say('prototype a number', () => Object.getPrototypeOf(new EventEmitter()) === Object.prototype);
  EventEmitter.prototype = P;
}

// The fields of an emitter.
say('sealed', () => again(() => {
  const e = Object.seal(new EventEmitter());
  e.on('a', nothing);
  e.emit('a');
  e.removeAllListeners();
  return show(e);
}));
say('frozen', () => Object.freeze(new EventEmitter()).on('a', nothing));
say('frozen _events', () => {
  const e = new EventEmitter();
  Object.freeze(e._events);
  e.on('a', nothing);
});
say('fields in another order', () => {
  const e = new EventEmitter();
  delete e._events;
  e._events = { __proto__: null };
  let n = 0;
  e.on('a', () => n++);
  e.emit('a');
  e.off('a', e.listeners('a')[0]);
  return n + show(e);
});
for (const events of ['abc', null, undefined, 5]) {
  for (const f of [(e) => e.emit('length'), (e) => e.on('x', nothing)._eventsCount, (e) => e.eventNames().length]) {
    say(`_events ${events}`, () => {
      const e = new EventEmitter();
      e._events = events;
      return f(e);
    });
  }
}
say('_events an accessor', () => {
  const e = new EventEmitter();
  const events = { __proto__: null };
  const log = [];
  Object.defineProperty(e, '_events', {
    get() {
      log.push('get');
      return events;
    },
    set() {
      log.push('set');
    },
  });
  e.on('a', nothing);
  e.emit('a');
  e.off('a', nothing);
  return log.join();
});
for (const count of [0.5, '1', 1n, 2147483647, -0, NaN, null]) {
  say(`_eventsCount ${String(count)}`, () => {
    const e = new EventEmitter();
    e._eventsCount = count;
    e.on('a', nothing);
    const more = e._eventsCount;
    e.on('b', nothing);
    e.off('a', nothing);
    return `${typeof more} ${more} ${e._eventsCount}`;
  });
}
say('a listener deletes _events', () => {
  const e = new EventEmitter();
  const log = [];
  e.on('a', () => {
    delete e._events;
    log.push(1);
  });
  e.on('a', () => log.push(2));
  e.emit('a');
  return log.join() + e.emit('a');
});
say('a listener adds a field', () => {
  const e = new EventEmitter({ captureRejections: true });
  const log = [];
  e.on('a', () => {
    e.other = 1;
    return {
      get then() {
        log.push('then');
      },
    };
  });
  e.emit('a');
  return log.join() + show(e);
});

// The names.
say('names', () => {
  const e = new EventEmitter();
  for (const n of ['1', 5, 'x', '__proto__', 'constructor', Symbol('s'), null, undefined, 1.5, true]) e.on(n, nothing);
  return e.eventNames().map(String).join() + e._eventsCount;
});
say('an object as the name', () => {
  const e = new EventEmitter();
  let n = 0;
  const name = {
    toString() {
      n++;
      return 'k';
    },
  };
  e.on(name, nothing);
  e.on(name, nothing);
  e.emit(name);
  e.listenerCount(name);
  e.off(name, () => 1);
  return n + e.eventNames().join();
});
say('a name that throws', () => new EventEmitter().on({
  toString() {
    throw new RangeError('no');
  },
}, nothing));
say('17 names', () => {
  const e = new EventEmitter();
  for (let i = 0; i < 17; i++) e.on(`n${i}`, nothing);
  e.off('n3', nothing);
  return e.eventNames().join();
});
say('the names of a stream', () => {
  const x = { _events: { a: undefined, b: undefined } };
  Object.setPrototypeOf(x, P);
  EventEmitter.call(x);
  x.on('b', nothing);
  x.off('b', nothing);
  x.on('c', nothing);
  return show(x) + x.eventNames().join() + Object.keys(x._events).join();
});

// The wrapper of `once`.
say('the wrapper', () => {
  const e = new EventEmitter();
  e.once('a', nothing);
  const w = e.rawListeners('a')[0];
  const keys = Reflect.ownKeys(w).filter((k) => k !== 'prototype').join();
  return [w.name, w.length, w.listener === nothing, keys, w.call(null), w(), e.listenerCount('a')].join();
});
say('once in an emit', () => {
  const e = new EventEmitter();
  let n = 0;
  e.once('a', () => {
    n++;
    e.emit('a');
  });
  e.once('a', () => {
    n += 10;
  });
  e.emit('a');
  return n;
});
say('removeListener replaced', () => {
  const e = new EventEmitter();
  const log = [];
  e.removeListener = function(name, f) {
    log.push(name, typeof f.listener);
    return P.removeListener.call(this, name, f);
  };
  e.once('a', () => log.push('ran'));
  e.emit('a');
  return log.join() + e.listenerCount('a');
});
say('on replaced', () => {
  const e = new EventEmitter();
  const log = [];
  e.on = function(name, f) {
    log.push(name, f.name);
    return P.on.call(this, name, f);
  };
  e.once('a', () => log.push('ran'));
  e.emit('a');
  return log.join();
});

// The list of the listeners.
say('emit in an emit', () => {
  const e = new EventEmitter();
  const log = [];
  const g = () => log.push('g');
  e.on('a', () => {
    log.push('f');
    e.on('a', g);
    if (log.length < 4) e.emit('a');
  });
  e.on('a', () => log.push('h'));
  e.emit('a');
  return log.join('') + e.listenerCount('a');
});
say('a throw in a list', () => {
  const e = new EventEmitter();
  e.on('a', () => {
    throw new Error('x');
  });
  e.on('a', nothing);
  try {
    e.emit('a');
  } catch {
    // The count of the running emits goes down again.
  }
  const list = e._events.a;
  return Object.getOwnPropertySymbols(list).map((s) => String(s) + list[s]).join();
});
for (const [name, change] of Object.entries({
  'a hole': (list) => delete list[0],
  'too long': (list) => { list.length = 3; },
  'too short': (list) => { list.length = 0; },
  'not a function': (list) => { list[1] = 5; },
})) {
  say(`a list: ${name}`, () => {
    const e = new EventEmitter();
    e.on('a', nothing);
    e.on('a', nothing);
    change(e._events.a);
    return e.emit('a');
  });
}
say('a list that is an object', () => {
  const e = new EventEmitter();
  let n = 0;
  const f = () => n++;
  e._events.a = { length: 2.5, 0: f, 1: f, 2: f };
  e.emit('a');
  return n;
});

// `captureRejections: true`: the fields go in at once too, if no code can run.
{
  class Options { get captureRejections() { return true; } }
  const all = {
    'true': { captureRejections: true }, 'false': { captureRejections: false }, 'zero': { captureRejections: 0 },
    'one': { captureRejections: 1 }, 'text': { captureRejections: 'yes' }, 'null': { captureRejections: null },
    'above': Object.create({ captureRejections: true }), 'getter': new Options(), 'a number': 7, 'a function': nothing,
  };
  class T extends EventEmitter {
    constructor(o) {
      super(o);
      this.t = 1;
    }
  }
  function G(o) {
    this._events ??= { close: undefined };
    EventEmitter.call(this, o);
  }
  Object.setPrototypeOf(G.prototype, P);
  const forms = [(o) => new EventEmitter(o), (o) => new T(o), (o) => new G(o)];
  for (const [name, o] of Object.entries(all)) {
    for (const f of forms) say(`options, ${name}`, () => show(again(() => f(o))));
  }
  // An own field that the program made first, a setter, a default of the program.
  say('options, own capture', () => show(again(() => {
    const o = { [kCapture]: 5 };
    EventEmitter.call(o, all.true);
    return o;
  })));
  during(T.prototype, kCapture, { set(v) { this.seen = v; } }, () => {
    for (const name of ['true', 'false']) say(`options, a setter, ${name}`, () => show(again(() => new T(all[name]))));
  });
  EventEmitter.captureRejections = true;
  for (const name of ['true', 'false', 'null']) say(`options, all capture, ${name}`, () => show(again(() => new T(all[name]))));
  EventEmitter.captureRejections = false;
  say('options, no prototype', () => {
    EventEmitter.prototype = null;
    try {
      return show(again(() => new EventEmitter(all.true)));
    } finally {
      EventEmitter.prototype = P;
    }
  });
}

// The global object as an emitter.
say('the global object', () => {
  EventEmitter.call(globalThis);
  P.on.call(globalThis, 'g', nothing);
  const r = `${P.emit.call(globalThis, 'g')} ${globalThis._eventsCount}`;
  for (const k of Reflect.ownKeys(new EventEmitter())) delete globalThis[k];
  return r;
});
