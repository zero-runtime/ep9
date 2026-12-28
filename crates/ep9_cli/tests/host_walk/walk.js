// Everything that a script can reach from the global object: no function that loads native code, and none of
// the objects of `ep9 run` that lead to one. It throws the list of what it found.
(() => {
  const bad = /^(dlopen|require|process|module|addons?|napi|Worker|loadLibrary|createRequire)$/i;
  const found = [];
  const seen = new Set([globalThis]);
  for (const o of seen) {
    const next = [Reflect.getPrototypeOf(o)];
    for (const key of Reflect.ownKeys(o)) {
      const d = Reflect.getOwnPropertyDescriptor(o, key);
      if (d === undefined) continue;
      if (typeof key === 'string' && bad.test(key)) found.push(key);
      next.push(d.value, d.get, d.set);
    }
    for (const v of next) if ((typeof v === 'object' && v !== null) || typeof v === 'function') seen.add(v);
  }
  if (seen.size < 500) throw new Error(`the walk saw only ${seen.size} objects`);
  if (found.length > 0) throw new Error(`a script reaches ${found}`);
})();
