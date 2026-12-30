import defer, { ran } from './named.mjs';
import { source } from './named.mjs';
import * as other from './named.mjs';
export default [defer, ran, source, Object.keys(other).length];
