// Byte-for-byte comparison of >= 300 AssertionError messages against Node 24.22.1:
// diffs, colors/no colors, long texts, generatedMessage, source lines (including eval/vm),
// copyError, details, customInspect, addEllipsis, throws/rejects/match/ifError/fail.
// node: 24.22.1
// stress-every: 180
'use strict';

const assert = require('node:assert');
const util = require('node:util');
const vm = require('node:vm');

let count = 0;
const lines = [];

function record(tag, fn) {
  try {
    fn();
    lines.push(`${tag}: NO_THROW`);
  } catch (e) {
    count++;
    lines.push(JSON.stringify([
      tag,
      e.name,
      e.code ?? null,
      e.generatedMessage ?? null,
      e.operator ?? null,
      e.diff ?? null,
      e.message,
    ]));
  }
}

async function recordAsync(tag, fn) {
  try {
    await fn();
    lines.push(`${tag}: NO_THROW`);
  } catch (e) {
    count++;
    lines.push(JSON.stringify([
      tag,
      e.name,
      e.code ?? null,
      e.generatedMessage ?? null,
      e.operator ?? null,
      e.diff ?? null,
      e.message,
    ]));
  }
}

// Ensure deterministic non-colored start.
delete process.env.FORCE_COLOR;

// 1. strictEqual / notStrictEqual: short, stacked, indicator positions, +0/-0, objects, functions.
const strictPairs = [
  [1, 2], [0, -0], [-0, 0], [1, '1'], [true, false], [null, undefined],
  [1n, 1], [1n, 2n], [Symbol('a'), Symbol('a')], [Symbol.for('x'), Symbol.for('y')],
  ['a', 'b'], ['ab', 'ac'], ['abc', 'abd'], ['abcd', 'abce'],
  ['abcdef', 'abcdefg'], ['0123456789', '0123456780'],
  ['hello world!', 'hello World!'], ['same prefix diff', 'same prefix DIFF'],
  ['x'.repeat(20) + 'a', 'x'.repeat(20) + 'b'],
  ['x'.repeat(45), 'x'.repeat(44) + 'y'],
  ['x'.repeat(100), 'x'.repeat(99) + 'y'],
  ['line1\nline2', 'line1\nline3'],
  ['a\nb\nc\nd', 'a\nb\nx\nd'],
  [1234567890, 1234567891],
  [Infinity, -Infinity], [NaN, 0], [0, NaN],
  [{}, {}], [{ a: 1 }, { a: 1 }], [{ a: 1 }, { a: 2 }],
  [[1, 2], [1, 2]], [[1, 2], [1, 3]],
  [() => 1, () => 1], [function f() {}, function g() {}],
  [new Date(0), new Date(0)], [new Date(0), new Date(1)],
  [/a/g, /a/g], [/a/g, /a/i],
  [new Map([[1, 2]]), new Map([[1, 2]])],
  [new Set([1, 2]), new Set([1, 2])],
  [new Uint8Array([1, 2]), new Uint8Array([1, 2])],
  [Buffer.from('hi'), Buffer.from('hi')],
  [Object.create(null), Object.create(null)],
  ['0123456789😀', '0123456789😎'],
  ['a'.repeat(10) + '😀', 'a'.repeat(10) + 'b'],
  ['multi\n\nempty\nlines', 'multi\nempty\nlines'],
];
strictPairs.forEach(([a, b], i) => {
  record(`se_${i}`, () => assert.strictEqual(a, b));
});

const notStrictVals = [
  0, -0, 1, 12345, 123456, 1234567, 'a', 'abc', 'abcdef', 'hello world',
  true, false, null, undefined, NaN, 1n, 123456n, Symbol('s'),
  {}, { a: 1, b: 2 }, [1, 2, 3], () => {}, function named() {},
  Array.from({ length: 60 }, (_, i) => i),
];
notStrictVals.forEach((v, i) => {
  record(`nse_${i}`, () => assert.notStrictEqual(v, v));
});

// 2. equal / notEqual
const eqPairs = [
  [1, 2], [1, '2'], [true, 2], [null, 0], [undefined, 0], [NaN, 1],
  ['short', 'other'], ['a'.repeat(600), 'b'.repeat(600)],
  [{ a: 1 }, { a: 1 }], [1n, 2n], [Symbol('a'), Symbol('b')],
];
eqPairs.forEach(([a, b], i) => record(`eq_${i}`, () => assert.equal(a, b)));

