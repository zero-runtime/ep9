// stress-every: 13
'use strict';
// Twin test for util.inspect lone surrogates, cross-realm vm, colors/defaultOptions, inherits, _extend, toUSVString.
const util = require('node:util');
const vm = require('node:vm');
const { EventEmitter } = require('node:events');

function hexCodes(s) {
  const out = [];
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    out.push(c >= 0x20 && c < 0x7f ? s[i] : '\\u' + c.toString(16).padStart(4, '0'));
  }
  return out.join('');
}

// 1. Lone surrogates preserved in util.inspect and error messages (sr-errors follow-up).
{
  const customLone = { [util.inspect.custom]() { return 'X\ud800Y'; } };
  console.log('lone custom:', hexCodes(util.inspect(customLone)));

  const tagged = Object.create(null);
  Object.defineProperty(tagged, Symbol.toStringTag, { value: 'T\ud800' });
  console.log('lone tag:', hexCodes(util.inspect(tagged)));

  console.log('lone sym:', hexCodes(util.inspect(Symbol('S\ud800'))));

  const mixed = { a: '\uffffd800', b: customLone };
  console.log('lone mixed:', hexCodes(util.inspect(mixed)));

  const selfEsc = { [util.inspect.custom]() { return '\uffffd800\ud800'; } };
  console.log('lone self:', hexCodes(util.inspect(selfEsc)));

  const seenStyle = [];
  const styled = util.inspect(Symbol('K\ud800'), {
    stylize(t, kind) { seenStyle.push(hexCodes(t) + ':' + kind); return '[' + t + ']'; },
  });
  console.log('lone stylize:', hexCodes(styled), seenStyle.join(','));

  const sortedObj = { [Symbol('b\ud800')]: 1, [Symbol('a\ud800')]: 2 };
  console.log('lone sorted true:', hexCodes(util.inspect(sortedObj, { sorted: true })));
  console.log('lone sorted fn:', hexCodes(util.inspect(sortedObj, { sorted: (a, b) => (a < b ? 1 : a > b ? -1 : 0) })));

  const ee = new EventEmitter();
  try { ee.on('x', tagged); } catch (e) { console.log('emitter lone:', e.code, hexCodes(e.message)); }
}

// 2. util.inspect.defaultOptions & util.inspect.colors aliases.
{
  const origDepth = util.inspect.defaultOptions.depth;
  const desc = Object.getOwnPropertyDescriptor(util.inspect, 'defaultOptions');
  const ret = desc.set.call(util.inspect, { depth: 1 });
  console.log('defaultOptions set:', ret === util.inspect.defaultOptions, util.inspect.defaultOptions.depth);
  util.inspect.defaultOptions.depth = origDepth;
  try { util.inspect.defaultOptions = null; } catch (e) { console.log('defaultOptions null:', e.code); }
  try { util.inspect.defaultOptions = []; } catch (e) { console.log('defaultOptions arr:', e.code); }

  const origGray = util.inspect.colors.gray;
  util.inspect.colors.grey = [31, 39];
  console.log('colors alias set:', JSON.stringify(util.inspect.colors.gray), JSON.stringify(util.inspect.colors.blackBright));
  util.inspect.colors.gray = origGray;
}

// 3. Cross-realm vm: util.inspect crossStylize & util.types checks.
{
  const crossObj = vm.runInNewContext(`({
    [Symbol.for('nodejs.util.inspect.custom')](depth, opts) {
      return Object.getPrototypeOf(opts) + ':' + opts.stylize('ok', 'special');
    }
  })`);
  console.log('vm crossStylize throw:', util.inspect(crossObj, {
    stylize() { throw new Error('boom'); },
  }));
  console.log('vm crossStylize ok:', util.inspect(crossObj, {
    stylize(t, k) { return '<' + k + ':' + t + '>'; },
  }));

  const vals = vm.runInNewContext(`([
    new Date(0), /a/, new Map(), new Set(), Promise.resolve(1),
    new Uint8Array(2), new Number(1), new String('a'), new Error('e'),
    new Proxy({}, {}), new ArrayBuffer(4),
  ])`);
  const t = util.types;
  console.log('vm types:', [
    t.isDate(vals[0]), t.isRegExp(vals[1]), t.isMap(vals[2]), t.isSet(vals[3]),
    t.isPromise(vals[4]), t.isUint8Array(vals[5]), t.isNumberObject(vals[6]),
    t.isStringObject(vals[7]), t.isNativeError(vals[8]), t.isProxy(vals[9]),
    t.isArrayBuffer(vals[10]),
  ].join(','));
}

// 4. inherits, _extend reverse order, toUSVString, isDeepStrictEqual.
{
  function Base() {}
  // Primitive ctor.prototype is a no-op for Object.setPrototypeOf (does not throw), while primitive ctor throws.
  try { util.inherits(1, Base); } catch (e) { console.log('inherits prim ctor:', e.name); }
  const cPrimProto = { prototype: 1 };
  util.inherits(cPrimProto, Base);
  console.log('inherits prim proto ok:', cPrimProto.super_ === Base);
  try { util.inherits(null, Base); } catch (e) { console.log('inherits null:', e.code); }
  try { util.inherits(function A() {}, null); } catch (e) { console.log('inherits null super:', e.code); }

  const order = [];
  const src = {};
  Object.defineProperty(src, 'a', { get() { order.push('a'); return 1; }, enumerable: true });
  Object.defineProperty(src, 'b', { get() { order.push('b'); return 2; }, enumerable: true });
  Object.defineProperty(src, 'c', { get() { order.push('c'); return 3; }, enumerable: true });
  const dst = util._extend({}, src);
  console.log('_extend order:', order.join(','), JSON.stringify(dst));

  console.log('toUSVString:', hexCodes(util.toUSVString('a\ud800b\udfffc\ud83d\ude00')));
  console.log('deepEq:', util.isDeepStrictEqual({ a: 1, b: [2] }, { a: 1, b: [2] }), util.isDeepStrictEqual(1, '1'));
}
