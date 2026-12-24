// Lone surrogates in shown strings, next to U+FFFE, which stands as it is, and cut by maxStringLength.
const { inspect } = require('util');
const texts = ['\ufffe\ud800', '\ud800\ufffe', '\ufffe', '\ufffefffe', '\ufffed800', '\ud800fffe', '\\ufffe\ud800', 'a\ud800b', '\udc00\ud800', '\u{1f600}\ud83d', 'a\ufffd\ud800', '\ud800\n\ufffe'];
for (const t of texts) {
  console.log([t]);
  console.log({ [t]: 1 });
  console.log(new Map([[t, Object(t)]]));
  for (let n = 0; n < 5; n++) console.log(inspect(t, { maxStringLength: n }), inspect([t], { maxStringLength: n }));
}
console.log(inspect('ab\u{1f600}\ufffe', { maxStringLength: 3 }), inspect('\ufffe\u{1f600}', { maxStringLength: 2 }));
console.log(inspect('\ud800'.repeat(20) + '\n' + '\ufffe'.repeat(20) + '\n\udc00', { breakLength: 20 }));
console.log(['\ufffe\ud800'.repeat(6000)]);