const neqPairs = [
  [1, 1], [1, '1'], [0, -0], [null, undefined], [NaN, NaN], [true, 1],
  ['x'.repeat(600), 'x'.repeat(600)], [1n, 1],
];
neqPairs.forEach(([a, b], i) => record(`neq_${i}`, () => assert.notEqual(a, b)));

// 3. deepEqual / notDeepEqual (short, equal inspect > 1024, unequal inspect > 512, diff: 'full')
const dePairs = [
  [{ a: 1 }, { a: 2 }],
  [{ a: 1 }, { b: 1 }],
  [[1, 2], [1, 3]],
  [{ long: 'a'.repeat(600) }, { long: 'b'.repeat(600) }],
  [new Set([1, 2]), new Set([1, 3])],
  [new Map([['a', 1]]), new Map([['a', 2]])],
  [new Date(0), new Date(1)],
  [/abc/i, /abc/g],
];
dePairs.forEach(([a, b], i) => record(`de_${i}`, () => assert.deepEqual(a, b)));

const ndePairs = [
  [{ a: 1 }, { a: '1' }],
  [{ a: 1 }, { a: 1 }],
  [[1, 2], ['1', '2']],
  [{ long: 'a'.repeat(1100) }, { long: 'a'.repeat(1100) }],
  [{ long: 'a'.repeat(600) }, { long: 'a'.repeat(600), extra: undefined }],
  [new Set([1, 2]), new Set([1, 2])],
];
ndePairs.forEach(([a, b], i) => record(`nde_${i}`, () => assert.notDeepEqual(a, b)));

// 4. deepStrictEqual / notDeepStrictEqual / partialDeepStrictEqual (Myers diff collapse thresholds)
function makeObj(n, changes = {}) {
  const o = {};
  for (let i = 0; i < n; i++) {
    o[`k${String(i).padStart(2, '0')}`] = i in changes ? changes[i] : i;
  }
  return o;
}

// Collapse thresholds: 4, 5, 6 (+1), 7 (+2), 8 (+3 -> ellipsis + Skipped lines), 20.
for (const gap of [1, 4, 5, 6, 7, 8, 9, 15]) {
  const a = makeObj(gap + 3, { 0: 'A', [gap + 2]: 'Z' });
  const b = makeObj(gap + 3, { 0: 'B', [gap + 2]: 'W' });
  record(`dse_gap_${gap}`, () => assert.deepStrictEqual(a, b));
  record(`pdse_gap_${gap}`, () => assert.partialDeepStrictEqual(a, b));
}

// Comma disparity & nested structures
const dseCases = [
  [{ a: 1 }, { a: 1, b: 2 }],
  [{ a: 1, b: 2 }, { a: 1 }],
  [{ a: 1, b: { c: 2, d: 3 } }, { a: 1, b: { c: 2, d: 4 } }],
  [[1, 2, 3], [1, 2, 3, 4]],
  [[1, , 3], [1, undefined, 3]],
  [new Map([[{ a: 1 }, 2]]), new Map([[{ a: 1 }, 3]])],
  [new Set([{ a: 1 }, { b: 2 }]), new Set([{ a: 1 }, { b: 3 }])],
  [new Uint8Array([1, 2, 3]), new Uint8Array([1, 2, 4])],
  [new Int32Array([1, 2]), new Uint32Array([1, 2])],
  [new Number(1), new Number(2)],
  [new String('a'), new String('b')],
  [Object(Symbol('a')), Object(Symbol('b'))],
  [Object.assign(new Error('a'), { code: 1 }), Object.assign(new Error('a'), { code: 2 })],
  [new Error('a', { cause: new Error('c1') }), new Error('a', { cause: new Error('c2') })],
  [new Error('a'), new TypeError('a')],
  [new Error('same'), Object.assign(new Error('same'), { extra: 1 })],
  [{ [Symbol('s')]: 1 }, { [Symbol('s')]: 2 }],
  [{ a: 1 }, Object.assign(Object.create(null), { a: 1 })],
  [new Int32Array([1, 2, 3]), new Int32Array([1, 2, 4])],
];
dseCases.forEach(([a, b], i) => {
  record(`dse_${i}`, () => assert.deepStrictEqual(a, b));
  record(`pdse_${i}`, () => assert.partialDeepStrictEqual(a, b));
});

