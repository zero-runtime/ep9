// usage: load.mjs <entry>...: loads each entry of a package and prints its export names and their kinds.
import { step } from './lib.mjs';

const kind = (v) => {
  if (typeof v !== 'function') return v === null ? 'null' : typeof v;
  return `${/^class\b/.test(Function.prototype.toString.call(v)) ? 'class' : 'function'} ${v.name} ${v.length}`;
};
for (const entry of process.argv.slice(2)) {
  await step(entry, async () => {
    const m = await import(entry);
    const names = Object.keys(m);
    const def = m.default;
    return [names.length, names.map((n) => `${n}: ${kind(m[n])}`), def !== null && ['object', 'function'].includes(typeof def) ? Object.keys(def) : []];
  });
}
