// stress-every: 1009
// The memory of a long text: at 64 KiB it moves from malloc into a range where it grows at its place, and the
// next text gets that range. Texts of changing lengths and kinds, inside of each other, with errors, and replace
// results, which use the same memory.

function check(name, text, want) { print(name, text.length, text === want); }
function times(n, f) { var a = []; for (var i = 0; i < n; i++) a.push(f(i)); return a; }
function quoted(parts) { return '["' + parts.join('","') + '"]'; }
var KB = 1024;

// Around the limits of 64 and 512 KiB, the lengths up and down.
[60, 63, 64, 65, 66, 200, 500, 511, 512, 513, 700, 64, 3, 600, 600, 5, 5, 70].forEach(function (k, i) {
  var s = times(k, function (j) { return ('' + j).padEnd(KB - 3, 'k' + i); });
  check(k + ' KB', JSON.stringify(s), quoted(s));
  var one = 'z'.repeat(k * KB - 2);
  check(k + ' KB, one string', JSON.stringify(one), '"' + one + '"');
});

// The first unit above 0xFF: at the start, in the middle and at the end, after long and short texts.
[0, 1, 30, 62, 64, 65, 129, 400].forEach(function (k) {
  [k, 0].forEach(function (rest) {
    var s = times(k, function (j) { return ('' + j).padEnd(KB - 3, '\u00e9'); });
    s.push('\u4e2d\u6587');
    s = s.concat(times(rest, function (j) { return ('r' + j).padEnd(KB - 3, 'y'); }));
    check('two bytes after ' + k + ' KB', JSON.stringify(s), quoted(s));
  });
});

// A long text inside of a long one, and an error in each of the two.
var part = times(150, function (j) { return ('p' + j).padEnd(KB - 3, '-'); });
var inside = { toJSON: function () { return JSON.stringify(part).length; } };
var both = '["' + part.join('","') + '",' + (150 * KB + 1) + ',"' + part.join('","') + '"]';
check('inside', JSON.stringify(part.concat(inside, part)), both);
var fails = { toJSON: function () { throw new Error('no text'); } };
var nested = { toJSON: function () { try { JSON.stringify(part.concat(fails)); } catch (e) { return e.message; } } };
check('error inside', JSON.stringify(part.concat(nested)), '["' + part.join('","') + '","no text"]');
try { JSON.stringify(part.concat(fails)); } catch (e) { print(e.message); }
check('after the errors', JSON.stringify(part), quoted(part));

// Results of replace.
var line = 'the quick brown fox. '.repeat(20000);
check('replace', line.replace(/quick/g, 'slow'), line.split('quick').join('slow'));
check('replace, two bytes', line.replace(/fox/g, '\u72d0'), line.split('fox').join('\u72d0'));
check('replace, function', line.replace(/q(u)/g, function (m, u) { return u; }), line.split('qu').join('u'));
