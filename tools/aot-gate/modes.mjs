// The modes of the gate (README.md). Each one:
//   engine   node, ep9, or jitless: `ep9 run --jitless`, or the ep9 that was built with no JIT
//   args     before the file
//   units    how `ep9c build` makes the units of the program; the run gets --unit-dir
//   facts    run: a training run writes them; link: the whole-program step of ep9c does
//   needs    [the help text of ep9 | ep9c, a pattern]: a mode whose flag is not there is "not built"
//   native   it promises native code: a program that is hot and runs none has failed
//   hybrid   the JIT works beside the units: native code of a unit has to run, a function that only the JIT has is not enough
const JIT = ['--tier-report'];

export const MODES = {
  node: { engine: 'node', args: [], what: 'node with all its tiers: the reference' },
  'node-jitless': { engine: 'node', args: ['--jitless'], plain: true, what: 'node with no JIT: the pair of T0' },
  'node-sparkplug': { engine: 'node', args: ['--no-maglev', '--no-turbofan'], what: 'node with its first JIT: the pair of T1' },
  'node-maglev': { engine: 'node', args: ['--maglev', '--no-turbofan'], what: 'node with its first 2 JITs: the pair of T2' },
  t0: { engine: 'ep9', args: [], what: 'ep9 from the text, interpreter' },
  t1: { engine: 'ep9', args: ['--tier=baseline'], report: JIT, native: true, needs: [['ep9', /--tier=baseline/]], what: 'ep9 from the text, first JIT' },
  t2: { engine: 'ep9', args: ['--tier=opt'], report: JIT, native: true, opt: true, needs: [['ep9', /--tier=opt\b/]], what: 'ep9 from the text, optimizing JIT' },
  bytecode: { engine: 'ep9', args: [], units: ['--bytecode'], what: 'bytecode units, interpreter' },
  'bytecode-jitless': { engine: 'jitless', args: [], units: ['--bytecode'], what: 'bytecode units, no JIT in the process' },
  'bytecode-t1': { engine: 'ep9', args: ['--tier=baseline'], report: JIT, native: true, units: ['--bytecode'], needs: [['ep9', /--tier=baseline/]], what: 'bytecode units, first JIT' },
  baseline: { engine: 'jitless', args: [], units: ['--baseline'], native: true, needs: [['ep9c', /--baseline/]], what: 'units with baseline code' },
  'baseline-facts': { engine: 'jitless', args: [], units: ['--baseline'], facts: 'run', native: true, needs: [['ep9c', /--baseline .*--facts/], ['ep9', /--facts-out/]], what: 'units with baseline code of the functions that a run needed' },
  'opt-facts': { engine: 'jitless', args: [], units: ['--opt', '--no-link'], facts: 'run', native: true, opt: true, needs: [['ep9c', /--opt\b/], ['ep9c', /--no-link/], ['ep9', /--facts-out/]], what: 'units with optimized code, facts of a run' },
  'opt-link': { engine: 'jitless', args: [], units: ['--opt', '--no-link'], facts: 'link', native: true, opt: true, needs: [['ep9c', /--opt\b/], ['ep9c', /^ *(usage: )?ep9c link\b/m]], what: 'units with optimized code, facts of the link step' },
  'opt-both': { engine: 'jitless', args: [], units: ['--opt'], facts: 'run', native: true, opt: true, needs: [['ep9c', /--no-link/], ['ep9', /--facts-out/]], what: 'units with optimized code, facts of a run and of the whole program (what `ep9c build --opt --facts` does)' },
  hybrid: { engine: 'ep9', args: ['--hybrid'], report: JIT, units: ['--opt', '--no-link'], facts: 'run', native: true, hybrid: true, needs: [['ep9', /--hybrid\b/], ['ep9c', /--opt\b/], ['ep9c', /--no-link/], ['ep9', /--facts-out/]], what: 'units with optimized code, both JITs beside them' },
  'hybrid-t1': { engine: 'ep9', args: ['--hybrid', '--tier=baseline'], report: JIT, units: ['--baseline'], native: true, hybrid: true, needs: [['ep9', /--hybrid\b/], ['ep9c', /--baseline/]], what: 'units with baseline code, first JIT beside them' },
};
