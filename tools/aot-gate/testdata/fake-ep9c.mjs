// A stand-in of ep9c for selftest.mjs: a unit is one word.
import { writeFileSync } from 'node:fs';

const args = process.argv.slice(2);
if (args.includes('--help')) console.log('usage: ep9c build --bytecode <file>\n       ep9c build --baseline <file>');
else if (process.env.FAKE?.includes('no-unit')) {
  console.error('a.ts:1:1: SyntaxError: no');
  process.exitCode = 1;
} else writeFileSync(args[args.indexOf('-o') + 1], args.includes('--baseline') ? 'native' : 'bytecode');
