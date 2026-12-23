var RP = RegExp.prototype, log = [], rope = 'abc,def' + ',ghij' + print.length, wide = 'ab\u0100c,\ud83d\ude00b,\ud83dx';
function show(x) { return x === null || typeof x !== 'object' ? String(x) : JSON.stringify(x) + x.index + '|' + x.input + '|' + JSON.stringify(x.groups) + '|' + Object.keys(x); }
function st() { return [RegExp.$1, RegExp.$9, RegExp.lastMatch, RegExp.lastParen, RegExp.leftContext, RegExp.rightContext, RegExp.input].join('~'); }
function te(r, s) { return r.test(s); } function ex(r, s) { return r.exec(s); } function ma(s, r) { return s.match(r); } function se(s, r) { return s.search(r); }
function re(s, r, w) { return s.replace(r, w); } function sp(s, r) { return s.split(r); }
var texts = ['', 'a', 'abc', 'xbcb,b', rope, 'x'.repeat(70) + 'b,' + 'y'.repeat(70) + 'b', wide, new String('abc'), 12, null, undefined, { toString: function () { log.push('s'); return 'b,b'; } }];
for (var k = 0; k < R; k++) for (var src of ['b', '', '(b)(c)?', '(?<one>b)|(?<two>,)', '(?<two>x)|(?<one>.)', ',', '^', '$', '[^]', '(?<=b).', '(a)(b)?(c)?(d)?(e)?(f)?(g)?(h)?(i)?(j)?(k)?(l)?(m)?(n)?(o)?(p)?(q)?', 'b(?!c)|\\ud83d'])
  for (var f of ['', 'g', 'y', 'gy', 'gi', 'u', 'gu', 'd', 'gd', 'gv', 'm']) {
    // (With a collection at each allocation, R is 1: some of them.)
    if (R === 1 && (src.length + 3 * f.length) % 8 !== 1) continue;
    var r = new RegExp(src, f), out = [];
    for (var s of texts) for (var at of [0, 2]) {
      r.lastIndex = at; out.push(te(r, s), r.lastIndex); out.push(show(ex(r, s)), r.lastIndex, st());
      if (s === null || s === undefined) continue;
      s = typeof s === 'object' ? s : String(s);
      if (typeof s === 'string') out.push(show(ma(s, r)), r.lastIndex, se(s, r), r.lastIndex, show(sp(s, r)), r.lastIndex, re(s, r, ''), r.lastIndex, re(s, r, '<\xe9>'), r.lastIndex, re(s, r, '\u0101'), re(s, r, '[$&$1]'), r.lastIndex, re(s, r, "$$1$2$<one>$`$'$11$09$"), st());
    }
    print(src, f, escape(out.join('\n')));
  }
print(log.length);
// A `lastIndex` that is no small number, or cannot be written.
for (var li of [-1, 1.5, '1', null, undefined, 4294967296, { valueOf: function () { log.push('li'); return 1; } }]) for (var f of ['', 'g', 'y']) for (var op of [te, ex]) { var r = new RegExp('b', f); op(r, 'abb'); r.lastIndex = li; print(show(op(r, 'abb')), typeof r.lastIndex, String(r.lastIndex)); }
var ice = Object.freeze(/b/g), cold = /b/y; Object.defineProperty(cold, 'lastIndex', { writable: false, value: 1 });
for (var i = 0; i < 9; i++) for (var r of [ice, cold]) for (var op of [te, ex]) for (var s of ['b', 'x', 'ab']) try { print(show(op(r, s)), r.lastIndex); } catch (e) { print(e.name, r.lastIndex); }
for (var i = 0; i < 9; i++) for (var r of [ice, cold]) for (var op of [ma, se, sp, function (s, r) { return re(s, r, '-'); }]) for (var s of ['b', 'x', 'ab']) try { print(show(op(s, r)), r.lastIndex); } catch (e) { print(e.name, r.lastIndex); }
// No RegExp, and no string.
for (var bad of [null, undefined, 1, 'b', {}, RP, [], Symbol('q'), 5n]) for (var i = 0; i < 3; i++) {
  try { print(RP.test.call(bad, 'b')); } catch (e) { print(e.name, e.message); } try { print(show(RP.exec.call(bad, 'b'))); } catch (e) { print(e.name, e.message); }
  for (var op of [ma, se, sp, re]) { try { print(show(op('abc', bad))); } catch (e) { print(e.name, e.message); } try { print(show(op(bad, /b/))); } catch (e) { print(e.name, e.message); } }
  for (var m of ['match', 'search', 'split', 'replace']) try { print(show(String.prototype[m].call(bad, /b/, '-'))); } catch (e) { print(e.name, e.message); }
}
// The rest of the arguments, `compile` in the middle, and the results as other code uses them.
var r = /b/g; for (var i = 0; i < 20; i++) { print('abcb'.split(/b/, i & 3), 'abcb'.replace(r), 'abcb'.replace(r, 'x', 1), r.test(), r.exec(), 'abc'.match(), 'abc'.search(), 'a,b'.split()); if (i === 10) { r.compile('(c)', 'y'); r.lastIndex = 2; } }
var a = ex(/(b)(x)?/, 'abc'); a.push('more'); a.index = 'i'; a.groups = 4; print(show(a), a.length, 2 in a, show(ex(/(b)(x)?/, 'abc')));
var g = ex(/(?<n>b)/, 'abc').groups; print(Object.getPrototypeOf(g), JSON.stringify(Object.getOwnPropertyDescriptor(g, 'n'))); g.n = 7; g.m = 8; delete g.n; for (var i = 0; i < 5; i++) print(JSON.stringify(ex(/(?<n>b)/, 'abc').groups));
