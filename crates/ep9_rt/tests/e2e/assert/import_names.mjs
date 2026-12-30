// The functions of node:assert and node:assert/strict as names of an import.
// node: 24.22.1
// stress-every: 8
import assert, {
  Assert,
  AssertionError,
  deepEqual,
  deepStrictEqual,
  doesNotMatch,
  doesNotReject,
  doesNotThrow,
  equal,
  fail,
  ifError,
  match,
  notDeepEqual,
  notDeepStrictEqual,
  notEqual,
  notStrictEqual,
  ok,
  partialDeepStrictEqual,
  rejects,
  strict,
  strictEqual,
  throws,
} from 'node:assert';
import * as all from 'assert';
import strictMod, {
  Assert as SAssert,
  AssertionError as SAssertionError,
  deepEqual as sDeepEqual,
  deepStrictEqual as sDeepStrictEqual,
  doesNotMatch as sDoesNotMatch,
  doesNotReject as sDoesNotReject,
  doesNotThrow as sDoesNotThrow,
  equal as sEqual,
  fail as sFail,
  ifError as sIfError,
  match as sMatch,
  notDeepEqual as sNotDeepEqual,
  notDeepStrictEqual as sNotDeepStrictEqual,
  notEqual as sNotEqual,
  notStrictEqual as sNotStrictEqual,
  ok as sOk,
  partialDeepStrictEqual as sPartialDeepStrictEqual,
  rejects as sRejects,
  strict as sStrict,
  strictEqual as sStrictEqual,
  throws as sThrows,
} from 'node:assert/strict';
import * as allStrict from 'assert/strict';

const names = {
  AssertionError, ok, fail, equal, notEqual, deepEqual, notDeepEqual,
  deepStrictEqual, notDeepStrictEqual, strictEqual, notStrictEqual,
  partialDeepStrictEqual, match, doesNotMatch, throws, rejects,
  doesNotThrow, doesNotReject, ifError, strict, Assert,
};
for (const k in names) {
  console.log('assert', k, typeof names[k], names[k] === assert[k], names[k] === all[k]);
}
console.log('assert-extra', Object.keys(assert).filter((k) => k !== 'CallTracker' && !(k in all)).join() || 'all');

const sNames = {
  AssertionError: SAssertionError, ok: sOk, fail: sFail, equal: sEqual,
  notEqual: sNotEqual, deepEqual: sDeepEqual, notDeepEqual: sNotDeepEqual,
  deepStrictEqual: sDeepStrictEqual, notDeepStrictEqual: sNotDeepStrictEqual,
  strictEqual: sStrictEqual, notStrictEqual: sNotStrictEqual,
  partialDeepStrictEqual: sPartialDeepStrictEqual, match: sMatch,
  doesNotMatch: sDoesNotMatch, throws: sThrows, rejects: sRejects,
  doesNotThrow: sDoesNotThrow, doesNotReject: sDoesNotReject,
  ifError: sIfError, strict: sStrict, Assert: SAssert,
};
for (const k in sNames) {
  console.log('strict', k, typeof sNames[k], sNames[k] === strictMod[k], sNames[k] === allStrict[k]);
}
console.log('strict-extra', Object.keys(strictMod).filter((k) => k !== 'CallTracker' && !(k in allStrict)).join() || 'all');
