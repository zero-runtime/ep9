// Twin test for DOMException (lane sr-workers): constructor option read order, new.target.prototype,
// function options, cause descriptor, invalid-this error shape, frozen/subclass/clone, vm context.
const vm = require('node:vm');

// 1. Proxy options read order: new.target.prototype, options.name, ToString(message),
//    ToString(name), 'cause' in options, options.cause.
{
  const log = [];
  const msg = { toString() { log.push('toString(message)'); return 'boom'; } };
  const nameVal = { toString() { log.push('toString(name)'); return 'AbortError'; } };
  const opts = new Proxy({ name: nameVal, cause: 'why' }, {
    get(t, p, r) { log.push('get:' + String(p)); return Reflect.get(t, p, r); },
    has(t, p) { log.push('has:' + String(p)); return Reflect.has(t, p); },
  });
  const Sub = new Proxy(function Sub() {}, {
    get(t, p, r) {
      if (p === 'prototype') {
        log.push('get:new.target.prototype');
        return DOMException.prototype;
      }
      return Reflect.get(t, p, r);
    },
  });
  const e = Reflect.construct(DOMException, [msg, opts], Sub);
  print('order:', log.join(','));
  print('order result:', e.name, e.message, e.code, e.cause);
}

// 2. Options forms: {}, { name: undefined }, { name: null }, function, primitive, cause absent vs undefined.
{
  const fn = () => {};
  const cases = [
    ['empty obj', new DOMException('m', {})],
    ['undef name', new DOMException('m', { name: undefined })],
    ['null name', new DOMException('m', { name: null })],
    ['fn opts', new DOMException('m', fn)],
    ['num opts', new DOMException('m', 42)],
    ['cause undef', new DOMException('m', { name: 'Error', cause: undefined })],
    ['no cause', new DOMException('m', { name: 'Error' })],
  ];
  for (const [label, e] of cases) {
    const hasCause = Object.prototype.hasOwnProperty.call(e, 'cause');
    const cd = Object.getOwnPropertyDescriptor(e, 'cause');
    print(label, e.name, e.code, hasCause, cd ? `${cd.writable}/${cd.enumerable}/${cd.configurable}` : 'none');
  }
}

// 3. new.target.prototype: null, custom object, non-object (throws).
{
  for (const proto of [null, { custom: 1 }, 42]) {
    function T() {}
    T.prototype = proto;
    try {
      const e = Reflect.construct(DOMException, ['m', 'AbortError'], T);
      print('nt', proto === null ? 'null' : 'obj', Object.getPrototypeOf(e) === proto, e instanceof DOMException);
      print('nt getters', DOMException.prototype.__lookupGetter__('name').call(e), DOMException.prototype.__lookupGetter__('code').call(e));
    } catch (err) {
      print('nt throw', err.name, err.message);
    }
  }
}

// 4. Invalid-this error exact shape & descriptors.
{
  for (const recv of [DOMException.prototype, {}, new Error('x'), Object.create(DOMException.prototype), null, 123]) {
    for (const prop of ['name', 'message', 'code']) {
      try {
        Object.getOwnPropertyDescriptor(DOMException.prototype, prop).get.call(recv);
        print('bad-this no throw', prop);
      } catch (e) {
        if (recv === DOMException.prototype && prop === 'name') {
          const md = Object.getOwnPropertyDescriptor(e, 'message');
          const cd = Object.getOwnPropertyDescriptor(e, 'code');
          const td = Object.getOwnPropertyDescriptor(e, 'toString');
          print('bad-this shape',
            Object.getPrototypeOf(e) === TypeError.prototype,
            e.name, e.code, e.message, String(e),
            `${md.writable}/${md.enumerable}/${md.configurable}`,
            `${cd.writable}/${cd.enumerable}/${cd.configurable}`,
            `${td.writable}/${td.enumerable}/${td.configurable}`,
            e.stack.split('\n')[0]);
        } else {
          print('bad-this', prop, e.name, e.code, e.message);
        }
      }
    }
  }
}

// 5. Frozen DOMException, subclass, clone round-trip, vm context.
{
  const f = Object.freeze(new DOMException('frozen', 'SyntaxError'));
  print('frozen', Object.isFrozen(f), f.name, f.message, f.code);
  const fc = structuredClone(f);
  print('frozen clone', fc instanceof DOMException, fc.name, fc.message, fc.code, Object.isFrozen(fc));

  class MyDom extends DOMException {
    get name() { return 'Override:' + super.name; }
  }
  const s = new MyDom('sub', 'AbortError');
  print('sub', s.name, s.message, s.code);
  const sc = structuredClone(s);
  print('sub clone', sc instanceof DOMException, sc instanceof MyDom, sc.name, sc.message, sc.code);

  const v = vm.runInNewContext(
    'const d = new DOMException("vm", { name: "TimeoutError", cause: { x: 1 } }); const c = structuredClone(d); [d.name, d.message, d.code, d.cause.x, c.name, c.message, c instanceof DOMException]',
    { DOMException, structuredClone },
  );
  print('vm', v.join(','));
}

// 6. Fresh constructible toString per ERR_INVALID_THIS error.
{
  const get = Object.getOwnPropertyDescriptor(DOMException.prototype, 'name').get;
  let e1, e2;
  try { get.call({}); } catch (e) { e1 = e; }
  try { get.call({}); } catch (e) { e2 = e; }
  const inst = new e1.toString();
  print('invalid-this toString:', e1.toString !== e2.toString, typeof inst, inst instanceof e1.toString);
}
