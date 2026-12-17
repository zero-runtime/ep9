// The global `global` (R40 W2-2): node's data property (writable, enumerable, configurable)
// whose value is the global object.
const d = Object.getOwnPropertyDescriptor(globalThis, 'global');
print('global', d.value === globalThis, global === globalThis, d.writable, d.enumerable, d.configurable, 'get' in d);
print('keys', Object.keys(globalThis).includes('global'));
print('chain', global.global === globalThis, typeof global.setTimeout);
global = 3;
print('write', global, globalThis.global);
delete globalThis.global;
print('delete', typeof globalThis.global, 'global' in globalThis);
