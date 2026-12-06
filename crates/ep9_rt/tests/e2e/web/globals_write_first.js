// A write to a lazy global before its first read (map M4 W6 piece P2 EVT): node's global is a
// data property, so the write replaces it; ep9rt's accessor setter does the same.
// First, writes with another receiver (Codex r1 #3): node's [[Set]] of a writable data property
// defines the property on the receiver (OrdinarySetWithOwnDescriptor) and the global keeps its
// class; ep9rt's setter does the same and the global stays lazy. A sloppy script, so a write
// that fails does nothing (Reflect.set gives false in node and true in ep9rt: not printed).
function desc(o, k) {
  const d = Object.getOwnPropertyDescriptor(o, k);
  return d ? `${String(d.value)} ${d.writable} ${d.enumerable} ${d.configurable}` : 'none';
}
const o = Object.create(globalThis);
o.EventTarget = 'own';
print('inherited write:', desc(o, 'EventTarget'));
const r = {};
print('Reflect.set, other receiver:', Reflect.set(globalThis, 'Event', 'r', r), desc(r, 'Event'));
const w = Object.defineProperty({}, 'CustomEvent', { value: 0, writable: true, enumerable: false, configurable: false });
print('Reflect.set, writable own:', Reflect.set(globalThis, 'CustomEvent', 'w', w), desc(w, 'CustomEvent'));
const nw = Object.defineProperty({}, 'MessageEvent', { value: 0 });
Reflect.set(globalThis, 'MessageEvent', 'nw', nw);
print('Reflect.set, read-only own:', desc(nw, 'MessageEvent'));
const ac = { get EventTarget() { return 'acc'; } };
Reflect.set(globalThis, 'EventTarget', 'ac', ac);
print('Reflect.set, accessor own:', ac.EventTarget, desc(ac, 'EventTarget'));
const ne = Object.preventExtensions(Object.create(globalThis));
ne.Event = 'ne';
print('non-extensible receiver:', desc(ne, 'Event'));
Reflect.set(globalThis, 'CustomEvent', 'p', 5);
const log = [];
const traps = (into) => ({
  getOwnPropertyDescriptor(t, k) {
    into.push(`gopd ${String(k)}`);
    return Reflect.getOwnPropertyDescriptor(t, k);
  },
  defineProperty(t, k, d) {
    into.push(`define ${String(k)} ${JSON.stringify(d)}`);
    return Reflect.defineProperty(t, k, d);
  },
});
const px = new Proxy({}, traps(log));
print('Reflect.set, proxy receiver:', Reflect.set(globalThis, 'MessageEvent', 'px', px), log.join('; '));
const log2 = [];
const px2 = new Proxy(Object.defineProperty({}, 'Event', { value: 0, writable: true, configurable: true }), traps(log2));
print('Reflect.set, proxy receiver with own:', Reflect.set(globalThis, 'Event', 'px2', px2), log2.join('; '));
class Sub {
  m() {
    super.CustomEvent = 'super';
  }
}
Object.setPrototypeOf(Sub.prototype, globalThis);
const sub = new Sub();
sub.m();
print('super write:', desc(sub, 'CustomEvent'));
EventTarget = 1;
MessageEvent = 'm';
const d = Object.getOwnPropertyDescriptor(globalThis, 'EventTarget');
print(EventTarget, MessageEvent, 'value' in d, d.writable, d.enumerable, d.configurable);
print(typeof Event, typeof CustomEvent);
const e = new CustomEvent('x', { detail: 2 });
print(e.detail, e instanceof Event);
print('globals kept:', Event.name, CustomEvent.name, typeof EventTarget, typeof MessageEvent);
