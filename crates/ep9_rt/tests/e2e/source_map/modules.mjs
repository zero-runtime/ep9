// stress-every: 20
// The source maps of ES modules, and of `module._compile`.
import Module, { findSourceMap } from 'node:module';
import { fileURLToPath } from 'node:url';

const here = new URL('.', import.meta.url).href;
const plain = (s) => String(s).replaceAll(here, 'URL/').replaceAll(fileURLToPath(here), '').replaceAll('\\', '/');
const stack = (e, n = 2) => plain(e.stack).split('\n').slice(0, n + 1).join('\n');

process.setSourceMapsEnabled(true);
const { visit, Shop } = await import('./maps/shop.mjs');
try { visit(new Shop('ES')); } catch (e) { print(stack(e)); }
await new Shop('later').wait('you').catch((e) => print(stack(e)));
print(plain(findSourceMap(new URL('maps/shop.mjs', here).href).payload.sources), findSourceMap(fileURLToPath(new URL('maps/shop.mjs', here))) !== undefined);
const again = await import('./maps/shop.mjs?again');
try { again.visit(new again.Shop('again')); } catch (e) { print(stack(e, 1)); }
const cjs = await import('./maps/shop.js');
try { cjs.default.visit(new cjs.Shop('CJS')); } catch (e) { print(stack(e)); }

const m = new Module(fileURLToPath(new URL('made.js', here)));
m.filename = m.id;
m._compile('module.exports = () => {\n  throw new Error("made") }\n//# sourceMappingURL=data:application/json,{"version":3}', m.filename);
try { (0, m.exports)(); } catch (e) { print(stack(e, 1)); }
const map = { version: 3, sources: ['made.ts'], names: [], mappings: 'AAAA;AACA' };
m._compile(`module.exports = () => {\n  throw new Error("made") }\n//# sourceMappingURL=data:application/json;base64,${btoa(JSON.stringify(map))}`, m.filename);
try { (0, m.exports)(); } catch (e) { print(stack(e, 1)); }
