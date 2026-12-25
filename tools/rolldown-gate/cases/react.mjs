import react, { reactCompilerPreset } from '@vitejs/plugin-react';
import { createHash } from 'node:crypto';
import { context, hook, step } from './lib.mjs';

const short = (v) => (typeof v === 'string' && v.length > 600 ? [v.length, createHash('sha256').update(v).digest('hex')] : v);
await step('the function', () => [react.name, react.preambleCode, Object.keys(react)]);
const options = {
  default: undefined,
  classic: { jsxRuntime: 'classic', include: /\.jsx$/, exclude: [/skip/, '**/no/*.js'] },
  source: { jsxImportSource: 'preact', refreshInclude: ['**/*.mdx'], reactRefreshHost: 'http://x.y' },
  compiler: { compiler: true },
};
const commands = {
  serve: { command: 'serve', isProduction: false },
  build: { command: 'build', isProduction: true },
  'no hmr': { command: 'serve', isProduction: false, server: { hmr: false } },
  bundled: { command: 'serve', isProduction: false, experimental: { bundledDev: true } },
};
for (const [o, given] of Object.entries(options)) {
  for (const [c, more] of Object.entries(commands)) {
    const plugins = react(given).filter((p) => p.name !== 'vite:react:refresh-wrapper');
    if (c === 'serve') await step(`${o}: the plugins`, () => plugins);
    const user = { server: more.server, build: { rollupOptions: { onwarn(w) { log.push(w.code); } } } };
    const log = [];
    // (the step `the plugins` shows which hooks a plugin has)
    for (const p of plugins.filter((p) => p.config)) {
      await step(`${o}, ${c}, ${p.name}: config`, async () => {
        const r = await hook(p, 'config', context(), user, { command: more.command, mode: 'x' });
        for (const w of [{ code: 'MODULE_LEVEL_DIRECTIVE', message: '"use client" x' }, { code: 'SOURCEMAP_ERROR', message: 'resolve original location', pos: 0 }, { code: 'OTHER', message: 'm' }]) {
          r?.build?.rollupOptions?.onwarn(w, () => log.push('default'));
        }
        return [r, log];
      });
    }
    const names = ['configResolved', 'options', 'buildStart', 'resolveId', 'load', 'transformIndexHtml'];
    for (const p of plugins.filter((p) => names.some((h) => p[h]))) {
      const ctx = context({ environment: { mode: 'dev', addSafeModule: (m) => log.push(m), config: { consumer: 'client' } } });
      await step(`${o}, ${c}, ${p.name}: hooks`, async () => {
        const r = [await hook(p, 'configResolved', ctx, { base: '/base/', experimental: {}, ...more })];
        r.push(await hook(p, 'options', ctx, { input: 'a' }), await hook(p, 'buildStart', ctx, {}));
        for (const id of ['/@react-refresh', '@vitejs/plugin-react/preamble', '\0@vitejs/plugin-react/preamble', '/x.js']) {
          r.push(await hook(p, 'resolveId', ctx, id), short(await hook(p, 'load', ctx, id)));
        }
        r.push(await hook(p, 'transformIndexHtml', ctx, '<html>'), ctx.logs, log);
        return r;
      });
    }
  }
}
// Outside of Vite, with Rolldown alone: the options hook sets the JSX transform.
for (const [o, given] of Object.entries(options)) {
  await step(`${o}: options without Vite`, () => Promise.all(react(given).map((p) => hook(p, 'options', context(), { input: 'a' }))));
}
await step('compiler preset', () => [reactCompilerPreset(), reactCompilerPreset({ target: '18', compilationMode: 'annotation' })].map((p) => [p.preset[1], p.preset[0].endsWith('reactCompilerBabelPreset.js'), p.rolldown]));
