import plugin, { transformImportsPlugin } from '@rolldown/plugin-transform-imports';
import { parseAst } from 'rolldown/parseAst';
import { RolldownMagicString } from 'rolldown';
import { context, hook, output, step } from './lib.mjs';

const maps = {
  lodash: { lodash: { transform: 'lodash/{{member}}' } },
  cases: {
    '@mui/material': { transform: '@mui/material/{{kebabCase member}}' },
    '@mui/icons': { transform: '@mui/icons/{{ snakeCase member }}/{{camelCase member}}/{{upperCase member}}', skipDefaultConversion: true },
  },
  regex: { 'my-lib/?(((\\w*)?/?)*)': { transform: 'my-lib/{{matches.[1]}}/{{member}}' } },
  tuples: { icons: { transform: [['Icon(.*)', 'icons/{{kebabCase memberMatches.[1]}}'], ['(.*)Logo', 'logos/{{memberMatches.[1]}}/{{unknown}}'], ['*', 'icons/all/{{member}}']] } },
  full: { lib: { transform: 'lib/{{member}}', preventFullImport: true } },
  names: { lib: { transform: 'lib/{{member}}', handleDefaultImport: true, handleNamespaceImport: true, skipDefaultConversion: true } },
};
const inputs = {
  named: 'import { map, filter as f } from "lodash";\nmap(f);',
  default: 'import _ from "lodash"; import * as all from "lib"; import d, { e } from "lib"; _();',
  side: 'import "lib"; import "lodash";',
  namespace: 'import * as ns from "lib"; ns.a;',
  export: 'export { map, filter as default } from "lodash"; export * from "lodash"; export * as l from "lib"; export { x } from "lib"; export { y };let y;',
  dynamic: 'const a = import("lodash"); const b = import(`lodash`); const c = import("lod" + "ash"); import(`lodash/${a}`);',
  mui: 'import { Button, TextField as T, AppBar } from "@mui/material"; import { ArrowDropDown, XMLHttpIcon } from "@mui/icons";',
  regex: 'import { MyModule } from "my-lib"; import { Row, Grid2 } from "my-lib/components/grid"; import { A } from "my-lib2";',
  tuples: 'import { IconHome, IconArrowLeft, VueLogo, other } from "icons";',
  strings: 'import { "a-b" as ab, default as d } from "lib"; export { "x y" as "z" } from "lib"; ab(d);',
  attributes: 'import { a } from "lodash" with { type: "json" }; a;',
  wide: 'const s = "\u{1F600}"; import { \u00e9t\u00e9 as x, \u4e2d } from "lib"; s;',
  many: Array.from({ length: 200 }, (_, i) => `import { fn${i}, Comp${i} as C${i} } from "lodash";`).join('\n'),
  error: 'import { from "lodash"',
};
console.log(plugin === transformImportsPlugin);
for (const [m, map] of Object.entries(maps)) {
  const p = plugin(map);
  await step(`${m}: the plugin`, () => p);
  for (const [i, code] of Object.entries(inputs)) {
    await step(`${m} ${i}`, async () => output(await hook(p, 'transform', context(), code, `/src/${i}.js`, {})));
    if (i === 'many') continue;
    await step(`${m} ${i} native string, ast`, async () => output(await hook(p, 'transform', context(), code, `/src/${i}.js`,
      { magicString: new RolldownMagicString(code), ast: parseAst(code) })));
  }
}
await step('a bad pattern', () => plugin({ '(': { transform: 'x' } }));
