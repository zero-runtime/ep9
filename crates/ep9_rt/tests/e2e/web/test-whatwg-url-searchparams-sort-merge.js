// Ported from node v26.14.0 test/parallel/test-whatwg-url-searchparams-sort-merge.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/); the last block (url.searchParams: map M4 W7 piece P4b) is out;
// for the time of the debug --gc-stress run, the sizes from 63 up are out (50 and 51 take node's merge
// sort; usp_methods.js sorts 120 pairs) and the deepStrictEqual of the pairs compares their JSON text.
'use strict';

require('./usp/common');
const assert = require('./usp/assert');

for (const size of [0, 1, 2, 49, 50, 51]) {
  const ascending = Array.from({ length: size }, (_, index) => [
    String(index).padStart(8, '0'), String(index),
  ]);
  const descending = ascending.slice().reverse();
  const duplicates = ascending.map(([, value], index) => [
    String(index % 7), value,
  ]);
  const shuffled = ascending.slice();
  let seed = 12345;
  for (let index = size - 1; index > 0; index--) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const other = seed % (index + 1);
    [shuffled[index], shuffled[other]] = [shuffled[other], shuffled[index]];
  }

  for (const entries of [ascending, descending, duplicates, shuffled]) {
    const expected = entries.slice().sort(([first], [second]) =>
      (first < second ? -1 : first > second ? 1 : 0));
    const params = new URLSearchParams(entries);
    const iterator = params.entries();
    params.toString();
    assert.strictEqual(params.sort(), undefined);
    assert.strictEqual(JSON.stringify([...params]), JSON.stringify(expected));
    assert.strictEqual(JSON.stringify([...iterator]), JSON.stringify(expected));
    assert.strictEqual(params.size, size);
    assert.strictEqual(params.toString(), new URLSearchParams(expected).toString());
    params.sort();
    assert.strictEqual(JSON.stringify([...params]), JSON.stringify(expected));
  }
}
