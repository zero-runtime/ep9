// The classes of node:fs before the program uses them. node makes ReadStream and the others at the first
// read of fs.ReadStream; but `import 'node:fs'` reads every export, and the streams need all of node:stream.
//
//   fs.ReadStream ─► a function that stands for the class ─► its first use (a call, `new`, `extends`, a read
//   of a property, instanceof) runs the file of the class; from then on it has the prototype of the class
//
// So `fs.ReadStream` is one value from the start to the end, and `new fs.ReadStream(..).constructor` is it.
//
// The completion value is a function (name, length, load) -> the function; load() gives the class.
(function () {
  'use strict';

  // The traps of all of them. `this` is the handler of one class; after its first use it has none.
  const traps = { __proto__: null };
  for (const trap of ['apply', 'construct', 'defineProperty', 'deleteProperty', 'get',
                      'getOwnPropertyDescriptor', 'getPrototypeOf', 'has', 'isExtensible', 'ownKeys',
                      'preventExtensions', 'set', 'setPrototypeOf']) {
    traps[trap] = function (...args) {
      this.use();
      return Reflect[trap](...args);
    };
  }

  return (name, length, load) => {
    let real;

    // Not an arrow function: the callers are `new`, `super()` and `fs.ReadStream.call(this, path)`.
    function Class(...args) {
      const made = use();
      return new.target === undefined ?
        Reflect.apply(made, this, args) : Reflect.construct(made, args, new.target);
    }
    Object.defineProperties(Class, {
      name: { __proto__: null, value: name, configurable: true },
      length: { __proto__: null, value: length, configurable: true },
    });

    function use() {
      if (real === undefined) {
        const made = load();
        // (load() links the class itself, if its file ran only now)
        if (real !== undefined) return real;
        real = made;
        Object.setPrototypeOf(handler, null);
        Class.prototype = made.prototype;
        made.prototype.constructor = light;
        Object.setPrototypeOf(Class, Object.getPrototypeOf(made));
      }
      return real;
    }

    const handler = { __proto__: traps, use };
    const light = new Proxy(Class, handler);
    return light;
  };
})
