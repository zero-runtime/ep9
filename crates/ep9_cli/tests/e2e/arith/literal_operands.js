// stress-every: 7
// An operator with a number literal on either side gives what it gives for a variable.
var log = [];
var values = [
  undefined, -0, 7, -2.5, 2147483647, '3', 'x', [5], 5n, Symbol('s'),
  { valueOf: function () { log.push('v'); return 6; } },
  { valueOf: function () { log.push('t'); throw new RangeError('no'); } },
];
var literals = ['0', '2', '2147483648', '4294967295', '0.5', '-0', '-1', '5n'];
var ops = ['+', '-', '*', '/', '%', '&', '|', '^', '<<', '>>>', '<', '>', '==', '!=='];
function text(v) {
  if (typeof v === 'number') return Object.is(v, -0) ? '-0' : String(v);
  return typeof v + ' ' + String(v);
}
function run(f, x) {
  log = [];
  try {
    return text(f(x)) + log;
  } catch (e) {
    return e.name + ': ' + e.message + log;
  }
}
var bad = 0;
var sum = 0;
literals.forEach(function (n) {
  ops.forEach(function (op) {
    var made = Function('n', 'return [x => x ' + op + ' ' + n + ', x => x ' + op + ' n, x => ' + n + ' ' + op + ' x, x => n ' + op +
      ' x, x => { var o = { p: x }; return ' + n + ' ' + op + ' o.p; }' +
      (/^[-+*/%&|^<>]+$/.test(op) && !/^[<>]=?$/.test(op) ? ', x => { x ' + op + '= ' + n + '; return x; }' : '') + '];');
    var f = made((0, eval)(n));
    values.forEach(function (x, i) {
      var right = run(f[1], x), left = run(f[3], x);
      if (run(f[0], x) !== right || run(f[2], x) !== left || run(f[4], x) !== left || (f[5] && run(f[5], x) !== right)) {
        bad++;
        print('bad', n, op, i, run(f[0], x), right, run(f[2], x), left);
      }
      for (var k = 0; k < right.length; k++) sum = (sum * 31 + right.charCodeAt(k)) % 1000003;
      for (k = 0; k < left.length; k++) sum = (sum * 31 + left.charCodeAt(k)) % 1000003;
    });
  });
});
print('bad', bad, 'sum', sum);
