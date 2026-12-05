// Packages under import: the import condition (R6), a CommonJS package main and subpath (the
// default export is module.exports), a package with "type": "module".
import e from 'exp';
import sub from 'exp/sub';
import plain from 'plain';
import tm, { kind } from 'typemod';
print('exp', e);
print('sub', sub);
print('plain', plain.name, plain.nested);
print('typemod', tm, kind);
const x = await import('exp/feat/x');
print('pattern', x.default);
try {
  await import('exp/private.js');
} catch (err) {
  print('not exported', err.name);
}
