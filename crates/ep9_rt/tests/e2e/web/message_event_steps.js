// Twin test for MessageEvent (lane sr-workers): WebIDL conversion order, USVString lone surrogates,
// sequence<MessagePort> iterators, Object.isFrozen/Object.freeze replacement, brand checks,
// prototype mutation + structuredClone refusal, subclasses, slow path, initMessageEvent, vm context.
const vm = require('node:vm');

// 0. Lazy MessageEvent creation must not read Object.isFrozen / Object.freeze eagerly.
{
  const origIsFrozenDesc = Object.getOwnPropertyDescriptor(Object, 'isFrozen');
  let readFrozen = 0;
  Object.defineProperty(Object, 'isFrozen', {
    get() { readFrozen++; throw new Error('eager isFrozen'); },
    configurable: true,
  });
  try {
    const ev = new MessageEvent('lazy', { data: 1 });
    print('lazy no isFrozen:', ev.data, readFrozen);
  } finally {
    Object.defineProperty(Object, 'isFrozen', origIsFrozenDesc);
  }
}

// 1. Proxy eventInitDict exact alphabetical read order.
{
  const seen = [];
  const init = new Proxy({}, {
    get(t, p, r) { seen.push(String(p)); return Reflect.get(t, p, r); },
  });
  new MessageEvent('ping', init);
  print('proxy order:', seen.join(','));
}

// 2. USVString lone surrogate replacement in origin.
{
  const samples = [
    '\uD800',
    '\uDFFF',
    'a\uD800b',
    'a\uDFFFb',
    '\uD83D\uDE00',
    '\uDFFF\uD800',
  ];
  for (const s of samples) {
    const ev = new MessageEvent('x', { origin: s });
    print('usv', [...ev.origin].map((c) => c.codePointAt(0).toString(16)).join(','));
  }
}

// 3. sequence<MessagePort> custom iterables and error cases.
{
  const ch = new MessageChannel();
  const iterObj = {
    *[Symbol.iterator]() {
      yield ch.port1;
      yield ch.port2;
    },
  };
  const ev = new MessageEvent('m', { ports: iterObj, source: ch.port1 });
  print('iter ports', ev.ports.length, ev.ports[0] === ch.port1, ev.ports[1] === ch.port2, ev.source === ch.port1);

  // Iterator whose `.next` getter switches between validation and the first iteration.
  let nextReads = 0;
  const switchIter = {
    get next() {
      nextReads++;
      if (nextReads === 1) return () => ({ done: false, value: ch.port1 });
      return () => ({ done: true, value: undefined });
    },
  };
  const evSwitch = new MessageEvent('m', { ports: { [Symbol.iterator]() { return switchIter; } } });
  print('switch iter', evSwitch.ports.length, nextReads);

  for (const [label, init] of [
    ['non-iterable', { ports: {} }],
    ['throwing iter', { ports: { [Symbol.iterator]() { throw new RangeError('iter boom'); } } }],
    ['bad iter result', { ports: { [Symbol.iterator]() { return { next() { return 5; } }; } } }],
    ['non-port elem', { ports: { *[Symbol.iterator]() { yield ch.port1; yield 'bad'; } } }],
    ['sym type', null],
  ]) {
    try {
      if (label === 'sym type') new MessageEvent(Symbol('t'));
      else new MessageEvent('m', init);
      print(label, 'no throw');
    } catch (e) {
      print(label, e.name, e.message);
    }
  }
  ch.port1.close();
  ch.port2.close();
}

// 4. Replaced Object.isFrozen / Object.freeze respected by `ports` getter.
{
  const ev = new MessageEvent('m');
  const origIsFrozen = Object.isFrozen;
  const origFreeze = Object.freeze;
  const calls = [];
  Object.isFrozen = (o) => { calls.push('isFrozen'); return origIsFrozen(o); };
  Object.freeze = (o) => { calls.push('freeze'); return origFreeze(o); };
  try {
    const p1 = ev.ports;
    const p2 = ev.ports;
    print('replaced freeze:', calls.join(','), p1 === p2, origIsFrozen(p1));
  } finally {
    Object.isFrozen = origIsFrozen;
    Object.freeze = origFreeze;
  }
}