const ndseVals = [
  { a: 1 },
  [1, 2, 3],
  makeObj(55),
  'x',
  'abcdef',
  123456,
  new Map([[1, 2]]),
  new Set([1, 2]),
];
ndseVals.forEach((v, i) => record(`ndse_${i}`, () => assert.notDeepStrictEqual(v, v)));

// 5. diff: 'full' vs 'simple' via Assert instance
const fullAssert = new assert.Assert({ diff: 'full', strict: false });
const big60 = Array.from({ length: 60 }, (_, i) => i);
const big60b = big60.slice(); big60b[30] = 'x';
record('full_se_same_shape', () => fullAssert.strictEqual(big60, big60.slice()));
record('simple_se_same_shape', () => assert.strictEqual(big60, big60.slice()));
record('full_ndse_60', () => fullAssert.notDeepStrictEqual(big60, big60));
record('simple_ndse_60', () => assert.notDeepStrictEqual(big60, big60));
record('full_de_long', () => fullAssert.deepEqual('a'.repeat(600), 'b'.repeat(600)));
record('simple_de_long', () => assert.deepEqual('a'.repeat(600), 'b'.repeat(600)));
record('full_nde_long', () => fullAssert.notDeepEqual('a'.repeat(1100), 'a'.repeat(1100)));
record('simple_nde_long', () => assert.notDeepEqual('a'.repeat(1100), 'a'.repeat(1100)));

// 6. Colored output (FORCE_COLOR=1) + late toggle behavior with custom vs generated message
process.env.FORCE_COLOR = '1';
record('color_se_short', () => assert.strictEqual('a', 'b'));
record('color_se_long', () => assert.strictEqual('hello world, hi', 'hello World, hi'));
record('color_se_emoji', () => assert.strictEqual('0123456789😀', '0123456789😎'));
record('color_se_emoji2', () => assert.strictEqual('a'.repeat(10) + '😀', 'a'.repeat(10) + 'b'));
record('color_se_num', () => assert.strictEqual(1234567890, 1234567891));
record('color_se_zero', () => assert.strictEqual(0, -0));
record('color_dse_arr', () => assert.deepStrictEqual([1, 2], [1, 3]));
record('color_pdse_arr', () => assert.partialDeepStrictEqual([1, 2, 3], [1, 4]));
record('color_dse_gap8', () => assert.deepStrictEqual(makeObj(11, { 0: 'A', 10: 'Z' }), makeObj(11, { 0: 'B', 10: 'W' })));
record('color_ndse_60', () => assert.notDeepStrictEqual(big60, big60));
record('color_custom_msg_dse', () => assert.deepStrictEqual([1, 2], [1, 3], 'my custom'));
// Delete FORCE_COLOR: custom message does NOT refresh colors (retains colored state from last null-message call!)
delete process.env.FORCE_COLOR;
record('color_sticky_custom', () => assert.deepStrictEqual([1, 2], [1, 3], 'sticky colored'));
// Next null-message call refreshes colors back to off!
record('color_reset_gen', () => assert.deepStrictEqual([1, 2], [1, 3]));
record('color_after_reset_custom', () => assert.deepStrictEqual([1, 2], [1, 3], 'now plain'));
// Late FORCE_COLOR=1 before custom message does NOT turn on colors until a null-message call!
process.env.FORCE_COLOR = '1';
record('color_late_custom_stays_plain', () => assert.strictEqual('hello world, hi', 'hello World, hi', 'stays plain'));
delete process.env.FORCE_COLOR;

// Various FORCE_COLOR values
for (const fc of ['', '0', '1', '2', '3', 'true', 'false', 'invalid']) {
  process.env.FORCE_COLOR = fc;
  record(`fc_${fc}`, () => assert.strictEqual('hello world, hi', 'hello World, hi'));
}
delete process.env.FORCE_COLOR;

