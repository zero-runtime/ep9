// path.basename with a suffix: node's rule for a suffix that is the whole path, for slashes behind
// the name and for a suffix that is longer than the name.
// stress-every: 12
'use strict';
const p = require('path'); const parts = ['', 'a', '.js', 'a.js', '/', '//', 'b/', '\u00e9.js', 'bc', 'xbc', 'c/', '/bc', '\\', 'C:'];
for (const a of parts) for (const b of parts.slice(1, 9)) { const s = a + b; console.log(JSON.stringify([s, ...parts.map((x) => p.posix.basename(s, x)), ...parts.map((x) => p.win32.basename(s, x))])); }