// 5. Brand checks: Object.create(MessageEvent.prototype) vs prototype mutation + structuredClone.
{
  const fake = Object.create(MessageEvent.prototype);
  for (const prop of ['data', 'origin', 'lastEventId', 'source', 'ports']) {
    try {
      void fake[prop];
      print('fake no throw', prop);
    } catch (e) {
      print('fake', prop, e.name, e.code, e.message);
    }
  }
  // initMessageEvent passes brand check on Object.create(MessageEvent.prototype) because it doesn't read #eventInit.
  const made = fake.initMessageEvent('hi', false, true, 'payload', 'https://a', 'id1', null, []);
  print('fake init', made instanceof MessageEvent, made.type, made.data, made.origin, made.lastEventId, made.cancelable);

  // Moved prototype is STILL a MessageEvent (uncloneable via private #eventInit brand).
  const ev = new MessageEvent('m', { data: 1 });
  Object.setPrototypeOf(ev, null);
  try {
    structuredClone(ev);
    print('clone moved proto: no throw');
  } catch (e) {
    print('clone moved proto:', e.name, e.code);
  }
}

// 6. Subclass & slow-path construction (Object.prototype setter/getter on bubbles).
{
  class SubME extends MessageEvent {
    constructor(t, i) { super(t, i); this.extra = 9; }
  }
  const s1 = new SubME('a', { data: 'ok', bubbles: true });
  print('sub fast', s1 instanceof MessageEvent, s1 instanceof SubME, s1.data, s1.bubbles, s1.extra);

  // Getter-only property on Object.prototype makes undici's `dict[key] = value` throw TypeError.
  Object.defineProperty(Object.prototype, 'bubbles', {
    get() { return true; },
    configurable: true,
  });
  try {
    new SubME('b', { data: 'slow' });
    print('sub getter-only: no throw');
  } catch (e) {
    print('sub getter-only:', e.name);
  } finally {
    delete Object.prototype.bubbles;
  }

  // Setter on Object.prototype runs during dictionaryConverter assignment (slow path).
  const setCalls = [];
  Object.defineProperty(Object.prototype, 'bubbles', {
    get() { return false; },
    set(v) { setCalls.push(v); },
    configurable: true,
  });
  try {
    const s3 = new SubME('c', { data: 'setter', bubbles: true });
    print('sub setter:', setCalls.join(','), s3.type, s3.data, s3.bubbles, s3.extra);
  } finally {
    delete Object.prototype.bubbles;
  }
}

// 7. VM context.
{
  const r = vm.runInNewContext(
    'const m = new MessageEvent("vm", { data: { a: 7 }, origin: "o", ports: [] }); [m.type, m.data.a, m.origin, m.ports.length, m instanceof MessageEvent]',
    { MessageEvent },
  );
  print('vm', r.join(','));
}

// 8. Deferred dict write order: a getter installing a getter-only accessor on Object.prototype
//    for an earlier field does not fail (already written), while one for a later field does.
{
  try {
    const ev = new MessageEvent('late', {
      bubbles: true,
      get origin() {
        Object.defineProperty(Object.prototype, 'bubbles', {
          get() { return false; },
          configurable: true,
        });
        return 'ok';
      },
    });
    print('late earlier:', ev.bubbles, ev.origin);
  } finally {
    delete Object.prototype.bubbles;
  }

  try {
    new MessageEvent('later-fail', {
      bubbles: true,
      get origin() {
        Object.defineProperty(Object.prototype, 'source', {
          get() { return null; },
          configurable: true,
        });
        return 'ok';
      },
    });
    print('late later: no throw');
  } catch (e) {
    print('late later:', e.name);
  } finally {
    delete Object.prototype.source;
  }
}

// 9. Non-extensible superclass fallback WeakMap: brand survives getters and structuredClone refusal
//    even when markAsUncloneable was never called, and second init on same object throws without overwriting.
{
  const origProto = Object.getPrototypeOf(MessageEvent);
  const shared = Object.preventExtensions(Object.create(MessageEvent.prototype));
  const NonExtSuper = function NonExtSuper() { return shared; };
  Object.setPrototypeOf(MessageEvent, NonExtSuper);
  try {
    const ev = new MessageEvent('x', { data: 42 });
    print('non-ext data:', ev.data, Object.isExtensible(ev));
    try {
      new MessageEvent('y', { data: 99 });
      print('non-ext twice: no throw');
    } catch (e) {
      print('non-ext twice:', e.name, ev.data);
    }
    try {
      structuredClone(ev);
      print('non-ext clone: no throw');
    } catch (e) {
      print('non-ext clone:', e.name, e.code);
    }
  } finally {
    Object.setPrototypeOf(MessageEvent, origProto);
  }
}

