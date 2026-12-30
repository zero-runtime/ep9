// stress-every: 11
// JSON.stringify of long texts, up to and past the 16 MiB that stay for the next text, on each path
// that writes (keys, strings, numbers, gaps), as one-byte and as two-byte text. Each text is compared
// with one that `join` makes. (The lengths around 64 and 512 KiB: text_rooms.js.)

function check(name, parts, value, replacer, gap) {
  var want = parts.join(''), text = JSON.stringify(value, replacer, gap);
  print(name, text.length, text === want);
}
function times(n, f) { var a = []; for (var i = 0; i < n; i++) a.push(f(i)); return a; }
var MB = 1 << 20;
var ascii = 'the quick brown fox. '.repeat(3000); // 63,000 units
var numbers = times(400, function (i) { return i * 7919 - 1000000; });

// One-byte texts that end before, at and after the moves.
[1, 31, 32, 33, 34, 40, 66, 100].forEach(function (n) {
  var s = times(n, function (i) { return ascii + i; });
  check('strings ' + n, ['["', s.join('","'), '"]'], s);
});
[2 * MB - 2, 2 * MB - 1, 2 * MB, 16 * MB - 66, 16 * MB - 65, 16 * MB, 17 * MB].forEach(function (n) {
  var s = 'x'.repeat(n - 1) + 'y';
  check('one string ' + n, ['"', s, '"'], s);
});
// Only a part of the memory of this one stays, so each call takes new pages again.
var longest = ['x'.repeat(17 * MB) + 'y'];
for (var i = 0; i < 3; i++) check('call ' + i, ['["', longest[0], '"]'], longest);
longest = null;
check('short again', ['{"a":[1,2]}'], { a: [1, 2] });

// A two-byte unit after 0, 1.5, 3 and 9 MB: the text gets twice as long there.
[0, 24, 48, 143].forEach(function (n) {
  var s = times(n, function () { return ascii; }).concat('\u4e2d', times(40, function () { return ascii; }));
  check('two bytes after ' + n, ['["', s.join('","'), '"]'], s);
});

// Escapes, keys, numbers and gaps at the moves.
var hard = 'line\n"quoted"\\\u0001 '.repeat(2000), quoted = JSON.stringify(hard);
var some = times(80, function () { return hard; });
check('escapes', ['[', times(80, function () { return quoted; }).join(','), ']'], some);
var rows = times(800, function () { return numbers; }), row = '[' + numbers.join(',') + ']';
check('numbers', ['[', times(800, function () { return row; }).join(','), ']'], rows);
var o = {}, keys = times(50, function (i) { return ascii + i; });
keys.forEach(function (k, i) { o[k] = i; });
check('keys', ['{', keys.map(function (k, i) { return '"' + k + '":' + i; }).join(','), '}'], o);
var flat = times(300, function () { return [numbers.length, true, null]; });
flat.push(ascii.repeat(33), numbers);
var lines = flat.map(function (v) {
  return typeof v === 'string' ? '          "' + v + '"'
    : '          [\n' + v.map(function (x) { return '                    ' + x; }).join(',\n') + '\n          ]';
});
check('gaps', ['[\n', lines.join(',\n'), '\n]'], flat, null, 10);

// A text inside of another one, and an error in a long one: the buffer is free for the next text.
var inner = { toJSON: function () { return JSON.stringify(times(35, function () { return ascii; })).length; } };
var many = times(36, function () { return ascii; });
check('a text in a text', ['["', many.join('","'), '",', 63003 * 35 + 1, ',"', many.join('","'), '"]'],
  many.concat(inner, many));
try {
  JSON.stringify(many.concat({ toJSON: function () { throw new Error('stop'); } }));
} catch (e) { print(e.message); }
check('after it', ['["', many.join('","'), '"]'], many);
