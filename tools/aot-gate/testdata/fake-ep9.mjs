// A stand-in of ep9 for selftest.mjs: node runs the program, and FAKE says what is wrong with it.
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const fake = process.env.FAKE ?? '';
const args = process.argv.slice(2);
if (args[0] === '--version') console.log('ep9 fake');
else if (args.includes('--help')) console.log(`--tier=baseline ${fake.includes('no-facts') ? '' : '--facts-out'} --jitless --hybrid`);
else {
  const at = args.findIndex((a, i) => i > 0 && /\.(mjs|js|ts)$/.test(a));
  const flags = args.slice(1, at);
  const r = spawnSync(process.execPath, ['--no-warnings', ...args.slice(at)], { encoding: 'utf8' });
  const units = flags[flags.indexOf('--unit-dir') + 1];
  const inUnits = flags.includes('--unit-dir');
  process.stdout.write(fake.includes('output') && inUnits ? r.stdout.replace('hello', 'hallo') : r.stdout);
  process.stderr.write(r.stderr);
  if (flags.includes('--load-stats')) {
    const files = inUnits ? JSON.parse(readFileSync(join(units, 'units.json'), 'utf8')).units.map((u) => u.file) : [];
    const lines = [`load-stats: compiles ${inUnits && !fake.includes('compile') ? 0 : 1}`];
    for (const f of files) lines.push(`load-stats: unit ${fake.includes('stale') ? 'stale' : 'load'} ${f}`);
    const text = files.map((f) => readFileSync(join(units, `${f}.ep9u`), 'utf8')).join();
    if (text.includes('native') && !fake.includes('no-counter')) {
      const functions = fake.includes('bytecode-only') ? 0 : 2;
      lines.push(`load-stats: native-functions ${functions}`, `load-stats: native-entered ${fake.includes('never-entered') ? 0 : functions}`);
    }
    if (flags.includes('--tier-report')) lines.push('ep9: t1 compiled=4 refused=0 causes= text=100');
    console.error(lines.join('\n'));
  }
  process.exitCode = r.status;
}
