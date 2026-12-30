// stress-every: 1000
// setTimeout and setInterval give a Timeout, setImmediate an Immediate: the fields, the methods, the
// text of util.inspect and the conversion to a primitive.
const util = require('node:util');
const f = function cb() {};
const show = (v, options) =>
  print(util.inspect(v, options).replace(/(_idleStart|Symbol\(asyncId\)): \d+/g, '$1: N'));

const t = setTimeout(f, 1.5, 'a', 2);
const i = setInterval(f, '7');
const m = setImmediate(f, 'x', { y: 1 });
show(t);
show(i);
show(m);
show({ t, list: [m] });
show(t, { showHidden: true, compact: false });
show(t, { depth: 5 });
show(t, { depth: -1 });

for (const o of [t, m]) {
  const proto = Object.getPrototypeOf(o);
  const C = o.constructor;
  print(C.name, C.length, C.prototype === proto, o instanceof C, Object.prototype.toString.call(o));
  print(Object.getPrototypeOf(proto) === Object.prototype, Object.isExtensible(o));
  for (const k of Reflect.ownKeys(proto)) {
    const d = Object.getOwnPropertyDescriptor(proto, k);
    print(String(k), d.writable, d.enumerable, d.configurable, JSON.stringify(d.value.name), d.value.length);
  }
  print(Reflect.ownKeys(o).map(String).join());
  for (const k of Reflect.ownKeys(o)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    if (!d.writable || !d.enumerable || !d.configurable) print('not plain', String(k));
  }
  const keys = [];
  for (const k in o) keys.push(k);
  print(keys.join());
  try {
    C(f, 1);
  } catch (e) {
    print(e.name, e.message);
  }
}
print(t.constructor === i.constructor, t._timerArgs, i._timerArgs, i._repeat, m._argv);
for (const g of [setTimeout, setInterval, setImmediate, clearTimeout, clearInterval, clearImmediate]) {
  print(g.name, g.length);
}

// A Timeout is a number where a primitive is asked for; the numbers count up.
const u = setTimeout(f, 1);
print(typeof +t, +t === +t, `${t}` === String(+t), t + 1 === +t + 1, u > t, t == +t, isNaN(m));
print(typeof t[Symbol.toPrimitive]('string'), JSON.stringify({ t: 1 }));
print(typeof t._idleStart, t._idleStart <= u._idleStart);
for (const x of [t, i, u]) clearTimeout(x);
clearImmediate(m);
show(t);
show(m);

// The methods give the timer, and work on what they get.
print(t.ref() === t, t.unref() === t, t.refresh() === t, t.close() === t, t[Symbol.dispose]());
print(m.ref() === m, m.unref() === m, m.hasRef(), m[Symbol.dispose]());
