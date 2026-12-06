// TextEncoder and TextDecoder are globals from the start (map M4 W7 piece P1 ENC): data
// properties as node's (writable, not enumerable, configurable), classes with node's
// prototype shape: the own keys in order, enumerable methods and getters, the custom inspect
// symbol and @@toStringTag.
const show = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  const kind = 'value' in d ? `value ${typeof d.value}` : `get ${d.get && d.get.name} set ${d.set}`;
  print(String(k), kind, 'w', d.writable, 'e', d.enumerable, 'c', d.configurable);
};
for (const name of ['TextEncoder', 'TextDecoder']) {
  const C = globalThis[name];
  show(globalThis, name);
  print(name, typeof C, C.name, C.length, Object.keys(globalThis).includes(name));
  print(Reflect.ownKeys(C.prototype).map(String).join(' | '));
  for (const k of Reflect.ownKeys(C.prototype)) show(C.prototype, k);
  const p = C.prototype;
  for (const k of Reflect.ownKeys(p)) {
    const d = Object.getOwnPropertyDescriptor(p, k);
    if (typeof d.value === 'function') print(String(k), 'name', d.value.name, 'length', d.value.length);
  }
  print(Object.prototype.toString.call(new C()), Object.prototype.toString.call(p));
  try {
    C();
  } catch (e) {
    print('call without new:', e.constructor.name);
  }
  // The globals are plain data properties: a write and a delete work.
  const saved = globalThis[name];
  globalThis[name] = 1;
  print(name, 'after write', globalThis[name]);
  delete globalThis[name];
  print(name, 'after delete', typeof globalThis[name], name in globalThis);
  globalThis[name] = saved;
}
const inspect = Symbol.for('nodejs.util.inspect.custom');
const te = new TextEncoder();
const td = new TextDecoder('utf-16be', { fatal: 1, ignoreBOM: 'yes' });
print(te.encoding, td.encoding, td.fatal, td.ignoreBOM);
print(te[inspect](2, {}));
print(td[inspect](2, {}));
print(new TextDecoder()[inspect](0, {}));
print(te[inspect](-1, {}) === te, td[inspect](-1, {}) === td);
class Sub extends TextDecoder {}
print(new Sub()[inspect](1, {}), new Sub() instanceof TextDecoder, new Sub().encoding);
print(Object.keys(te).length, Object.keys(td).length, JSON.stringify(td));
