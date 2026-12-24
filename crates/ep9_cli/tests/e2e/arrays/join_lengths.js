// node: 24.22.1
// join of lengths near the limits: a result or an error at once, and no loop over the holes.
function error(name, f) {
  try { print(name, f().length); } catch (e) { print(name, String(e)); }
}
const join = Array.prototype.join;
error('all holes', () => new Array(2 ** 32 - 1).join(''));
error('too long', () => new Array(2 ** 32 - 1).join('ab'));
error('toString too long', () => String(new Array(2 ** 32 - 1)));
error('length 2**32', () => join.call({ length: 2 ** 32 }, ''));
error('length 1e100', () => join.call({ length: 1e100 }));
error('length Infinity', () => join.call({ length: Infinity }));
error('length -1', () => join.call({ length: -1 }));
error('longest text', () => new Array(2 ** 29 - 24 + 2).join('x'));
