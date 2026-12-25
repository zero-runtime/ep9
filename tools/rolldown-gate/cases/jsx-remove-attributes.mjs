import plugin from '@rolldown/plugin-jsx-remove-attributes';
import { RolldownMagicString } from 'rolldown';
import { context, hook, output, step } from './lib.mjs';

const inputs = {
  'one.jsx': 'export default () => <div data-testid="a" className="b">x</div>;',
  'nested.jsx': 'const a = <A data-test><B data-test-id={f(1)} {...rest}>{c ? <i data-testx/> : null}</B></A>;',
  'none.jsx': 'const a = <div title="data-test"/>;',
  'types.tsx': 'type P = { "data-testid"?: string };\nconst a = <T,>(p: P & T) => <Comp<P> data-testid={p["data-testid"]!} {...p} />;',
  'wide.jsx': 'const s = "\u{1F600}\u00e9"; const a = <b data-testid="\u{1F600}" title="\u4e2d\u6587">\u{1F468}\u200d\u{1F469}</b>;',
  'member.jsx': 'const a = <x.y.z data-testid="1" aria-label="2" xlink:href="#a" data-testid:ns="3"/>;',
  'fragment.jsx': 'const a = <><p data-testid="1"/>\n  <p\n    data-testid={`t${1}`}\n    id="k"\n  />\n</>;',
  'query.jsx?v=1': 'const a = <b data-testid/>;',
  'error.jsx': 'const a = <b data-testid=>;',
  'crlf.jsx': 'const a = (\r\n  <b\r\n    data-testid="1"\r\n    c="2"\r\n  />\r\n);\r\n',
  'big.jsx': Array.from({ length: 300 }, (_, i) => `export const A${i} = () => <li data-testid="i${i}" key={${i}}>{${i} * 2}</li>;`).join('\n'),
};
const options = {
  default: undefined,
  names: { attributes: ['title', 'aria-label', 'id'] },
  patterns: { attributes: [/^data-/, /label$/, 'key'] },
};
for (const [o, given] of Object.entries(options)) {
  const p = plugin(given);
  await step(`${o}: the plugin`, () => p);
  for (const [id, code] of Object.entries(inputs)) {
    await step(`${o} ${id}`, async () => output(await hook(p, 'transform', context(), code, `/src/${id}`, { moduleType: 'jsx' })));
    if (id === 'big.jsx') continue;
    await step(`${o} ${id} native string`, async () =>
      output(await hook(p, 'transform', context(), code, `/src/${id}`, { moduleType: 'jsx', magicString: new RolldownMagicString(code) })));
  }
}
