// The report of the gate as Markdown.
const x = (v) => (v == null || !Number.isFinite(v) ? '' : v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2));
const ms = (v) => (v == null ? '' : v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2));
const mean = (a) => (a.length ? Math.exp(a.reduce((s, v) => s + Math.log(v), 0) / a.length) : null);
const SHORT = { PASS: 'ok', FAIL: '**FAIL**', FALLBACK: '**fallback**', 'NO UNIT': '**no unit**', 'NO NATIVE': '**no native**', 'NOT PROVEN': '**not proven**', NONE: '-' };

export function tableOf(r) {
  const out = [];
  const row = (...cells) => out.push(`| ${cells.join(' | ')} |`);
  const names = Object.keys(r.modes);
  const live = names.filter((m) => r.modes[m].state === 'built');
  const engines = [...live, ...Object.keys(r.extra)];
  out.push('# aot-gate', '', `- ${r.engine}`, `- commit ${r.commit}${r.dirty ? ' (with changes)' : ''}; node ${r.node}; ${r.cpu}; load ${r.load.toFixed(1)}; ${r.runs ? `${r.runs} measured runs, one at a time` : 'no measured run: the times are those of the check, with other programs at the same time'}${r.strip ? '; TypeScript without its types' : ''}`, '');
  row('mode', 'what', 'state', 'programs that pass');
  row('---', '---', '---', '---');
  for (const m of names) {
    const cells = r.programs.map((p) => r.result[p.name][m]).filter(Boolean);
    row(m, r.modes[m].what, r.modes[m].state === 'built' ? 'built' : `**${r.modes[m].state}**`, cells.length ? `${cells.filter((c) => c.verdict === 'PASS').length} of ${cells.length}` : '');
  }
  const ours = live.filter((m) => !m.startsWith('node'));
  out.push('', '## Does it work', '');
  row('program', 'files', ...ours);
  row('---', '---:', ...ours.map(() => '---'));
  for (const p of r.programs) row(p.name, p.files, ...ours.map((m) => SHORT[r.result[p.name][m].verdict] + (r.result[p.name][m].known !== undefined ? ' (known)' : '')));

  const timed = (title, key, pick, factor) => {
    const list = r.programs.filter(pick).filter((p) => r.result[p.name].node?.[key] != null);
    if (!list.length) return;
    out.push('', `## ${title}`, '');
    row('program', 'node ms', ...engines.filter((m) => m !== 'node'));
    row('---', '---:', ...engines.filter((m) => m !== 'node').map(() => '---:'));
    const all = Object.fromEntries(engines.map((m) => [m, []]));
    for (const p of list) {
      const ref = r.result[p.name].node[key];
      row(p.name, ms(ref), ...engines.filter((m) => m !== 'node').map((m) => {
        const c = r.result[p.name][m];
        if (c[key] == null || c.verdict === 'FAIL') return SHORT[c.verdict] === 'ok' ? '' : SHORT[c.verdict];
        if (!factor) return ms(c[key]);
        if (c[key] < 0.02 && ref > 1) return 'work gone';
        all[m].push(ref / c[key]);
        return x(ref / c[key]);
      }));
    }
    if (factor) row('**geometric mean**', '', ...engines.filter((m) => m !== 'node').map((m) => (all[m].length ? `**${x(mean(all[m]))}** (${all[m].length} of ${list.length})` : '')));
  };
  timed('Best round: how many times faster than node with its full JIT (above 1 = faster)', 'best', (p) => p.rounds, true);
  timed('First round: how many times faster than node with its full JIT', 'first', (p) => p.rounds, true);
  timed('Whole process, in ms (median)', 'whole', (p) => !p.rounds, false);

  const units = live.filter((m) => r.programs.some((p) => r.result[p.name][m].build));
  if (units.length) {
    out.push('', '## Units', '');
    row('program', 'text KB', ...units.map((m) => `${m}: KB, build ms`));
    row('---', '---:', ...units.map(() => '---:'));
    for (const p of r.programs) {
      const first = units.map((m) => r.result[p.name][m].build).find((b) => b?.units);
      if (first) row(p.name, ms(first.text / 1024), ...units.map((m) => { const b = r.result[p.name][m].build; return b?.units ? `${ms(b.bytes / 1024)}, ${ms(b.ms)}` : ''; }));
    }
  }
  const native = live.filter((m) => r.programs.some((p) => { const c = r.result[p.name][m]; return c.share != null || c.counters?.t1 || c.counters?.t2 || c.counters?.native; }));
  if (native.length) {
    out.push('', '## Native code that ran: functions, share of the time', '');
    row('program', ...native);
    row('---', ...native.map(() => '---:'));
    for (const p of r.programs) {
      row(p.name, ...native.map((m) => {
        const c = r.result[p.name][m];
        const n = c.counters?.native ? `${c.counters.native.functions ?? '?'}${c.counters.native.opt === undefined ? '' : ` (${c.counters.native.opt} opt)`}` :
          c.counters?.t2 ? `${c.counters.t1?.functions ?? 0} + ${c.counters.t2.functions}` : (c.counters?.t1?.functions ?? '');
        return [n, c.share == null ? '' : `${(c.share * 100).toFixed(0)}%`].filter((s) => s !== '').join(', ');
      }));
    }
  }
  const bad = r.programs.flatMap((p) => live.filter((m) => !['PASS', 'NONE'].includes(r.result[p.name][m].verdict)).map((m) => [p.name, m, r.result[p.name][m]]));
  if (bad.length) {
    out.push('', '## What is wrong', '');
    row('program', 'mode', 'verdict', 'why');
    row('---', '---', '---', '---');
    for (const [p, m, c] of bad) row(p, m, c.verdict, c.why.replaceAll('|', '\\|') + (c.known ? ` (known: ${c.known})` : ''));
  }
  return `${out.join('\n')}\n`;
}
