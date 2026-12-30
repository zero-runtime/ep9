// Loads that fail while the program looks on, a self import into a folder with another package.json, and a
// package whose `exports` is null.
// node: 24.22.1
// stress-every: 5
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import * as fs from 'node:fs';
import * as path from 'node:path';
const dir = path.dirname(fileURLToPath(import.meta.url));
const clean = (s) => String(s).split('\n')[0].replaceAll(dir, '<dir>').replaceAll('\\', '/');
const require = createRequire(import.meta.url);
const show = async (name, f) => {
  try {
    console.log(name, Object.keys(await f()));
  } catch (e) {
    console.log(name, e.name, e.code, clean(e.message));
  }
};

// A setter for `code` that loads a module of the graph that fails: the module runs one time.
Object.defineProperty(Error.prototype, 'code', { configurable: true, set() { require('./odd/leaf.mjs'); } });
await show('two', () => import('./odd/two.mjs'));
delete Error.prototype.code;
await show('user', () => import('./odd/user.mjs'));
console.log('leaf', globalThis.leaf);
// The same with a getter that the error of a JSON file can meet.
const { name } = SyntaxError.prototype;
Object.defineProperty(SyntaxError.prototype, 'name', { configurable: true, get() { require('./odd/leaf2.mjs'); return name; } });
await import('./odd/a.mjs').catch(() => {});
Object.defineProperty(SyntaxError.prototype, 'name', { value: name, configurable: true, writable: true });
await show('json', () => import('./odd/leaf2.mjs'));
console.log('leaf2', globalThis.leaf2);

// The package.json around the file that asks answers for its own name.
const { ask } = await import('./odd/self/ask.mjs');
for (const name of ['self', 'self/n', 'self/null', 'self/none']) await show(name, () => ask(name));

// `"exports": null` is no `exports`.
for (const name of ['open', 'open/x.js', 'open/x.js#h', 'open/x.js?q', 'open//x.js', 'open/x.js%3Fq', 'open/lib', 'open/']) {
  await show(`import ${name}`, () => import(name));
}
for (const name of ['open', 'open/x', 'open//x.js', 'open/lib', 'open/x.js?q', 'open//etc/hosts', 'open/C:/x.js']) {
  await show(`require ${name}`, () => require(name));
}

// `exports` gives a URL also under `require`.
for (const name of ['mapped/x.js', 'mapped/x.js?a', 'mapped/x.js#a', 'mapped/none.js?a']) await show(`require ${name}`, () => require(name));

// A file that is written after a search that did not find it.
const late = path.join(dir, 'node_modules', 'open', `late-${process.pid}.js`);
const lateName = `open/${path.basename(late)}`;
for (const load of [(name) => import(name), require]) {
  try {
    await load(lateName);
  } catch (e) {
    console.log('early', e.code);
  }
  fs.writeFileSync(late, 'exports.late = 1;\n');
  console.log('late', Object.keys(await load(lateName)));
  fs.unlinkSync(late);
  delete require.cache[late];
}

// A file that threw, and that a module of the same graph rewrites after its scan: the text of the scan runs.
// (not beside this file: tests/e2e.rs takes each file there for a program)
const file = path.join(dir, 'odd', `tmp-${process.pid}`);
globalThis.rewrite = () => fs.writeFileSync(`${file}.cjs`, 'exports.next = 2;\n');
fs.writeFileSync(`${file}.cjs`, "exports.old = 1; if (!globalThis.threw) { globalThis.threw = true; throw new Error('first'); }\n");
fs.writeFileSync(`${file}.mjs`, `import './rewrite.mjs';\nexport { old } from './${path.basename(file)}.cjs';\n`);
await show('throws', () => require(`${file}.cjs`));
const { old } = await import(`./odd/${path.basename(file)}.mjs`);
console.log('old', old);
fs.unlinkSync(`${file}.cjs`);
fs.unlinkSync(`${file}.mjs`);
