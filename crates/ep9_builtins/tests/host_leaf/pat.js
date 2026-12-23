// `replace` and `split` with a String for the pattern.
var log = [], rope = 'abc,def' + ',ghij' + print.length, slice = 'xx0123456,89abcd,efghijklm'.substring(2, 24), wide = 'ab\u0100c,\ud83d\ude00b,\ud83dx';
function re(s, p, w) { return s.replace(p, w); } function sp(s, p) { return s.split(p); }
function show(x) { return JSON.stringify(x) + x.length + '|' + Object.keys(x).length; }
var texts = ['', 'a', ',', 'abcabc', 'a,b,,c,', rope, slice, wide, '\xe9,\xe9', 'x'.repeat(300) + ',' + 'y'.repeat(300), 'ab,'.repeat(100), '\u0100,'.repeat(20)];
var whats = ['', ',', 'b', 'bc', ',,', 'abcabcabc', '\xe9', '\u0100', '\ude00b', 'q', rope, slice, wide, 'x'.repeat(40) + ',', 'y'.repeat(299), null, undefined, 1, { toString: function () { log.push('p'); return 'b'; } }];
var withs = ['', '-', '<\xe9>', '\u0101', '[$&]', "$`|$'|$$|$1|$01|$<a>|$0|$", '$&\u0101', 12, -0, 1.5, NaN, null, undefined, true, 'w'.repeat(40), rope, { toString: function () { log.push('w'); return '$&'; } }, function () { log.push(arguments.length); return arguments[0] + '$&' + arguments[1]; }];
for (var k = 0; k < R; k++) texts.forEach(function (s, i) {
  whats.forEach(function (p, j) {
    // (With a collection at each allocation, R is 1: some of them.)
    if (R === 1 && (i + j) % 5 !== 1) return;
    var out = []; for (var w of withs) out.push(re(s, p, w)); for (var n = 0; n < 4; n++) out.push(show(sp(s, p)));
    print(i, j, escape(out.join('\n')));
  });
});
print(log.length);
for (var bad of [null, undefined, 1, true, {}, [1, 2], new String('a,b'), Symbol('q')]) for (var i = 0; i < 3; i++) for (var m of ['replace', 'split']) {
  try { print(show(String.prototype[m].call(bad, ',', '-'))); } catch (e) { print(e.name, e.message); }
  try { print(show('a,b'[m](bad, '-'))); } catch (e) { print(e.name, e.message); }
  try { print(show('a,b'.replace(',', bad))); } catch (e) { print(e.name, e.message); }
}
// A result is a new Array each time, and the methods of the prototypes are not read.
var a = sp('a,b', ','); a[0] = 'z'; a.push(1); print(show(a), show(sp('a,b', ',')), Object.getPrototypeOf(sp('a', ',')) === Array.prototype);
Object.defineProperty(String.prototype, Symbol.split, { get: function () { log.push('no'); return null; }, configurable: true }); String.prototype[Symbol.replace] = 1; Array.prototype[1] = 'proto';
for (var i = 0; i < 9; i++) print(show(sp('a,b', ',')), show(sp('ab', '')), re('a,b', ',', i)); print(log.length);
// `search` and `match` make a RegExp of the String, and it writes the static values. The builtins for a while, and then not.
function sm(s, p) { return [s.search(p), JSON.stringify(s.match(p)), RegExp.lastMatch, RegExp.$1, RegExp.leftContext].join('|'); }
var pats = ['b', '(b)(c)?', 'q', '', '^', '.$', '\\d', '(?<n>b)', '\u0100', undefined, null, 1, true], subjects = ['abc', '', rope, wide, 'a1null', 'undefined', 'true'];
function round() { subjects.forEach(function (s) { pats.forEach(function (p) { for (var i = 0; i < 3; i++) print(escape(sm(s, p))); }); }); }
round();
for (var bad of ['(', '[', '*', 'a**']) for (var i = 0; i < 3; i++) for (var m of ['search', 'match']) try { print('a'[m](bad)); } catch (e) { print(e.name, e.message); }
for (var b of [null, undefined, 1, Symbol('q')]) for (var m of ['search', 'match']) try { print(String.prototype[m].call(b, '1')); } catch (e) { print(e.name, e.message); }
var P = RegExp.prototype, old = { e: P.exec, s: P[Symbol.search], m: P[Symbol.match] };
P[Symbol.search] = function (s) { return 's' + this.source + this.lastIndex + s.length; }; print(sm('abc', 'b'), sm('abc', 'c'));
P[Symbol.search] = old.s; P[Symbol.match] = function (s) { return 'm' + this.source + s; }; print(sm('abc', 'b'), sm('abc', 'c'));
P[Symbol.match] = old.m; P.exec = function (s) { log.push('e'); return old.e.call(this, s + 'b'); }; round();
P.exec = old.e; round(); Object.defineProperty(P, 'flags', { get: function () { log.push('f'); return 'i'; } }); round(); print(log.length);
