// The typed arrays are made at their first use, and no file of the runtime uses them at the start.
// A program sees nothing of it: what it does to a global before that stays, the runtime uses its own
// typed arrays, and the others are as they always are.
delete globalThis.Int8Array;
globalThis.Uint8Array = 'mine';
Object.defineProperty(globalThis, 'Uint16Array', { value: 16, enumerable: true });
const lines = [];
const log = (...parts) => lines.push(parts.join(' '));
const show = (name) => {
  const d = Object.getOwnPropertyDescriptor(globalThis, name);
  return `${name}: ` + (d ? `${typeof d.value} ${d.writable} ${d.enumerable} ${d.configurable}` : 'none');
};
log(show('Int8Array'));
log(show('Uint8Array'));
log(show('Uint16Array'));

// The first step of the runtime that needs its tables, and the one that needs a typed array.
log(new URLSearchParams([['a b', '\u00e9~*'], ['\u{1f600}', "'()"]]).toString());
log(new URL('http://a.b/?x=\u00e9').searchParams.toString());
const bytes = new TextEncoder().encode('\u00e9');
const real = bytes.constructor;
log(Object.prototype.toString.call(bytes), bytes.length, real.name, real === Uint8Array);
log(show('Int8Array'));
log(show('Uint8Array'));
log(show('Uint16Array'));

log(show('Float64Array'));
log(show('ArrayBuffer'));
log(show('Atomics'));
const TypedArray = Object.getPrototypeOf(real);
log(TypedArray.name, Object.getPrototypeOf(Float64Array) === TypedArray);
log(Float64Array === new Float64Array(1).constructor);
log('Int8Array' in globalThis, typeof Int8Array, Uint16Array);
console.log(lines.join('\n'));
