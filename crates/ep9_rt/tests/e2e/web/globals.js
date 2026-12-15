// The globals EventTarget, Event, CustomEvent and MessageEvent (map M4 W6 piece P2 EVT): node's
// data properties (writable, not enumerable, configurable) once read; a write before the first
// read replaces the value, as node's.
const names = ['EventTarget', 'Event', 'CustomEvent', 'MessageEvent'];
for (const n of names) {
  const v = globalThis[n];
  const d = Object.getOwnPropertyDescriptor(globalThis, n);
  print(n, typeof v, v.name, v.length, 'value' in d, d.writable, d.enumerable, d.configurable, d.value === v);
}
print('keys', Object.keys(globalThis).filter((k) => names.includes(k)).length);
print('chain', Object.getPrototypeOf(CustomEvent) === Event, Object.getPrototypeOf(MessageEvent) === Event);
print('same', globalThis.Event === Event, EventTarget[Symbol.for('nodejs.event_target')]);
print('NodeEventTarget global', typeof globalThis.NodeEventTarget);
Event = 5;
print('write', Event, typeof globalThis.Event);
delete globalThis.CustomEvent;
print('delete', typeof globalThis.CustomEvent);
const t = new EventTarget();
print('target', String(t), Object.keys(t).length, Object.getOwnPropertyNames(t).length, Object.getOwnPropertySymbols(t).length > 0);
print('proto keys', Object.keys(EventTarget.prototype).sort().join(','));
print('ctor', t.constructor === EventTarget, EventTarget.length);
try {
  EventTarget();
} catch (e) {
  print('call', e.name);
}
