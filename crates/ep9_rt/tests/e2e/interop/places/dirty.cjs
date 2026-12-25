// An element that the prototype has is not an export of a file.
for (let i = 0; i < 24; i++) {
  Object.defineProperty(Array.prototype, i, { configurable: true, get() { print('a getter ran', i); return 'dirty'; } });
}
exports.a0 = 0; exports.a1 = 1; exports.a2 = 2; exports.a3 = 3; exports.a4 = 4; exports.a5 = 5;
exports.a6 = 6; exports.a7 = 7; exports.a8 = 8;
