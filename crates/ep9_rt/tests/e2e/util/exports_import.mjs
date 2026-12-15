// node:util and node:util/types as ES modules: the default export is the CommonJS object, and
// each named export is a copy of its key.
import util, { format, inspect, types, isDeepStrictEqual } from 'node:util';
import * as ns from 'node:util';
import t, { isDate, isRegExp } from 'node:util/types';
import util2 from 'util';
import { inspect as inspect2 } from 'util';
console.log(util === util2, format === util.format, inspect === util.inspect, inspect2 === inspect);
console.log(types === t, isDate(new Date()), isRegExp(/x/), isDeepStrictEqual([1], [1]));
console.log(Object.keys(ns).includes('default'), typeof ns.promisify, typeof ns.styleText);
console.log(inspect({ a: [1, 2] }), format('%s=%d', 'x', 42));
