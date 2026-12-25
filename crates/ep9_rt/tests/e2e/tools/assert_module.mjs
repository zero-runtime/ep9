// node:assert in an ES module: the named exports, assert/strict, and the source line of a file: URL.
// node: 24.22.1
// stress-every: 9
import assert, { strictEqual, ok, AssertionError } from 'node:assert';
import strict, { deepEqual } from 'node:assert/strict';
const t = (f) => { try { f(); console.log('no'); } catch (e) { console.log(e instanceof AssertionError, e.message); } };
const x = '';
console.log(strict === assert.strict, ok === assert, strictEqual === strict.equal);
t(() => ok(x)); t(() => assert.ok(x.length === 5)); t(() => deepEqual([1, 2], [1, '2'])); t(() => strictEqual(1, 1));
