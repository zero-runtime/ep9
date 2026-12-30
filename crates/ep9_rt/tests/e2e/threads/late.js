// stress-every: 6
// A getter of the cloned value makes the first port, the first MessageEvent and the first marks of the
// program: the rest of the value is tested with them.
const log = console.log;
const t = (name, f) => { try { log(name, f()); } catch (e) { log(name, 'throws', e.name, e.message); } };
let port, event;
const marked = {};
t('nothing yet', () => structuredClone({ a: {}, b: [{}] }));
t('an event', () => structuredClone({ a: {}, get b() { event = new MessageEvent('x'); return 1; }, get c() { return event; } }));
t('a port', () => structuredClone({ a: {}, get b() { port = new MessageChannel().port1; return 1; }, get c() { return port; } }));
t('a mark', () => structuredClone({ a: {}, get b() { require('worker_threads').markAsUncloneable(marked); return 1; }, get c() { return marked; } }));
t('others', () => structuredClone({ a: {}, b: new Error('e').message }));
t('listed', () => structuredClone({ p: port }, { transfer: [port] }).p.constructor.name);
