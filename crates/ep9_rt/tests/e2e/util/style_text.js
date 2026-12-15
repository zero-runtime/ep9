// util.styleText: the ANSI codes of inspect.colors (no colors on a stream that is not a TTY),
// hex colors, nested close codes, and node's argument checks.
const util = require('util');
const noValidate = { validateStream: false };
console.log(JSON.stringify(util.styleText('red', 'hi', noValidate)));
console.log(JSON.stringify(util.styleText(['bold', 'underline', 'red'], 'x', noValidate)));
console.log(JSON.stringify(util.styleText('none', 'plain', noValidate)));
console.log(JSON.stringify(util.styleText('#ff8800', 'hex', noValidate)), JSON.stringify(util.styleText('#0f0', 'short', noValidate)));
console.log(JSON.stringify(util.styleText(['#123456', 'italic'], 'mix', noValidate)));
const inner = util.styleText('red', 'inner', noValidate);
console.log(JSON.stringify(util.styleText('red', `a ${inner} b`, noValidate)));
const bold = util.styleText('bold', 'b', noValidate);
console.log(JSON.stringify(util.styleText('dim', `x ${bold} y`, noValidate)));
console.log(JSON.stringify(util.styleText('grey', 'alias', noValidate)), JSON.stringify(util.styleText('bgBlackBright', 'alias2', noValidate)));
console.log(JSON.stringify(util.styleText('red', 'not a tty')));
console.log(JSON.stringify(util.styleText(['red', 'bold'], 'not a tty')));
const fakeTTY = { isTTY: true, write() {}, on() {}, getColorDepth() { return 8; } };
console.log(JSON.stringify(util.styleText('green', 'tty', { stream: fakeTTY })));
const fakeMono = { isTTY: true, write() {}, on() {}, getColorDepth() { return 1; } };
console.log(JSON.stringify(util.styleText('green', 'mono', { stream: fakeMono })));
const tries = [
  () => util.styleText('nocolor', 'x'),
  () => util.styleText('red', 5),
  () => util.styleText('red', 'x', { stream: {} }),
  () => util.styleText('red', 'x', { validateStream: 'yes' }),
  () => util.styleText('#12', 'x'),
  () => util.styleText(['red', 'nope'], 'x', noValidate),
  () => util.styleText('red', 'x', 'opts'),
];
for (const t of tries) {
  try {
    console.log('no throw', JSON.stringify(t()));
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
