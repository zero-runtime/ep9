'use strict';
// `t.assert.snapshot` and `t.assert.fileSnapshot`: `../snapshots.js` runs a copy of this file.
const { test, snapshot } = require('node:test');
const path = require('node:path');

const [, , mode, dir] = process.argv;
if (mode === 'serializers') {
  snapshot.setDefaultSnapshotSerializers([(v) => JSON.stringify(v), (text) => text.toUpperCase()]);
}
if (mode === 'path') snapshot.setResolveSnapshotPath(() => path.join(dir, 'own.snapshot'));
if (mode === 'no text') snapshot.setDefaultSnapshotSerializers([() => 5]);
if (mode === 'no path') snapshot.setResolveSnapshotPath(() => 5);

test('a', (t) => {
  t.assert.snapshot({ a: 1, b: [1, { c: '`x` ${y} \\ \n' }], n: mode === 'changed' ? 2 : 1 });
  t.assert.snapshot('text');
});
test('a', (t) => { t.assert.snapshot(5, { serializers: [(v) => `five ${v}`] }); });
test('outer', async (t) => {
  await t.test('inner', (t) => {
    t.assert.snapshot(undefined, { serializers: [String] });
    t.assert.fileSnapshot({ f: 1 }, path.join(dir, 'file.json'));
  });
});
test('bad', (t) => {
  const fails = (f) => { try { f(); } catch (e) { console.log(e.name, e.code, e.message); } };
  for (const options of [5, null, { serializers: 5 }, { serializers: [5] }]) fails(() => t.assert.snapshot(1, options));
  for (const args of [[1], [1, 5], [1, 'x', 5], [1, 'x', { serializers: 1 }]]) fails(() => t.assert.fileSnapshot(...args));
});
