// module.createRequire on a .js file with no type, then an import of that file (Codex rt-s3
// F7): the import still runs node's syntax detection (the file has ES module syntax).
import { createRequire } from 'node:module';
const sep = process.platform === 'win32' ? '\\' : '/';
const dir = process.argv[1].replace(/[\\/]node[\\/]create_require_detect\.mjs$/, '');
const dep = [dir, 'detect', 'lib', 'esm_dep.js'].join(sep);
const req = createRequire(dep);
print(typeof req);
const m = await import('../detect/lib/esm_dep.js');
print(m.where);
const again = await import('../detect/lib/esm_dep.js');
print(again === m);
