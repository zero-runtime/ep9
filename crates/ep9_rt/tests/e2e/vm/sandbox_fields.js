// node: 24.22.1
// stress-every: 500
// Reads of a global that is a key of the sandbox, while the program changes the sandbox: between two runs, and in the middle of a run (`act`).
const vm = require('node:vm');
const read = "(() => { const seen = []; for (let i = 0; i < 4; i++) { if (i === 2) act(); try { seen.push(typeof b === 'function' ? b.name : b); } catch (e) { seen.push(`${e.name}: ${e.message}`); } } return seen; })()";
const show = (v) => JSON.stringify(v, (_, x) => (x === undefined ? 'undefined' : typeof x === 'bigint' ? `${x}n` : x));
const many = (n) => Object.fromEntries(Array.from({ length: n }, (_, i) => [`k${i}`, i]));
const acts = {
  'a new value': (s) => { s.b = 'two'; },
  'other types': (s) => { s.b = s.b === 1 ? 1.5 : 10n; },
  'a key before it goes': (s) => { delete s.a; },
  'a key before it goes, another comes': (s) => { delete s.a; s.z = 'z'; },
  'it goes and comes back': (s) => { delete s.b; s.b = 'back'; },
  'an accessor': (s) => { let n = 0; Object.defineProperty(s, 'b', { get() { return `get ${++n}`; }, configurable: true, enumerable: true }); },
  'an accessor with no getter': (s) => { Object.defineProperty(s, 'b', { set() {}, configurable: true }); },
  'not writable': (s) => { Object.defineProperty(s, 'b', { value: 'fixed', writable: false }); },
  'frozen': (s) => { s.b = 'cold'; Object.freeze(s); },
  'another prototype': (s) => { Object.setPrototypeOf(s, { b: 'above' }); s.b = 'own'; },
  'many keys': (s) => { Object.assign(s, many(40), { b: 'among many' }); },
  'an index': (s) => { s[0] = 'zero'; s.b = s[0]; },
  'the other sandbox': (s) => { s.other.b = 'not this'; },
};
const kinds = {
  'a literal': (o) => Object.assign({ a: 0, b: 1, c: 2 }, o),
  'one key first': (o) => Object.assign({ b: 1 }, o),
  'an index first': (o) => Object.assign({ 7: 'seven', a: 0, b: 1 }, o),
  'many': (o) => Object.assign(many(30), { a: 0, b: 1 }, o),
  'no prototype': (o) => Object.assign(Object.create(null), { a: 0, b: 1 }, o),
  'a class': (o) => Object.assign(new (class { a = 0; b = 1; })(), o),
  'an Array': (o) => Object.assign([5, 6], { a: 0, b: 1 }, o),
  'a proxy': (o) => new Proxy(Object.assign({ a: 0, b: 1 }, o), {}),
};
for (const [kind, make] of Object.entries(kinds)) {
  for (const [name, act] of Object.entries(acts)) {
    let on = true;
    const s = make({ other: { b: 'other' }, act() { if (on) act(s); } });
    const context = vm.createContext(s);
    const lines = [vm.runInContext(read, context)];
    on = false;
    lines.push(vm.runInContext(read, context));
    act(s);
    lines.push(vm.runInContext(read, context));
    print(`${kind}, ${name}: ${lines.map(show).join(' ')}`);
  }
}
// A global of one context read by a function of another one, and the same script in contexts whose sandboxes have the key at other places.
const script = new vm.Script('b');
const boxes = [{ b: 1 }, { a: 0, b: 2 }, { x: 0, a: 0, b: 3 }, { b: 4, a: 0 }].map((s) => vm.createContext(s));
for (let turn = 0; turn < 3; turn++) print(boxes.map((s) => script.runInContext(s)).join());
const readers = boxes.map((s) => vm.runInContext('(() => b)', s));
boxes[1].b = 'changed';
print(readers.map((f) => f()).join(), vm.runInContext('f()', vm.createContext({ f: readers[2], b: 'mine' })));
