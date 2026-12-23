var log = [], rope = 'abcdefghij' + 'klmnop' + print.length, slice = 'xx0123456789abcdefghijklm'.substring(2, 22), two = '\u0100b\ud83c\udca1c\udca1\ud83c', emo = '\ud83c\udca1\ud83c\udcb1';
var strs = ['A', 'abc', '', 'aBc', '\xe9t\xc9', 'mixed Case 123', slice, two, emo, 'i\u0130\xdf', 'x'.repeat(100), 'x'.repeat(100) + 'Y'], at = [0, 1, 2, -1, 3, 4, 5, 99, 1.5, '1', undefined, NaN, 2147483647, -2147483648];
function cp(s, i) { return s.codePointAt(i); } function ch(s, i) { return s.charAt(i); } function lo(s) { return s.toLowerCase(); } function up(s) { return s.toUpperCase(); }
for (var k = 0; k < R; k++) { var out = []; for (var s of strs) { for (var i of at) out.push(cp(s, i), ch(s, i), s.charCodeAt(i)); out.push(lo(s), up(s), lo(s) === s, up(s) === s); } }
print(escape(out.join('|')));
print(cp(rope, 12), ch('abcdefghij' + 'klmnop' + k, 12), lo('ABCDEFGHIJ' + 'klmnop' + k), up('abcdefghijkl' + 'mnop' + k), 'a'.codePointAt(), 'a'.charAt(), emo.codePointAt(0, 1), 'aB'.toLowerCase(1));
for (var u of [0, 65, 97, 127, 128, 255, 256, 0xd83c, 65535, 65536 + 66, -1, -65471, 65.9, '67', null, undefined, NaN, { valueOf: function () { log.push('u'); return 68; } }]) { var c = String.fromCharCode(u), d = String.fromCharCode(u); print(c.length, c.charCodeAt(0), c === d, c.charAt(0) === c); }
var str = String; for (var x of [0, -0, 1, 1.5, 1e21, 5e-324, NaN, -7, 123456789, 'text', rope, true, null, undefined, Symbol('q'), 12n, [1, [2]], { toString: function () { log.push('t'); return 'o'; } }]) print(String(x), str(x) === String(x), typeof str(x));
for (var i = 0, n = 0; i < 700; i++) n += String(i * 7).length + String.fromCharCode(i & 1023).length; print(n, String(), String(1, 2), log.join());
for (var bad of [null, undefined, Symbol()]) for (var f of ['codePointAt', 'charAt', 'toLowerCase']) try { print(String.prototype[f].call(bad, 0)); } catch (e) { print(e.name, e.message); }
print(String.prototype.codePointAt.call(75, 1), String.prototype.charAt.call(true, 1), String.prototype.toUpperCase.call([1, 'a'])); try { String(Object.create(null)); } catch (e) { print(e.name); }
