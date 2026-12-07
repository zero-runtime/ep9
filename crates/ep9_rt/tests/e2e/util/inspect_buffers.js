// util.inspect of ArrayBuffer, SharedArrayBuffer and DataView (node's formatArrayBuffer and
// extra keys) and of a TypedArray with showHidden.
const util = require('util');
const ab = new ArrayBuffer(4);
new Uint8Array(ab).set([1, 2, 255, 16]);
console.log(util.inspect(ab), util.inspect(new SharedArrayBuffer(2)));
console.log(util.inspect(new ArrayBuffer(200)));
console.log(util.inspect(ab, { maxArrayLength: 2 }), util.inspect(ab, { showHidden: true }));
console.log(util.inspect(Object.assign(new ArrayBuffer(1), { x: 1 })));
console.log(util.inspect(new DataView(ab, 1, 2)));
console.log(util.inspect(new Uint8Array(ab), { showHidden: true }));
console.log(util.inspect(new Uint8Array(0), { showHidden: true }));
console.log(util.inspect({ a: ab }, { depth: 0 }), util.inspect([new DataView(ab)], { depth: 0 }));
const det = new ArrayBuffer(8);
if (det.transfer) { det.transfer(); console.log(util.inspect(det)); }
console.log(util.inspect(new ArrayBuffer(3), { colors: true }));
class MyAB extends ArrayBuffer {}
console.log(util.inspect(new MyAB(1)));
console.log(util.inspect(new Float64Array(2), { showHidden: true, colors: true }));
// node passes typedArray to the buffer itself only, not to what its custom inspect gives.
const other = new ArrayBuffer(2);
ArrayBuffer.prototype[util.inspect.custom] = function () { return this === other ? this : other; };
console.log(util.inspect(new Uint8Array(1), { showHidden: true }));
delete ArrayBuffer.prototype[util.inspect.custom];
