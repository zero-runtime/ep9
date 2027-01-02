// The gate sees what it is made for: each fault of a stand-in of ep9 (testdata/) gives its verdict and status 1.
// usage: node tools/aot-gate/selftest.mjs        (node 24.22.1; about 10 s; no build, no network)
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const dir = mkdtempSync(join(tmpdir(), 'aot-gate-'));
const UNITS = 'bytecode,bytecode-jitless,bytecode-t1,baseline,hybrid-t1';
const cases = [
  // [name, FAKE, modes, programs, more arguments, known failures, status, verdicts { mode: verdict of the first program }]
  ['nothing is wrong', '', `t0,t1,${UNITS}`, 'hello,shapes-ts', [], '', 0, { t0: 'PASS', t1: 'PASS', bytecode: 'PASS', baseline: 'PASS', 'hybrid-t1': 'PASS' }],
  ['another output', 'output', `t0,${UNITS}`, 'hello', [], '', 1, { t0: 'PASS', bytecode: 'FAIL', baseline: 'FAIL' }],
  ['a unit that does not fit', 'stale', UNITS, 'hello', [], '', 1, { bytecode: 'FALLBACK', baseline: 'FALLBACK' }],
  ['a file that is compiled', 'compile', UNITS, 'hello', [], '', 1, { bytecode: 'FALLBACK' }],
  ['no unit', 'no-unit', UNITS, 'hello', [], '', 1, { bytecode: 'NO UNIT', baseline: 'NO UNIT' }],
  ['native units that run bytecode', 'bytecode-only', 'bytecode,baseline,hybrid-t1', 'shapes-ts', [], '', 1, { bytecode: 'PASS', baseline: 'NO NATIVE', 'hybrid-t1': 'NO NATIVE' }],
  ['native code that is installed and never runs', 'never-entered', 'bytecode,baseline', 'shapes-ts', [], '', 1, { bytecode: 'PASS', baseline: 'NO NATIVE' }],
  ['no counter of native code', 'no-counter', 'bytecode,baseline', 'shapes-ts', [], '', 1, { bytecode: 'PASS', baseline: 'NOT PROVEN' }],
  ['a mode that is not built', '', 't0,t2,opt-facts', 'hello', [], '', 0, { t0: 'PASS' }],
  ['a mode that has to be built', '', 't0,t2', 'hello', ['--must', 't2'], '', 1, { t0: 'PASS' }],
  ['a known failure', 'output', 't0,bytecode', 'hello', [], 'bytecode hello FAIL not yet', 0, { bytecode: 'FAIL' }],
  ['a known failure that is another one now', 'output', 't0,bytecode', 'hello', [], 'bytecode hello NO-NATIVE not yet', 1, { bytecode: 'FAIL' }],
  ['a known failure in each mode', 'output', `t0,${UNITS}`, 'hello', [], '* hello FAIL not yet', 0, { bytecode: 'FAIL' }],
  ['a known failure that is gone', '', 't0,bytecode', 'hello', [], 'bytecode hello FAIL not yet', 0, { bytecode: 'PASS' }],
  ['the same with --strict', '', 't0,bytecode', 'hello', ['--strict'], 'bytecode hello FAIL not yet', 1, { bytecode: 'PASS' }],
];
let bad = 0;
for (const [name, fake, modes, programs, more, known, status, verdicts] of cases) {
  const [out, list] = [join(dir, 'out.json'), join(dir, 'known.txt')];
  writeFileSync(list, `# a comment\n${known}\n`);
  const args = [join(here, 'run.mjs'), '--ep9', join(here, 'testdata', 'fake-ep9.mjs'), '--ep9c', join(here, 'testdata', 'fake-ep9c.mjs'),
    '--modes', modes, '--programs', programs, '--out', out, '--known', list, '--work', join(dir, 'work'), ...more];
  const r = spawnSync(process.execPath, args, { encoding: 'utf8', env: { ...process.env, FAKE: fake } });
  const wrong = [];
  if (r.status !== status) wrong.push(`status ${r.status}, wanted ${status}: ${(r.stderr || r.stdout).trim().split('\n').at(-1)}`);
  else {
    const report = JSON.parse(readFileSync(out, 'utf8'));
    const first = report.result[programs.split(',')[0]];
    for (const [m, v] of Object.entries(verdicts)) if (first[m]?.verdict !== v) wrong.push(`${m}: ${first[m]?.verdict}, wanted ${v} (${first[m]?.why})`);
    for (const m of ['t2', 'opt-facts']) if (modes.split(',').includes(m) && !report.modes[m].state.startsWith('NOT BUILT')) wrong.push(`${m} is not said to be missing`);
  }
  console.log(`${wrong.length ? 'FAILED' : 'ok'} ${name}${wrong.length ? `: ${wrong.join('; ')}` : ''}`);
  bad += wrong.length ? 1 : 0;
}
rmSync(dir, { recursive: true, force: true });
console.log(`aot-gate selftest: ${cases.length} cases, ${bad} failed`);
process.exitCode = bad ? 1 : 0;
