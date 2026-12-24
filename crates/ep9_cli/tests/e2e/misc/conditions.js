// stress-every: 7
// Conditions in each place that takes one: `if`, `while`, `&&`, `||`, `?:`, `!`, a returned
// `?:` and a plain value give the same answer, and evaluate the operands once and in order.
var log = '';
function trace(name, value) {
  return { valueOf: function () { log += name; return value; } };
}
var values = [
  undefined, null, 0, 2.5, NaN, '', 'a', 'undefined', true, {}, 1n, function () {}, trace('v', 1), trace('n', null),
  Symbol('s'),
];
var conditions = [
  'a == null', 'a != null', 'null == a', 'null != a', 'a === null', 'a !== null', 'null === a',
  'null !== a', 'a == undefined', 'a != undefined', 'undefined === a', 'a !== undefined',
  'a == void 0', 'a !== void 0', 'void 0 === a', 'null == undefined', 'null === undefined',
  "typeof a == 'undefined'", "typeof a !== 'undefined'", "'undefined' != typeof a",
  "typeof missing == 'undefined'", "'undefined' === typeof missing",
  "typeof a === 'object'", "'object' != typeof a", "'function' == typeof a", "'nothing' == typeof a",
  "typeof a == 'object' && a !== null", 'a == b', 'a != b', 'a === b', 'a !== b', '!(a == b)',
  '!(a !== b)', '!!(a != b)', '0 < a', '0 >= a', "'a' <= a", "'a' > a", '1 == a', "'a' != a", 'true === a',
  '-1 < a', '1n == a', 'NaN != a', 'a < 1', 'a, b', '(a, b != null)', 'a && b', 'a || b', '!a && b == null',
  'a != null || b', 'a ? b : !b', '(a ?? b) == null', '!(a && b)', '!(null != a)',
];
function make(c) {
  return Function('return [' + [
    'function (a, b) { return ' + c + '; }',
    'function (a, b) { if (' + c + ') return true; else return false; }',
    'function (a, b) { var n = 0; while (' + c + ') { if (n++) break; return true; } return false; }',
    'function (a, b) { var r = false; (' + c + ') && (r = true); return r; }',
    'function (a, b) { var r = true; (' + c + ') || (r = false); return r; }',
    'function (a, b) { var r; (' + c + ') ? r = true : r = false; return r; }',
    'function (a, b) { return (' + c + ') ? true : false; }',
    'function (a, b) { return !(' + c + '); }',
    'function (a, b) { for (var i = 0; i < 1 && !(' + c + '); i++) return false; return true; }',
    'function (a, b) { do { if (!(' + c + ')) continue; return true; } while (0); return false; }',
    'function (a, b) { try { return (' + c + ') ? true : false; } finally { log += "."; } }',
  ].join(', ') + '];');
}
function answer(f, a, b) {
  log = '';
  try {
    return [f(a, b), log];
  } catch (e) {
    return [e.name + ': ' + e.message, log];
  }
}
var bad = 0;
conditions.forEach(function (c) {
  var row = '';
  var fs = make(c)();
  values.forEach(function (a, i) {
    var b = values[(i * 4 + 3) % values.length];
    var first = answer(fs[0], a, b);
    var want = typeof first[0] === 'string' && / /.test(first[0]) ? 'E' : first[0] ? 'T' : 'F';
    row += want + first[1];
    fs.forEach(function (f, k) {
      if (k === 0) return;
      var got = answer(f, a, b);
      var g = got[0];
      if (typeof g === 'string' && / /.test(g)) g = g === first[0] ? 'E' : g;
      else g = (k === 7 ? !g : g) ? 'T' : 'F';
      if (g !== want || got[1].replace('.', '') !== first[1]) {
        bad++;
        print('bad', c, i, k, g, want, got[1], first[1]);
      }
    });
  });
  print(c.padEnd(34), row);
});
print('bad', bad);
