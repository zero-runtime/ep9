// A preload of the reference run (`node --import record.mjs`): writes each file that the program and its workers
// load, with its format, to the file AOT_GATE_FILES. run.mjs builds a unit for each ES module of that list.
import { appendFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { fileURLToPath } from 'node:url';

registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    if (url.startsWith('file:')) {
      const file = fileURLToPath(new URL(url.replace(/[?#].*$/, '')));
      appendFileSync(process.env.AOT_GATE_FILES, `${JSON.stringify([file, result.format ?? 'commonjs'])}\n`);
    }
    return result;
  },
});