// 7. AssertionError direct constructor edge cases
const aeCases = [
  { message: 'custom' },
  { message: '', operator: 'strictEqual', actual: 1, expected: 2 },
  { message: 0, operator: 'deepStrictEqual', actual: { a: 1 }, expected: { a: 2 } },
  { message: false, operator: 'strictEqual', actual: 1, expected: 2 },
  { message: 123, operator: '==' },
  { message: { toString() { return 'obj-msg'; } }, operator: 'strictEqual', actual: 1, expected: 2 },
  { message: 'with-diff', operator: 'strictEqual', actual: 'hello world!!', expected: 'hello World!!' },
  { message: 'with-diff', operator: 'partialDeepStrictEqual', actual: { a: 1 }, expected: { b: 2 } },
  { actual: 1, expected: 2, operator: '===' },
  { actual: 1, expected: 2, operator: undefined },
  { actual: 1, expected: 2, operator: null },
  { actual: 1, expected: 2, operator: 42 },
  { actual: 1, expected: 2, operator: 'strictEqual', diff: null },
  { actual: 1, expected: 2, operator: 'strictEqual', diff: 'other' },
  { actual: 1, expected: 2, operator: 'strictEqual', diff: 'full' },
  {
    message: 'multi',
    details: [
      { message: 'm0', actual: 1, expected: 2, operator: '==', stack: 's0' },
      { message: 'm1', actual: 3, expected: 4, operator: '===', stack: 's1' },
    ],
  },
  {
    actual: Object.assign(new Error('e1'), { extra: 1 }),
    expected: Object.assign(new Error('e2'), { extra: 2 }),
    operator: 'deepStrictEqual',
  },
  {
    actual: new Error('e1', { cause: new TypeError('c1') }),
    expected: new Error('e1', { cause: new RangeError('c2') }),
    operator: 'deepStrictEqual',
  },
  {
    actual: new Error('e1', { cause: 'str1' }),
    expected: new Error('e1', { cause: 'str2' }),
    operator: 'deepStrictEqual',
  },
];
aeCases.forEach((opts, i) => {
  record(`ae_${i}`, () => { throw new assert.AssertionError(opts); });
});

// toString & customInspect & addEllipsis
for (const [tag, opts] of [
  ['insp_short', { actual: 'abc', expected: 'def', operator: 'strictEqual' }],
  ['insp_512', { actual: 'a'.repeat(512), expected: 'b'.repeat(512), operator: '==' }],
  ['insp_515', { actual: 'a'.repeat(512) + 'XYZ', expected: 'b'.repeat(512) + '123', operator: '==' }],
  ['insp_10lines', { actual: Array.from({ length: 10 }, (_, i) => `L${i}`).join('\n'), expected: 'x', operator: '==' }],
  ['insp_11lines', { actual: Array.from({ length: 11 }, (_, i) => `L${i}`).join('\n'), expected: 'x', operator: '==' }],
  ['insp_15lines', { actual: Array.from({ length: 15 }, (_, i) => `L${i}`).join('\n'), expected: 'x', operator: '==' }],
  ['insp_details', { message: 'd', details: [{ message: 'm', actual: 1, expected: 2, operator: '==', stack: 'st' }] }],
]) {
  const e = new assert.AssertionError(opts);
  count++;
  lines.push(JSON.stringify([tag, e.toString(), util.inspect(e).replace(/\n    at .*/g, '')]));
}

// 8. ok / strict source expression (including eval, vm, control chars, operators, semicolons)
const f0 = 0;
const s0 = '';
record('ok_empty', () => assert.ok());
record('ok_assert_empty', () => assert());
record('ok_false', () => assert(false));
record('ok_var', () => assert.ok(f0));
record('ok_str', () => assert.strict(s0));
record('ok_bracket', () => assert['ok'](f0));
record('ok_optchain', () => assert?.ok(f0));
record('ok_semi', () => assert.ok((() => { return 0; })()));
record('ok_ctrl', () => assert.ok('\x01\x08\x0c\x1b' === 'x'));
record('ok_custom_str', () => assert.ok(false, 'nope'));
record('ok_custom_zero', () => assert.ok(false, 0));
record('ok_custom_null', () => assert.ok(false, null));
record('ok_custom_err', () => assert.ok(false, new TypeError('my-err')));
record('ok_eval', () => eval('assert(false)'));
record('ok_eval_expr', () => eval('assert.ok(1 === 2)'));
record('ok_vm', () => vm.runInNewContext('assert(0)', { assert }));
record('ok_vm_expr', () => vm.runInNewContext('assert.strict(1 > 2)', { assert }));