// 10. Proxy new.target whose .prototype getter returns a Proxy once and throws on a second read.
{
  let reads = 0;
  function Target() {}
  const P = new Proxy(Target, {
    get(t, k, r) {
      if (k === 'prototype') {
        reads++;
        if (reads === 1) return new Proxy(MessageEvent.prototype, {});
        throw new Error('2nd prototype read');
      }
      return Reflect.get(t, k, r);
    },
  });
  const ev = Reflect.construct(MessageEvent, ['once'], P);
  print('proxy newTarget:', ev.type, reads);
}

// 11. Omitted / undefined eventInitDict reads inherited init fields, while null does not.
{
  Object.defineProperty(Object.prototype, 'bubbles', {
    value: true,
    writable: true,
    configurable: true,
  });
  try {
    print(
      'omitted/undef/null bubbles:',
      new MessageEvent('a').bubbles,
      new MessageEvent('b', undefined).bubbles,
      new MessageEvent('c', null).bubbles,
    );
  } finally {
    delete Object.prototype.bubbles;
  }
}

// 12. MessageEvent.ports re-reads `#eventInit.ports` before Object.freeze when Object.isFrozen mutates it.
{
  const a1 = [];
  const a2 = [];
  let current = a1;
  Object.defineProperty(Object.prototype, 'ports', {
    get() { return current; },
    set() {},
    configurable: true,
  });
  const origIsFrozen = Object.isFrozen;
  const origFreeze = Object.freeze;
  try {
    const ev = new MessageEvent('re-read-ports');
    Object.isFrozen = () => { current = a2; return false; };
    const got = ev.ports;
    print('ports reread:', got === a2, origIsFrozen(a1), origIsFrozen(a2));
  } finally {
    Object.isFrozen = origIsFrozen;
    Object.freeze = origFreeze;
    delete Object.prototype.ports;
  }
}

// 13. Replaced String.prototype.toWellFormed runs for both omitted and given origin,
//     and side effects installing Object.prototype.source are seen for omitted init (not null).
{
  const orig = String.prototype.toWellFormed;
  const ch = new MessageChannel();
  const seen = [];
  String.prototype.toWellFormed = function toWellFormed() {
    seen.push(String(this));
    if (seen.length === 1) {
      Object.defineProperty(Object.prototype, 'source', {
        value: ch.port1,
        configurable: true,
        writable: true,
      });
    }
    return 'TWF:' + this;
  };
  try {
    const e1 = new MessageEvent('a');
    delete Object.prototype.source;
    const e2 = new MessageEvent('b', null);
    const e3 = new MessageEvent('c', { origin: 'hi' });
    print('toWellFormed:', e1.origin, e1.source === ch.port1, e2.origin, e2.source === null, e3.origin, seen.join('|'));
  } finally {
    delete Object.prototype.source;
    String.prototype.toWellFormed = orig;
    ch.port1.close();
    ch.port2.close();
  }
}

// 14. Replaced Array.prototype[Symbol.iterator] runs on omitted ports (intercepting empty arrays).
{
  const orig = Array.prototype[Symbol.iterator];
  const ch = new MessageChannel();
  let iterCalls = 0;
  Array.prototype[Symbol.iterator] = function* () {
    if (this.length === 0) {
      iterCalls++;
      yield ch.port1;
    } else {
      yield* orig.call(this);
    }
  };
  try {
    const e = new MessageEvent('omitted-ports');
    print('omitted ports iter:', iterCalls, e.ports.length, e.ports[0] === ch.port1);
  } finally {
    Array.prototype[Symbol.iterator] = orig;
    ch.port1.close();
    ch.port2.close();
  }
}

// 15. MessageEvent.prototype.ports resolves globalThis.Object.isFrozen before #eventInit read.
{
  const origObj = globalThis.Object;
  const log = [];
  const fake = Object.create(MessageEvent.prototype);
  globalThis.Object = new Proxy(origObj, {
    get(t, p, r) {
      log.push(String(p));
      return Reflect.get(t, p, r);
    },
  });
  try {
    try { void fake.ports; } catch (e) { log.push(e.name); }
    const ev = new MessageEvent('gobj');
    void ev.ports;
    print('global Object order:', log.join(','));
  } finally {
    globalThis.Object = origObj;
  }
}

// 16. Fast MessagePort delivery observes inherited Object.prototype.origin (async, last).
{
  const ch = new MessageChannel();
  Object.defineProperty(Object.prototype, 'origin', {
    value: 'INHERITED',
    configurable: true,
    writable: true,
  });
  ch.port2.onmessage = (ev) => {
    print('port inherited origin:', ev.origin);
    delete Object.prototype.origin;
    ch.port1.close();
    ch.port2.close();
  };
  ch.port1.postMessage('hi');
}
