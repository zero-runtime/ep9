// stress-every: 2
// Cycles of ES modules and CommonJS files that start with an import.
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
const dir = dirname(fileURLToPath(import.meta.url));
globalThis.clean = (s) => String(s).replaceAll(dir, '<dir>').replaceAll('\\', '/');
for (const file of ['cyc1.mjs', 'cyc2.mjs', 'cyc2.cjs', 'cyc3.mjs', 'cyc4.mjs', 'lazy.mjs', 'throws.mjs']) {
  try {
    print(file, Object.keys(await import(`./esm/${file}`)));
  } catch (e) {
    print(file, e.name, e.code, clean(e.message));
  }
}
