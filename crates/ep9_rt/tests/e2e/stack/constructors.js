// stress-every: 1000
// Which lines the constructors have in `stack`: V8 leaves out the constructors of the error's own class, and
// Error.captureStackTrace(e, f) all lines above f.
const show = (label, stack) => {
  const lines = String(stack).split('\n').slice(1).map((l) => l.trim());
  // (node has frames of its own files; paths change from machine to machine)
  const mine = lines.filter((l) => !l.includes('node:'));
  print(`${label}: ${mine.join(' | ').replace(/(?:file:\/\/)?(?:[A-Za-z]:[\\/]|\/)[^ )]*[\\/]/g, '')}`);
};
class Base { constructor() { this.s = new Error().stack; } }
class D extends Base { }
class D2 extends D { x = 1; }
class D3 extends Base { constructor() { super(); } }
show('default derived', new D().s);
show('default with field', new D2().s);
show('own ctor', new D3().s);
class F extends Base { y = new Error().stack; z = (() => new Error().stack)(); }
show('field', new F().y);
show('field iife', new F().z);
class FB { y = new Error().stack; }
show('field of base', new FB().y);
show('field of derived of base', new (class Q extends FB { })().y);
class My extends Error { constructor(m) { super(m); Error.captureStackTrace(this, My); } }
show('capture until', new My().stack);
show('capture until sub', new (class X2 extends My { })().stack);
show('capture until sub own', new (class X3 extends My { constructor() { super(); } })().stack);
class My4 extends Error { constructor(m) { super(m); Error.captureStackTrace(this, this.constructor); } }
show('capture until ctor', new My4().stack);
show('ctor sub', new (class X4 extends My4 { })().stack);
show('ctor sub own', new (class X5 extends My4 { constructor() { super(); } })().stack);
class E1 extends Error { }
class E2 extends E1 { }
show('sub', new E1().stack);
show('subsub', new E2().stack);
class E3 extends Error { f = 1; }
show('sub field', new E3().stack);
class E4 extends E3 { constructor() { super(); this.q = 1; } }
show('sub own', new E4().stack);
function Old(m) { Error.call(this, m); Error.captureStackTrace(this, Old); }
show('old', new Old().stack);
function Old2(m) { Error.captureStackTrace(this); }
show('old2', new Old2().stack);
show('array ctor', (() => { try { new Array(-1); } catch (e) { return e.stack; } })());
show('array call', (() => { try { Array(-1); } catch (e) { return e.stack; } })());
show('array sub', (() => { try { new (class Ar extends Array { })(-1); } catch (e) { return e.stack; } })());
show('map ctor', (() => { try { new Map(5); } catch (e) { return e.stack; } })());
show('map iter', (() => { try { new Map([5]); } catch (e) { return e.stack; } })());
show('map no new', (() => { try { Map(); } catch (e) { return e.stack; } })());
show('string ctor', (() => { try { new String({ toString() { throw new Error(); } }); } catch (e) { return e.stack; } })());
show('string call', (() => { try { String({ toString() { throw new Error(); } }); } catch (e) { return e.stack; } })());
show('number ctor', (() => { try { new Number({ valueOf() { throw new Error(); } }); } catch (e) { return e.stack; } })());
show('number', (() => { try { Number({ valueOf() { throw new Error(); } }); } catch (e) { return e.stack; } })());
show('date', (() => { try { new Date({ valueOf() { throw new Error(); } }); } catch (e) { return e.stack; } })());
show('symbol', (() => { try { new Symbol(); } catch (e) { return e.stack; } })());
show('promise', (() => { let s; new Promise(() => { s = new Error().stack; }); return s; })());
show('promise bad', (() => { try { new Promise(); } catch (e) { return e.stack; } })());
show('proxy', (() => { try { new Proxy({}, { get() { throw new Error(); } }).x; } catch (e) { return e.stack; } })());
show('proxy ctor', (() => { try { new Proxy(1, 2); } catch (e) { return e.stack; } })());
show('regexp', (() => { try { new RegExp('('); } catch (e) { return e.stack; } })());
show('u8', (() => { try { new Uint8Array(-1); } catch (e) { return e.stack; } })());
show('u8 it', (() => { try { new Uint8Array({ get length() { throw new Error(); } }); } catch (e) { return e.stack; } })());
show('buffer', (() => { try { new ArrayBuffer(-1); } catch (e) { return e.stack; } })());
show('dataview', (() => { try { new DataView(1); } catch (e) { return e.stack; } })());
show('function', (() => { try { new Function('('); } catch (e) { return e.stack; } })());
show('eval', (() => { try { eval('('); } catch (e) { return e.stack; } })());
show('error opts', (() => { try { new Error('x', { get cause() { throw new Error(); } }); } catch (e) { return e.stack; } })());
show('aggregate', (() => { try { new AggregateError(5); } catch (e) { return e.stack; } })());
show('weakref', (() => { try { new WeakRef(5); } catch (e) { return e.stack; } })());
show('bigint', (() => { try { BigInt('x'); } catch (e) { return e.stack; } })());
show('bigint new', (() => { try { new BigInt(1); } catch (e) { return e.stack; } })());
show('intl', (() => { try { new Intl.NumberFormat('xx-invalid-locale-zzzzzzzzzzz'); } catch (e) { return e.stack; } })());
show('iterator', (() => { try { new Iterator(); } catch (e) { return e.stack; } })());
show('boolean', (() => { try { Object.defineProperty(1, 'a', {}); } catch (e) { return e.stack; } })());
show('object', (() => { try { Object({}).x.y; } catch (e) { return e.stack; } })());
show('structured', (() => { try { structuredClone(() => { }); } catch (e) { return e.stack; } })());
// A proxy or a bound function as new.target has no frame: only the constructor `Error` is left out.
show('proxy of Error', (() => { return new (new Proxy(Error, {}))('x').stack; })());
const Callable = new Proxy(class AppError extends Error { constructor(m) { super(m); } }, { apply(T, _, a) { return new T(...a); } });
show('callable class', new Callable('x').stack);
show('callable class called', Callable('x').stack);
show('proxy, default constructor', new (new Proxy(class Q extends Error { }, {}))('x').stack);
show('bound new.target', (() => Reflect.construct(Error, ['x'], (class { }).bind(null)).stack)());
show('new.target that does not run', (() => Reflect.construct(Error, ['x'], class { }).stack)());
