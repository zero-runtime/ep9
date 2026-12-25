import plugin from '@rolldown/plugin-emotion';
import { RolldownMagicString } from 'rolldown';
import { context, hook, output, step } from './lib.mjs';

const R = '@emotion/react';
const S = '@emotion/styled';
const inputs = {
  'tag.jsx': `import styled from '${S}';\nconst Button = styled.div\`\n  color: red; /* c */\n  // line\n  font-size: \${p => p.s}px;\n\`;`,
  'call.jsx': `import styled from '${S}'; const A = styled('a')({ color: 'red' }); const B = styled(A, { shouldForwardProp: x => x })\`color: \${1};\`; const C = styled.p({ b: 1 }, (p) => p);`,
  'css.js': `import { css, keyframes } from '${R}'; const base = css\`display: flex; &:hover { color: blue; }\`; export const spin = keyframes\`from { opacity: 0 } to { opacity: 1 }\`; const o = css({ a: 1 });`,
  'names.js': `import { css as c, keyframes as k } from '${R}'; import st from '${S}'; const x = c\`a:b\`; const y = k\`0%{a:b}\`; export default st.b\`a:\${x}\`;`,
  'namespace.jsx': `import * as e from '${R}'; const x = e.css\`a: b;\`; const g = <e.Global styles={e.css\`body{a:b}\`} />;`,
  'global.jsx': `import { Global, css } from '${R}'; export const g = <Global styles={css\`html { margin: 0 }\`} />; export const h = <Global styles={{ a: 1 }} x="1" />;`,
  'labels.tsx': `import styled from '${S}'; import { css } from '${R}';\nclass K { static Inner = styled.i\`a:b\`; m = css\`c:d\`; ['x'] = css\`e:f\`; }\nconst o = { Prop: styled.u\`a:b\`, 'str-key': css\`c:d\`, [k]: css\`e:f\` };\nfunction Fn() { return css\`g:h\`; }\nconst G: Record<string, unknown> = { a: css<{ x: 1 }>\`i:j\` };`,
  'classname.js': `import { css, cx, injectGlobal } from '@emotion/css'; const a = css\`a:b\`; injectGlobal\`b{c:d}\`; cx(a);`,
  'primitives.js': `import styled from '@emotion/primitives'; const V = styled.View\`flex: 1;\`; import n from '@emotion/native'; const W = n.Text\`a:b\`;`,
  'target.jsx': `import styled from '${S}'; const Child = styled.a\`a:b\`; const Parent = styled.div\`\${Child} { c: d } \${Child}:hover { e: f }\`;`,
  'escapes.js': `import { css } from '${R}'; const a = css\`content: "\\\\201C"; b: '\\n'; c: \\\`x\\\`; url(//x.y/z.png) d: "a\\\\"b";\`;`,
  'wide.js': `import { css } from '${R}'; const \u00e9 = css\`content: "\u{1F600}\u4e2d"; a: \${"\u{1F600}"} b\`;`,
  'spaces.js': `import { css } from '${R}';\n\n\n   const a = css\`\n\n\n  a  :  b  ;\n\n  @media ( min-width : 1px ) {  c : d ; }\n \${x} \${y}\n\n\`;`,
  'shadow.js': `import { css } from '${R}'; function f(css) { return css\`a:b\`; } { const css = 1; css\`x\`; } export const z = css\`c:d\`;`,
  'other.js': `import { css } from 'other'; const a = css\`a:b\`; import x from '${S}/base'; x.a\`q:r\`;`,
  'import-only.js': `import '${R}'; import type from '${S}'; export {};`,
  'jsx-prop.jsx': `import { css } from '${R}'; const a = <div css={css\`a:b\`} className={css\`c:d\`}>{css\`e:f\`}</div>;`,
  'custom.js': `import { box, styled as s2 } from 'my-emotion'; const a = box\`a:b\`; const b = s2.div\`c:d\`;`,
  'index.jsx': `import styled from '${S}'; export const My$Comp = styled.div\`a:b\`; export default styled.p\`c:d\`;`,
  'error.js': `import { css } from '${R}'; const a = css\`a:b;`,
  'big.js': `import styled from '${S}';\n${Array.from({ length: 40 }, (_, i) => `export const C${i} = styled.div\`\n  width: ${i}px;\n  color: \${(p) => p.c${i}};\n\`;`).join('\n')}`,
};
const options = {
  build: [{}, (p) => hook(p, 'outputOptions', context())],
  dev: [{}, (p) => hook(p, 'configResolved', context(), { isProduction: false })],
  always: [{ autoLabel: 'always', labelFormat: '[dirname]--[filename]--[local]', sourceMap: false }],
  runtime: [{ autoLabel: 'runtime', sourceMap: true }],
  map: [{ autoLabel: 'never', sourceMap: true, importMap: {
    'my-emotion': { box: { canonicalImport: [R, 'css'] }, styled: { canonicalImport: [S, 'default'], styledBaseImport: ['my-emotion/base', 'styled'] } },
  } }],
};
for (const [o, [given, before]] of Object.entries(options)) {
  const p = plugin(given);
  await step(`${o}: the plugin`, async () => [await before?.(p), p]);
  for (const [id, code] of Object.entries(inputs)) {
    await step(`${o} ${id}`, async () => output(await hook(p, 'transform', context(), code, `/src/my dir/${id}`, {})));
    if (id === 'big.js') continue;
    await step(`${o} ${id} native string`, async () =>
      output(await hook(p, 'transform', context(), code, `/src/my dir/${id}`, { magicString: new RolldownMagicString(code) })));
  }
}
await step('a bad import map', () => plugin({ importMap: { x: { y: { canonicalImport: ['no', 'such'] } } } }));
