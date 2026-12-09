// Sparse arrays (node's formatArray and formatSpecialArray): from the first hole on, the own
// index keys in order, each run of holes as one `<n empty items>` entry; maxArrayLength
// counts these entries (not indices); the holes at the end are one entry, or `... n more
// items` when the entries are used up. A long run of holes is not scanned index by index.
const util = require('util');
const one = [];
one[1000000] = 1;
console.log(util.inspect(one), util.inspect(one, { maxArrayLength: 2 }));
console.log(util.inspect(one, { maxArrayLength: 1 }), util.inspect(one, { maxArrayLength: 0 }));
const mixed = [1, , , 4, , 6];
mixed[50] = 7;
console.log(util.inspect(mixed), util.inspect(mixed, { maxArrayLength: 3 }));
console.log(util.inspect(mixed, { maxArrayLength: 4 }), util.inspect(mixed, { maxArrayLength: 0 }));
const two = [];
two[5] = 'x';
two[2000000] = 'y';
console.log(util.inspect(two), util.inspect(two, { maxArrayLength: 1 }));
const mid = new Array(300);
mid[150] = 1;
console.log(mid);
console.log(util.inspect([1, 2, 3, , 5], { maxArrayLength: 4 }));
const empty = new Array(3000000);
console.log(util.inspect(empty));
empty[2999999] = 9;
console.log(util.inspect(empty));
const keyed = [, 'a'];
keyed.extra = true;
console.log(util.inspect(keyed));
const many = [];
for (let i = 0; i < 300; i += 2) many[i] = i;
console.log(util.inspect(many, { maxArrayLength: 5, breakLength: Infinity }));
