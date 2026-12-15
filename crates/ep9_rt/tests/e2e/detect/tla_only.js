// A top-level await and no import or export: not CommonJS (await is no keyword in a script),
// so an ES module.
const v = await Promise.resolve(7);
print('tla', v, typeof require);
