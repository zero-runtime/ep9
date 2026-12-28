// The MessagePort check of MessageEvent (map M4 W6 piece P2 EVT): `source` and `ports` take
// MessagePort values only. `worker_threads/io.rs` gives its class to `setMessagePort` of
// K.mods['ep9:message_event']; here a stand-in class does it, so `worker_threads/io.rs` does not run
// (threads/events.js has the real one). node uses its own MessagePort.
const K = globalThis[Symbol.for('ep9.rt')];
let port;
if (K !== undefined) {
  void MessageEvent;
  class MessagePort extends EventTarget {}
  K.mods['ep9:message_event'].setMessagePort(MessagePort);
  port = new MessagePort();
} else {
  port = new MessageChannel().port1;
}
const ev = new MessageEvent('m', { source: port, ports: [port, port] });
print(ev.source === port, ev.ports.length, ev.ports[1] === port, Object.isFrozen(ev.ports));
for (const init of [{ ports: [port, {}] }, { source: [1, { a: 2 }] }]) {
  try {
    new MessageEvent('m', init);
  } catch (e) {
    print(e.name, e.message);
  }
}
if (typeof port.close === 'function') port.close();