// 9. throws / doesNotThrow / match / doesNotMatch / ifError / fail
const boom = (e) => () => { throw e; };
class MyErr extends Error {}
const vmErr = vm.runInNewContext('new TypeError("cross")');

const throwCases = [
  ['none', [() => {}]],
  ['none_ctor', [() => {}, TypeError]],
  ['none_ctor_msg', [() => {}, TypeError, 'expected it']],
  ['none_msg', [() => {}, 'expected it']],
  ['re_fail', [boom(new Error('abc')), /xyz/]],
  ['re_fail_msg', [boom(new Error('abc')), /xyz/, 're msg']],
  ['prim_obj', [boom(42), { code: 1 }]],
  ['prim_obj_msg', [boom('hi'), { code: 1 }, 'prim msg']],
  ['empty_obj', [boom(new Error('x')), {}]],
  ['obj_mismatch', [boom(Object.assign(new Error('abc'), { code: 'E1' })), { code: 'E2', message: /abc/ }]],
  ['obj_missing_key', [boom(new Error('abc')), { missing: 1 }]],
  ['obj_msg', [boom(new Error('abc')), { message: 'def' }, 'custom obj']],
  ['err_obj', [boom(new Error('abc')), new Error('def')]],
  ['ctor_mismatch', [boom(new TypeError('t')), RangeError]],
  ['ctor_same_name_diff_proto', [boom(vmErr), TypeError]],
  ['ctor_non_err_actual', [boom({ a: 1 }), TypeError]],
  ['ctor_empty_msg', [boom(new TypeError()), RangeError]],
  ['ctor_subclass', [boom(new Error('plain')), MyErr]],
  ['fn_named_false', [boom(new Error('e')), function checkErr() { return false; }]],
  ['fn_anon_nonbool', [boom(new Error('e')), () => 'nope']],
  ['fn_non_err_actual', [boom(123), function myVal() { return 0; }]],
  ['fn_custom_msg', [boom(123), () => false, 'fn msg']],
  ['ambiguous_err_msg', [boom(new Error('same')), 'same']],
  ['ambiguous_prim', [boom('same'), 'same']],
  ['str_with_3args', [boom(new Error('a')), 'errStr', 'msgStr']],
  ['bad_error_arg', [boom(new Error('a')), 123]],
  ['non_fn', ['not-a-fn']],
  ['arrow_fn_validator', [boom(new Error('a')), (e) => e.message === 'b']],
];
for (const [k, a] of throwCases) {
  record(`throws_${k}`, () => assert.throws(...a));
}

const dntCases = [
  ['any', [boom(new Error('unwanted'))]],
  ['any_msg', [boom(new Error('unwanted')), 'no throw pls']],
  ['re_match', [boom(new Error('unwanted')), /unwanted/]],
  ['re_nomatch', [boom(new Error('unwanted')), /other/]],
  ['ctor_match', [boom(new TypeError('t')), TypeError]],
  ['ctor_nomatch', [boom(new TypeError('t')), RangeError]],
  ['fn_match', [boom(new Error('x')), () => true]],
  ['fn_nomatch', [boom(new Error('x')), () => false]],
  ['bad_expected', [boom(new Error('x')), 123]],
  ['throw_null', [boom(null)]],
  ['throw_undef', [boom(undefined)]],
  ['non_fn', [123]],
];
for (const [k, a] of dntCases) {
  record(`dnt_${k}`, () => assert.doesNotThrow(...a));
}

const matchCases = [
  ['m_fail', () => assert.match('hello', /world/)],
  ['m_fail_msg', () => assert.match('hello', /world/, 'bad match')],
  ['m_fail_err', () => assert.match('hello', /world/, new RangeError('r'))],
  ['m_non_str_num', () => assert.match(123, /123/)],
  ['m_non_str_obj', () => assert.match({ a: 1 }, /a/)],
  ['m_non_str_null', () => assert.match(null, /null/)],
  ['m_non_re', () => assert.match('abc', 'abc')],
  ['dnm_fail', () => assert.doesNotMatch('hello', /ell/)],
  ['dnm_fail_msg', () => assert.doesNotMatch('hello', /ell/, 'should not')],
  ['dnm_non_str', () => assert.doesNotMatch(123, /x/)],
  ['dnm_non_re', () => assert.doesNotMatch('abc', 42)],
];
for (const [k, f] of matchCases) record(k, f);

