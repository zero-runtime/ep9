// Wrong calls that node answers with a status: ep9 gives the same one.
'use strict';
const m = require('./build/Release/misuse.node');
const values = { undefined, null: null, number: 1.5, string: 'text', object: {}, array: [1], function() {}, symbol: Symbol('s'),
  bigint: 1n, buffer: new ArrayBuffer(4), date: new Date(0) };
console.log('nullEnv', m.nullEnv().join());
console.log('nullValues', m.nullValues().join());
for (const [name, v] of Object.entries(values)) console.log('nullResults', name, m.nullResults(v).join());
for (const [name, v] of Object.entries(values)) console.log('whilePending', name, m.whilePending(v).join());
console.log('longText', m.longText().join());
