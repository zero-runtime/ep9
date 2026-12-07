// util.deprecate warns once per code. process.emitWarning (read at each call, as node does) is
// wrapped here, and each call is counted by code, so a second warning of a code fails the test.
// A wrapper with no code warns once by itself. A call made while process.noDeprecation is true
// does not use up the one warning.
const util = require('util');
const calls = [];
const counts = { __proto__: null };
process.emitWarning = function emitWarning(msg, type, code, ctor) {
  const key = typeof code === 'string' ? code : '(no code)';
  counts[key] = (counts[key] || 0) + 1;
  calls.push([msg, type, typeof code === 'string' ? code : typeof code, typeof ctor]);
};
const a1 = util.deprecate(() => 'a1', 'first a', 'DEP_E2E1');
const a2 = util.deprecate(() => 'a2', 'second a', 'DEP_E2E1');
const b = util.deprecate(() => 'b', 'b api', 'DEP_E2E5');
const n1 = util.deprecate(() => 'n1', 'no code 1');
const n2 = util.deprecate(() => 'n2', 'no code 2');
const late = util.deprecate(() => 'late', 'late api', 'DEP_E2E6');
console.log(a1(), a1(), a1(), a2(), a2(), b(), b(), n1(), n1(), n2());
process.noDeprecation = true;
console.log(late(), late());
console.log(JSON.stringify(counts));
process.noDeprecation = false;
console.log(late(), late());
console.log(JSON.stringify(counts));
for (const c of calls) console.log(c.join(' | '));