const ifErrCases = [
  ['num', 0],
  ['str', 'boom'],
  ['bool', false],
  ['err', new Error('failed')],
  ['err_empty', new TypeError()],
  ['obj_empty_msg_no_ctor', Object.assign(Object.create(null), { message: '' })],
  ['obj_empty_msg_ctor', { message: '', constructor: { name: 'Custom' } }],
  ['obj_msg', { message: 'hello' }],
  ['obj_non_str_msg', { message: 123 }],
  ['fn', function myFn() {}],
  ['sym', Symbol('x')],
];
for (const [k, v] of ifErrCases) record(`ifErr_${k}`, () => assert.ifError(v));

const failCases = [
  ['empty', () => assert.fail()],
  ['undef', () => assert.fail(undefined)],
  ['null', () => assert.fail(null)],
  ['str', () => assert.fail('reason')],
  ['num', () => assert.fail(42)],
  ['err', () => assert.fail(new TypeError('own'))],
  ['two', () => assert.fail(1, 2)],
  ['three', () => assert.fail(1, 2, 'msg')],
  ['four', () => assert.fail(1, 2, undefined, '<')],
  ['four_msg', () => assert.fail(1, 2, 'msg', '<')],
];
for (const [k, f] of failCases) record(`fail_${k}`, f);

// Missing args across all 2-arg methods
for (const m of [
  'equal', 'notEqual', 'deepEqual', 'notDeepEqual',
  'deepStrictEqual', 'notDeepStrictEqual', 'strictEqual', 'notStrictEqual',
  'partialDeepStrictEqual',
]) {
  record(`miss0_${m}`, () => assert[m]());
  record(`miss1_${m}`, () => assert[m](1));
}

// 10. rejects / doesNotReject
(async () => {
  await recordAsync('rej_resolved', () => assert.rejects(Promise.resolve(1)));
  await recordAsync('rej_resolved_ctor', () => assert.rejects(async () => {}, TypeError));
  await recordAsync('rej_resolved_msg', () => assert.rejects(Promise.resolve(), TypeError, 'missing rej'));
  await recordAsync('rej_bad_arg', () => assert.rejects(123));
  await recordAsync('rej_bad_ret', () => assert.rejects(() => 42));
  await recordAsync('rej_bad_thenable', () => assert.rejects({ then() {} }));
  await recordAsync('rej_mismatch_re', () => assert.rejects(Promise.reject(new Error('abc')), /xyz/));
  await recordAsync('rej_mismatch_obj', () => assert.rejects(Promise.reject(new Error('abc')), { message: 'def' }));
  await recordAsync('rej_mismatch_ctor', () => assert.rejects(Promise.reject(new TypeError('t')), RangeError));
  await recordAsync('rej_mismatch_fn', () => assert.rejects(Promise.reject(new Error('e')), () => 'bad'));
  await recordAsync('rej_sync_throw', () => assert.rejects(() => { throw new Error('sync'); }));
  await recordAsync('rej_ambiguous', () => assert.rejects(Promise.reject(new Error('dup')), 'dup'));

  await recordAsync('dnr_rejected', () => assert.doesNotReject(Promise.reject(new Error('nope'))));
  await recordAsync('dnr_rejected_msg', () => assert.doesNotReject(Promise.reject(new Error('nope')), 'custom'));
  await recordAsync('dnr_re_match', () => assert.doesNotReject(Promise.reject(new Error('nope')), /nope/));
  await recordAsync('dnr_re_nomatch', () => assert.doesNotReject(Promise.reject(new Error('nope')), /other/));
  await recordAsync('dnr_bad_arg', () => assert.doesNotReject('str'));
  await recordAsync('dnr_bad_ret', () => assert.doesNotReject(() => new Map()));
  await recordAsync('dnr_sync_throw', () => assert.doesNotReject(() => { throw new RangeError('s'); }));

  assert.ok(count >= 300, `expected >= 300 messages, got ${count}`);
  console.log('TOTAL_MESSAGES', count);
  for (const line of lines) console.log(line);
})();
