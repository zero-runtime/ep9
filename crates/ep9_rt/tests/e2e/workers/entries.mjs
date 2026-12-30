// stress-every: 1000
// The entries of a worker: files of each format, a text, and what is refused.
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
const { run } = createRequire(import.meta.url)('./lib/run.js');

const at = (name) => new URL(`./lib/${name}`, import.meta.url);
const show = async (name, ...args) => {
  const events = (await run(...args)).join(' | ');
  console.log(`${name}: ${events.replaceAll('\\\\', '\\').replaceAll(fileURLToPath(at('')), '<lib>/').replaceAll('\\', '/')}`);
};

await show('CommonJS file', at('entry.cjs'), { workerData: 1, argv: ['x'] });
await show('path', fileURLToPath(at('entry.cjs')), { workerData: 2 });
await show('module file', at('entry.mjs'), { workerData: 3 });
await show('no extension', fileURLToPath(at('entry_js')), {});
await show('folder with a main', fileURLToPath(at('folder')), {});
await show('folder with an index', fileURLToPath(at('index')), {});
await show('text that is a module', "import { parentPort } from 'worker_threads'; await null; parentPort.postMessage([typeof require, import.meta.url.slice(-7)])", { eval: true });
await show('missing', fileURLToPath(at('nope.js')));
await show('missing URL', at('nope.mjs'));
await show('module with a syntax error', at('bad_syntax.mjs'));
await show('CommonJS with a syntax error', at('bad_syntax.cjs'));
await show('module that imports a missing name', at('bad_import.mjs'));

await show('bare name', 'fs');
await show('empty', '');
await show('number', 5);
await show('nothing');
await show('text of a data: URL', 'data:text/javascript,1');
await show('text of a file: URL', 'file:///x.js');
await show('http', new URL('http://example.com/y.js'));
await show('eval with a URL', at('entry.cjs'), { eval: true });
for (const options of [{ argv: 1 }, { execArgv: 'x' }, { env: 5 }, { name: 5 }])
  await show(JSON.stringify(options), '0', { eval: true, ...options });
