// The message of a failed assert.ok(): the expression from the source line of the call.
// node: 24.22.1
// stress-every: 35
'use strict';
const assert = require('assert'); const a = { b: { assert } }; const x = 0, y = 5;
const t = (f) => { try { f(); console.log('no'); } catch (e) { console.log(JSON.stringify([e.name, e.code, e.message, e.generatedMessage, e.actual, e.expected, e.operator])); } };
t(() => assert(false)); t(() => assert.ok(x)); t(() => { assert.ok(x === y, undefined); }); t(() => assert(x, 'msg'));
t(() => assert.ok(typeof 123 === 'string')); t(() => { assert['ok'](x) }); t(() => assert?.ok(x)); t(() => a.b.assert.ok((x), (1, 2) && 3)); t(() => a.b.assert(x));
t(() => assert.ok(((a) => { return a; })(0))); t(() => assert.ok(")" === '(' || /\)/.test('('))); t(() => assert.ok(`)${(x)}` === ')')); t(() => { assert . ok ( x ) ; });
t(() => assert.ok(
  x === 1,
));
t(() => assert.ok(`
` === 1));
t(() => assert.ok(/* ) */ x // )
));
t(() => assert.ok()); t(() => assert()); t(() => assert.strict(false)); t(() => assert.strict.ok(0)); t(() => a['b']['assert'].ok(x)); t(() => assert.ok.call(null, x)); t(() => assert.ok.apply(null, [x])); t(() => [0].forEach(assert)); t(() => assert(x, null)); t(() => assert(x, new TypeError('own')));
t(() => assert.ok(0 / 1 / 2)); t(() => assert.ok("\u00e9\u{1F600}" === 1)); t(() => assert.ok(x) || assert.ok(1)); t(() => { if (x || assert.ok(x)) { } }); t(() => { module.q = assert; module.q.ok(x); });
	t(() => assert.ok(x,	1 && 0,	'z') );  t(() => assert.ok('\x07\x01' === 1)); t(() => assert.equal(1, 2)); t(() => assert.ok(function ok() { return ok === 1; }())); t(() => { const { ok } = assert; ok(x); }); t(() => { const s = assert.strict; s(x); });
// Calls on the first line of a CommonJS file, and one that fails many times.
const first = require('./lib/first_line.js'); console.log(first.top); for (const f of first) t(f);
{ let n = 0; for (let i = 0; i < 40; i++) try { assert.ok(i < 0); } catch (e) { n += e.message.length; } console.log(n); }
