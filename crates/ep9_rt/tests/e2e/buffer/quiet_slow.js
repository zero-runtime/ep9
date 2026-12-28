// SlowBuffer with process.noDeprecation: no warning, and no read of process.emitWarning; then one warning.
// stress-every: 7
'use strict';
const { SlowBuffer } = require('buffer'); let reads = 0, said = 0;
Object.defineProperty(process, 'emitWarning', { configurable: true, get() { reads++; return () => { said++; }; } });
process.noDeprecation = true; console.log(SlowBuffer(3).length, reads, said);
process.noDeprecation = false; console.log(SlowBuffer(3).length, new SlowBuffer(2).length, reads, said);
