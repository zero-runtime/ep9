// A .js file whose package.json has no "type" (tests/e2e/detect/package.json is {}): node's
// syntax detection (rule R4, stage 3) runs it as an ES module, as its import shows.
import path from 'node:path';
import { where } from './lib/esm_dep.js';
// path.sep differs by platform in node too: the line prints whether it is this platform's.
print('esm', typeof require, typeof module, typeof import.meta, path.sep === (process.platform === 'win32' ? '\\' : '/'), where);
