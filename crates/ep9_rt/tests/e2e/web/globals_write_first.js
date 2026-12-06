// A write to a lazy global before its first read (map M4 W6 piece P2 EVT): node's global is a
// data property, so the write replaces it; ep9rt's accessor setter does the same.
EventTarget = 1;
MessageEvent = 'm';
const d = Object.getOwnPropertyDescriptor(globalThis, 'EventTarget');
print(EventTarget, MessageEvent, 'value' in d, d.writable, d.enumerable, d.configurable);
print(typeof Event, typeof CustomEvent);
const e = new CustomEvent('x', { detail: 2 });
print(e.detail, e instanceof Event);
