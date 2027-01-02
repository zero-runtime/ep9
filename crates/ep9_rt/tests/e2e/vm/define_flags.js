// node: 24.22.1
// stress-every: 1000
// Object.defineProperty of the global object of a context: a definition of flags alone keeps the value.
const vm = require('vm');
const show = (c, mk = () => ({ a: 1 })) => {
  const s = mk();
  vm.createContext(s);
  let r;
  try {
    r = vm.runInContext(c, s);
  } catch (e) {
    r = e.message;
  }
  console.log(
    c,
    r,
    Object.getOwnPropertyDescriptor(s, 'a'),
    JSON.stringify(vm.runInContext('Object.getOwnPropertyDescriptor(this, "a")', s)),
  );
};
for (
  const d of [
    '{ enumerable: false }',
    '{ writable: false }',
    '{ configurable: false }',
    '{}',
    '{ value: 2 }',
    '{ value: 2, enumerable: false }',
    '{ get: undefined }',
    '{ get() { return 5 } }',
    '{ set(v) {} }',
    '{ value: undefined }',
    '{ writable: false, value: 7 }',
  ]
) {
  show(`Object.defineProperty(this, "a", ${d}); a`);
  show(`Object.defineProperty(this, "a", ${d}); a`, () => ({}));
  show(`Object.defineProperty(this, "a", ${d}); a`, () => ({
    get a() {
      return 3;
    },
  }));
  show(`Object.defineProperty(this, "a", ${d}); a`, () => Object.freeze({ a: 1 }));
}

const q = (c) => {
  const s = vm.createContext({});
  let r;
  try {
    r = vm.runInContext(c, s);
  } catch (e) {
    r = e.message;
  }
  console.log(c, r, Object.getOwnPropertyDescriptors(s));
};
q('Object.defineProperty(this, "Array", { enumerable: true }); typeof Array');
q('var v; Object.defineProperty(this, "v", { enumerable: false }); v');
q('Object.defineProperty(this, "Array", { writable: false }); typeof Array');
q('Object.defineProperty(this, "Array", { value: 5 }); typeof Array');
