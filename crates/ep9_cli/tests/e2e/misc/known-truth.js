// stress-every: 149
// `!` of a literal, `!!x`, a compare as a value and `&&` and `||` of such parts give the same answer
// in each place, keep the values that are no booleans, and evaluate the operands once and in order.
var log = '';
function v(name, value) { log += name; return value; }
var values = [
  undefined, null, 0, -0, 2.5, NaN, Infinity, '', '0', 'a', true, false, {}, [], 0n, 7n, function () {}, Symbol('s'),
];
var forms = [
  // Literals.
  '!0', '!1', '!!0', '!!1', '!!!0', '!!!!1', '!!!!!0', '!""', '!"a"', '!null', '!!null', '!NaN', '!-1', '!-0',
  '!0n', '!1n', '!void 0', '!undefined', '!{}', '![]', '!/a/', '!``', '!`a`', '!(0)', '!(!(1))', '-!0', '+!1',
  '!0 + !0', '!0 === true', '!1 === a', 'a === !0', '!0 == a', 'a != !1', '!0 && a', '!1 && a', '!0 || a', '!1 || a',
  '!0 ? a : b', '!1 ? a : b', '(!0, a)', '[!0, !1, a]', '[!0, [!1, !!2]].join()', '({ x: !0, y: !1, z: a }).y',
  'typeof !0', 'void !0', '`${!0}${!1}`', '!0 ?? a', '({})[!0]', '(!0).toString()',
  // Conversions.
  '!!a', '!!!a', '!!!!a', '!!(a, b)', '!!(a && b)', '!!(a || b)', '!!v("a", a)', '!!(a < 1)', '!(a in {})',
  '!!(v("a", a) == v("b", b))', '!(a === b)', '!!(a !== b)', '!!!(a !== b)', '!!(a instanceof Object)',
  '!!typeof a', '!!-1', '!!(a ?? b)', '!!(a ? b : 0)', '!!(a = b)', '!!delete values.x', '!!(1 & a)',
  // Compares and `&&`, `||` as values: the value of the side that decides comes out.
  'a !== b && b', 'a === b || b', 'a < 1 && b', 'a < 1 || b', '!a && b', '!a || b', '!!a && b', '!!a || b',
  'a instanceof Object && b', 'a instanceof Object || b', '"x" in Object(a) && b', 'delete values.x && b',
  '(a !== b && b !== a) && b', '(a === b || b === a) || b', '(a !== b && b) && a', '(a === b || b) || a',
  '(a == null || a === b) && b', '(a == null && b) || a', '((a !== b && b !== 1) && a !== 2) && b',
  '(((a !== b && b !== 1) && a !== 2) && b !== 3) && b', 'null !== a && "object" == typeof a', '(a == null ?? b) && b',
  // Only one side is always a boolean: the other side can come out.
  '(a && a !== b) && b', '(a || a === b) || b', '(a && b !== 1) || b', '(a || b === 1) && b', '!(a && a !== b)', '!(a || a === b)',
  '!!(a && a !== b)', '(a ?? a !== b) && b', '((a !== b) ?? a) && b', '!(a ?? a === b)', '((a && a !== b) && a !== 1) || b',
  'v("a", a) !== b && v("b", b)', '(v("a", a), !a) || v("b", b)', 'a === undefined', 'a !== void 0', 'void 0 !== a && b',
  'undefined === a || b', '(a === undefined) === (b === undefined)', 'a == undefined && b',
];
function show(x) {
  if (Object.is(x, -0)) return '-0';
  if (typeof x == 'bigint') return x + 'n';
  if (typeof x == 'string') return JSON.stringify(x);
  if (Array.isArray(x)) return '[' + x.map(show) + ']';
  return typeof x == 'function' ? 'function' : String(x);
}
function make(c) {
  return Function('v', 'values', 'return [' + [
    'function (a, b) { return ' + c + '; }',
    'function (a, b) { var r = ' + c + '; return r; }',
    'function (a, b) { return [1, ' + c + ', 2]; }',
    'function (a, b) { return { x: ' + c + ' }.x; }',
    'function (a, b) { if (' + c + ') return true; else return false; }',
    'function (a, b) { var n = 0; while (' + c + ') { if (n++) break; } return n; }',
    'function (a, b) { return !(' + c + '); }',
    'function (a, b) { return !!(' + c + '); }',
    'function (a, b) { var f = () => a; ' + c + '; return [f(), b]; }',
  ].join(', ') + '];')(v, values);
}
function answer(f, a, b) {
  log = '';
  var r;
  try { r = show(f(a, b)); } catch (e) { r = e.constructor.name; }
  return r + (log && ' ' + log);
}
for (var c of forms) {
  var all = make(c);
  // Three runs of each: the last one has type feedback.
  for (var i = 0; i < 3; i++) {
    var lines = all.map(f => values.map((a, k) => answer(f, a, values[(k * 7 + i) % values.length])));
  }
  var hash = 0;
  // (by index: a text for each character starts a collection, and ../../t1_shared.rs needs a run without one)
  var text = lines.map(l => l.join('|')).join('\n');
  for (var k = 0; k < text.length; k++) hash = (hash * 31 + text.charCodeAt(k)) | 0;
  print(c, hash, lines[0].slice(0, 6).join(' '));
}
