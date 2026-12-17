// ep9 code (route L1-B): the numbers of scripts/prom-ir.sh from the files of its runs.
//
//   node delta.mjs top <label> <row> <units> <N file> <2N file> <count>
//       2 callgrind files, of a run of N units and of one of 2N: the line "ir=<n>" (instructions
//       per unit = the difference / <units>), then <count> lines
//       "TOP <label> <row> <ir per unit> <share> <function>" of the functions with the most own
//       instructions. A recursion suffix of callgrind ('2) is dropped: one line per function.
//   node delta.mjs total <units> <N file> <2N file>
//       the line "ir=<n>" alone.
import fs from 'node:fs';

/** The own instructions of each function of a callgrind file, and their sum. */
function parse(file) {
  const names = new Map();
  const self = new Map();
  let total = 0;
  let fn = '';
  let call = false;
  for (const l of fs.readFileSync(file, 'latin1').split('\n')) {
    if (l === '') continue;
    const c = l.charCodeAt(0);
    // A cost line: "<position> <instructions>"; the one after "calls=" is the cost of the call.
    if ((c >= 48 && c <= 57) || c === 43 || c === 45 || c === 42) {
      const sp = l.indexOf(' ');
      if (call) call = false;
      else if (sp >= 0) {
        const v = Number(l.slice(sp + 1));
        total += v;
        self.set(fn, (self.get(fn) ?? 0) + v);
      }
      continue;
    }
    if (l.startsWith('calls=')) call = true;
    else if (l.startsWith('fn=') || l.startsWith('cfn=')) {
      const s = l.slice(l.indexOf('=') + 1);
      const m = /^\((\d+)\)(?:\s(.*))?$/.exec(s);
      if (m && m[2] !== undefined) names.set(m[1], m[2].replace(/'\d+$/, ''));
      if (l.startsWith('fn=')) fn = m ? (names.get(m[1]) ?? `?${m[1]}`) : s;
    }
  }
  return { total, self };
}

const [what, ...rest] = process.argv.slice(2);
if (what === 'total') {
  const [units, a, b] = rest;
  console.log(`ir=${Math.round((parse(b).total - parse(a).total) / Number(units))}`);
} else if (what === 'top') {
  const [label, row, units, a, b, count] = rest;
  const n = Number(units);
  const A = parse(a);
  const B = parse(b);
  const total = (B.total - A.total) / n;
  console.log(`ir=${Math.round(total)}`);
  [...new Set([...A.self.keys(), ...B.self.keys()])]
    .map((f) => [f, ((B.self.get(f) ?? 0) - (A.self.get(f) ?? 0)) / n])
    .sort((x, y) => y[1] - x[1])
    .slice(0, Number(count))
    .forEach(([f, v]) => console.log(`TOP ${label} ${row} ${v.toFixed(1)} ${((100 * v) / total).toFixed(2)}% ${f.slice(0, 160)}`));
} else {
  console.error('usage: delta.mjs (top <label> <row> <units> <N> <2N> <count> | total <units> <N> <2N>)');
  process.exit(2);
}
