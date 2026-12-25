// The parallel mode of @rolldown/plugin-babel: a pool of worker threads (artichokie), whose code is an
// ES module in a data: URL, with a synchronous call back to the main thread.
import plugin from '@rolldown/plugin-babel';
import { context, hook, output, step } from './lib.mjs';

const react = ['@babel/preset-react', { runtime: 'automatic' }];
const p = await plugin({ presets: [react], parallel: 2 });
await hook(p, 'outputOptions', context());
await step('12 at once', async () => {
  const all = Array.from({ length: 12 }, (_, i) => hook(p, 'transform', context(), `export const a${i} = <b>{${i}}</b>;`, `/src/${i}.jsx`, {}));
  return (await Promise.all(all)).map(output);
});
await step('again', async () => output(await hook(p, 'transform', context(), 'let a = "\u{1F600}"; <a/>', '/src/a.jsx', {})));
await step('an error', () => hook(p, 'transform', context(), 'let a = <a>;', '/src/e.jsx', {}));
await step('after the error', async () => output(await hook(p, 'transform', context(), '<a/>;', '/src/f.jsx', {})));
await step('closeBundle', () => hook(p, 'closeBundle', context()));
const functions = await plugin({ plugins: [() => ({ visitor: {} })], parallel: 1 });
await hook(functions, 'outputOptions', context());
await step('a function as plugin', () => hook(functions, 'transform', context(), '1', '/src/a.js', {}));
await step('closeWatcher', () => hook(functions, 'closeWatcher', context()));
