// stress-every: 3001
// Texts inside of each other, as deep as the stack allows: each open one takes only the memory of its own units, so
// thousands of them fit, also after long texts. And no more than 128 at a time have a range of addresses of their
// own: Linux allows a process 65,530 mappings.

function nest(levels, pad) {
  return JSON.stringify([pad, { toJSON: function () { return levels > 0 ? nest(levels - 1, pad).length : 'end'; } }]);
}

// Two long texts, then short ones to the end of the stack, two times.
var long = 'x'.repeat(17 << 20);
for (var i = 0; i < 2; i++) {
  print(JSON.stringify(long).length, JSON.stringify(long).length);
  try { nest(1e9, 0); } catch (e) { print(e.name); }
}

// Each level writes a long text before it opens its own.
function both(levels) {
  var n = JSON.stringify(long).length;
  return JSON.stringify([n, { toJSON: function () { return levels > 0 ? both(levels - 1).length : 'end'; } }]);
}
print(both(40));
long = null;

// Texts that each move into a range of their own, or do not get one. Not every engine has the stack for 600.
var pad = 'y'.repeat(70000);
try { nest(600, pad); } catch (e) { if (!(e instanceof RangeError)) print(e); }
var text = nest(50, pad);
print(text.length, text === '["' + pad + '",' + nest(49, pad).length + ']');
