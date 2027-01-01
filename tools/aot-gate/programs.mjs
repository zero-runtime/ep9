// The programs of the gate (README.md). Each one: name, group, file (from this folder), args, and
//   rounds   the program times itself: `time <round> <ms>` lines (typed) or one `WARM <ms> ...` line (lies). These
//            lines and `part <name> <round> <ms>` are no output; the best round is its number
//   hot      it has a loop that runs long: a mode with native code has to run some
//   tool     its own command line, inputs and output files (tools.mjs)
//   status   the exit status that node gives (default 0)
const typed = ('loopsum nested deadwork saxpy matmul u8 nbody mandelbrot spectralnorm fib raytrace strings mapset ' +
  'objects closures polymorph alloc bigint64').split(' ');
const apps = ('cycles tla generators classes errors evals proxy worker changes queue').split(' ');
const hot = new Set(['generators', 'classes', 'changes', 'evals', 'proxy', 'queue']);

export const PROGRAMS = [
  { name: 'hello', group: 'start', file: 'programs/typed/hello.ts' },
  ...typed.map((name) => ({ name, group: 'typed', file: `programs/typed/${name}.ts`, rounds: true, hot: true })),
  // Types that lie: 0 none, 1 the last value, 2 one of 100, 3 every second one.
  ...[0, 1, 2, 3].map((n) => ({ name: `lie-cost-${n}`, group: 'lies', file: 'programs/lies/lie-cost.ts', args: [`${n}`], rounds: true, hot: true })),
  { name: 'lie-true', group: 'lies', file: 'programs/lies/lie-true.ts', rounds: true, hot: true },
  { name: 'lie-sem', group: 'lies', file: 'programs/lies/lie-sem.ts' },
  ...apps.map((name) => ({ name, group: 'apps', file: `programs/apps/${name}/main.mjs`, hot: hot.has(name), status: name === 'errors' ? 3 : 0 })),
  { name: 'shapes-ts', group: 'apps', file: 'programs/apps/shapes-ts/main.ts', hot: true },
  { name: 'hono', group: 'tools', tool: 'hono', file: 'programs/apps/hono/main.mjs', hot: true },
  { name: 'tsc', group: 'tools', tool: 'tsc', hot: true },
  { name: 'prettier', group: 'tools', tool: 'prettier', hot: true },
];

// The list of a pull request: each kind of program, in minutes.
const SHORT = `hello,loopsum,matmul,fib,raytrace,strings,objects,polymorph,lie-cost-2,lie-true,lie-sem,${apps},shapes-ts,hono,tsc`;

// `list`: names and groups, with commas; `short`, `all`.
export function select(list) {
  const picked = [];
  for (const word of list.split(',').flatMap((w) => (w === 'short' ? SHORT.split(',') : w)).filter(Boolean)) {
    const found = PROGRAMS.filter((p) => word === 'all' || p.name === word || p.group === word);
    if (found.length === 0) throw new Error(`no program or group ${word}`);
    picked.push(...found.filter((p) => !picked.includes(p)));
  }
  return picked;
}
for (const [i, p] of PROGRAMS.entries()) if (PROGRAMS.findIndex((q) => q.name === p.name) !== i) throw new Error(`two programs have the name ${p.name}`);
