// node:url domainToASCII and domainToUnicode (research 38 phase U4b): node's binding sets the
// domain as the hostname of the URL ws://x (a special scheme) and reads the hostname back ("" when
// the setter refuses it); domainToUnicode then runs IDNA ToUnicode on it. So the host rules of the
// URL Standard apply: the setter cuts at / ? # and \, a : outside [...] fails, IPv4 and IPv6 are
// serialized, percent-escapes are decoded first. ERR_MISSING_ARGS for no argument; any other
// value is converted with `${domain}`.
'use strict';
const { domainToASCII, domainToUnicode } = require('url');

// JSON text with every code unit above 0x7E as \uXXXX (an ASCII .out file).
const show = (s) => JSON.stringify(s).replace(/[\u007f-\uffff]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
const rows = [
  'example.com', 'EXAMPLE.Com', 'example.com.', '', ' ', 'a b', 'a:80', '[::1]', '[::1]:80',
  '1.2.3.4', '0x7f.1', '0300.0250.0.1', '4294967295', '4294967296', '1.2.3.4.5', '[1:2::3]',
  '[0:0:0:0:0:ffff:7f00:1]', 'a/b', 'a?b', 'a#b', 'a\\b', '%41%42', '%zz', 'a%2Fb', 'a\tb',
  'a\nb', '\u0000', 'a\u0000b', 'a<b', 'a^b', 'a|b', '.', '..', 'a..b', '.a', 'a.', 'x'.repeat(64),
  'fa\u00df.example', '\u00df', '\u0131\u00edd', 'xn--d-iga7r', 'xn--zca', 'xn--', 'xn--a', 'xn--abc-',
  'XN--ZCA', 'A\u0300',
  '\u00e0.\u05d0\u0308', 'a\u200cb', 'a\u094d\u200cb', '\u2163.example', '\uff21.example',
  'example\u3002com', '\u{1F600}.example', 'a\ud800b', '\udc00', '\u{1F1E6}\u{1F1E8}', 'xn--ls8h',
  'xn--fa-hia.example', 'xn--mgbaal8b0b9b2b.example', '\u0644\u0627.example', 'a\u2028b',
];
for (const d of rows) {
  print(show(d), '->', show(domainToASCII(d)), show(domainToUnicode(d)));
}

// The argument conversion (node: `${domain}`), and no argument.
print('undefined', show(domainToASCII(undefined)), show(domainToUnicode(undefined)));
print('null', show(domainToASCII(null)), show(domainToUnicode(null)));
print('number', show(domainToASCII(1.5)), show(domainToASCII(0x7f000001)));
print('object', show(domainToASCII({ toString() { return 'Example.ORG'; } })));
print('array', show(domainToUnicode(['xn--zca', 'b'])));
for (const f of [domainToASCII, domainToUnicode]) {
  try {
    f();
  } catch (e) {
    print(f.name, e.name, e.code, e.message, Object.keys(e).join());
  }
  try {
    f(Symbol('s'));
  } catch (e) {
    print(f.name, 'symbol', e.name);
  }
  print(f.name, 'length', f.length, 'extra', show(f('a.example', 'ignored')));
}
