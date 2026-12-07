// util.inspect and console.log put more than 6 short array items into columns (node's
// groupArrayElements). A cell is padded by its length in UTF-16 units with the color codes
// taken out (node's dataLen), not by its UTF-8 bytes, so non-ASCII text lines up as in node.
// The last entry stays out of the grid when the output has more entries than maxArrayLength
// (node's `ctx.maxArrayLength < output.length`), also when it is an extra key.
// Not here: east Asian wide text (node uses its width table; ep9 counts UTF-16 units).
const util = require('util');
const show = (v, o) => console.log(JSON.stringify(util.inspect(v, o)));
console.log(['é', 'b', 'c', 'd', 'e', 'f', 'g']);
show(['é', 'b', 'c', 'd', 'e', 'f', 'g']);
show(['café', 'naïve', 'b', 'c', 'd', 'e', 'f', 'g']);
show(['😀', 'a', 'b', 'c', 'd', 'e', 'f']);
show(['é', 'b', 'c', 'd', 'e', 'f', 'g'], { colors: true });
show([1, 22, 333, 4444, 5, 66, 777, 8], { colors: true });
show([1.5, 2, 3, 4, 5, 6, 'é']);
show(Object.assign([1, 2, 3, 4, 5, 6, 7], { a: 1 }), { maxArrayLength: 7 });
show(Object.assign([1, 2, 3, 4, 5, 6, 7, 8], { a: 1 }), { maxArrayLength: 7 });
show(Object.assign([1, 2, 3, 4, 5, 6, 7], { a: 1, b: 2 }), { maxArrayLength: 8 });
show(Object.assign([1, 2, 3, 4, 5, 6, 7], { a: 1 }), { maxArrayLength: 0 });
show(Object.assign([1, 2, 3, 4, 5, 6, 7], { a: 1 }));
show(Object.assign(new Array(101).fill(7), { a: 1 }));
show(new Uint8Array(8), { showHidden: true, maxArrayLength: 7 });
show(new Uint8Array(7), { showHidden: true, maxArrayLength: 7 });
