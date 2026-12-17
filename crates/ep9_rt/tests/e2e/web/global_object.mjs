// The global object around the first read of a lazy global (ep9_rt: an accessor that becomes a
// data property; node: a data property from the start). The other keys of the global keep their
// values, attributes and order, and reads of them through the global scope stay right after each
// change. The first read is also done inside a for-in, a spread and an Object.assign of the
// global, and through an object that inherits from it. The lines about `undefined`: no code can
// change that global, and only a binding or a `with` object can shadow it.
import vm from 'node:vm';
const t = (name, f) => {
  let r;
  try {
    r = f();
  } catch (e) {
    r = `${e.name}: ${e.message}`;
  }
  print(`${name}: ${typeof r === 'string' ? r : JSON.stringify(r)}`);
};
const g = globalThis;
g.aa = 1;
g.bb = 2;
g.cc = 3;
const read = () => {
  let s = '';
  for (let i = 0; i < 3; i++) {
    s += `${typeof aa === 'undefined' ? '-' : aa}${typeof bb === 'undefined' ? '-' : bb}${typeof cc === 'undefined' ? '-' : cc} `;
  }
  return s;
};
const mine = (o) => Object.keys(o).filter((k) => /^(aa|bb|cc|z\w)$/.test(k));
t('before', read);
t('Request', () => typeof Request);
t('desc', () => {
  const d = Object.getOwnPropertyDescriptor(g, 'Request');
  return [typeof d.value, d.writable, d.enumerable, d.configurable, d.get === undefined];
});
t('after the lazy global', read);
t('write', () => {
  g.aa = 'x';
  return read();
});
t('data to accessor', () => {
  let n = 0;
  Object.defineProperty(g, 'aa', { get() { return ++n; }, configurable: true });
  return read();
});
t('accessor to data', () => {
  Object.defineProperty(g, 'aa', { value: 7, writable: true, configurable: true, enumerable: true });
  return read();
});
t('read-only', () => {
  Object.defineProperty(g, 'bb', { writable: false });
  try {
    bb = 9;
  } catch (e) {
    return `${e.name} ${read()}`;
  }
  return read();
});
t('delete', () => {
  delete g.cc;
  return read();
});
t('add again', () => {
  g.cc = 'n';
  return read();
});
t('order', () => mine(g));
t('Headers Response', () => [typeof Headers, typeof Response, typeof Headers === typeof g.Headers]);
t('overwrite Response', () => {
  const o = g.Response;
  g.Response = 5;
  const r = typeof Response;
  g.Response = o;
  return [r, typeof Response];
});
t('typeof undefined', () => [typeof undefined, undefined === void 0, (() => { var undefined = 3; return undefined; })()]);
t('undefined in eval', () => [(0, eval)('undefined === void 0'), (0, eval)('typeof undefined')]);
t('undefined write', () => {
  try {
    (0, eval)('undefined = 1');
  } catch (e) {
    return e.name;
  }
  return String((0, eval)('undefined'));
});
t('undefined strict write', () => {
  try {
    undefined = 1;
  } catch (e) {
    return `${e.name}: ${e.message}`;
  }
  return 'no error';
});
t('with', () => new Function('o', 'with (o) { return undefined; }')({ undefined: 4 }));
t('delete undefined', () => new Function('return delete undefined')());
t('let undefined in a script', () => {
  try {
    new vm.Script('let undefined = 1').runInThisContext();
  } catch (e) {
    return e.name;
  }
  return 'ok';
});
t('not enumerable', () => {
  Object.defineProperty(g, 'cc', { enumerable: false });
  return [Object.keys(g).includes('cc'), read()];
});

// The first read of a lazy global while other code walks the keys of the global: each walk
// gives the keys that the global had before it, in the same order. `zg` is an enumerable getter
// with user keys behind it; each getter reads one lazy global for the first time.
const getter = (f) => Object.defineProperty(g, 'zg', { get: f, enumerable: true, configurable: true });
getter(() => typeof MessageEvent);
g.zh = 'h';
g.zi = 'i';
t('for-in', () => {
  const want = Object.keys(g);
  const seen = [];
  for (const k in g) {
    if (seen.length === 0) seen.push(typeof EventTarget);
    seen.push(k);
  }
  const all = [];
  for (const k in g) all.push(k);
  return [seen.shift(), want.every((k) => seen.includes(k)), seen.join() === all.join(), mine(g)];
});
t('spread', () => {
  const want = Object.keys(g);
  const o = { ...g };
  return [o.zg, o.zh, o.zi, o.aa, Object.keys(o).join() === want.join(), o.structuredClone === structuredClone, mine(o)];
});
getter(() => typeof DOMException);
t('assign', () => {
  const want = Object.keys(g);
  const o = Object.assign({}, g);
  return [o.zg, o.zh, o.zi, o.aa, Object.keys(o).join() === want.join(), mine(o)];
});
t('through an heir', () => {
  const o = Object.create(g);
  const one = () => {
    let s = '';
    for (let i = 0; i < 3; i++) s += `${o.aa}${o.zh}${o.zi} `;
    return s;
  };
  const a = one();
  const c = typeof o.CustomEvent;
  const b = one();
  g.zh = 'H';
  return [a, c, b, one(), Object.hasOwn(o, 'CustomEvent'), o.CustomEvent === CustomEvent, read()];
});
t('after an heir', () => {
  const r = [typeof Event, zh, zi, read()];
  delete g.zi;
  return [...r, typeof zi, mine(g)];
});
t('console', () => {
  const d = [zh, typeof console.log, zh];
  g.zj = 'j';
  return [...d, zj, mine(g)];
});
t('all', () => ['Headers', 'Request', 'Response', 'EventTarget', 'Event', 'CustomEvent', 'MessageEvent', 'console', 'structuredClone', 'DOMException'].map((k) => {
  const d = Object.getOwnPropertyDescriptor(g, k);
  return `${typeof d.value} ${d.writable} ${d.enumerable} ${d.configurable}`;
}));
