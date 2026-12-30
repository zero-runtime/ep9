// The record of the URL classes in ep9's keep table (K.mods["ep9:url"]) has no function that reads or
// changes the list or the URL context of an instance (map M4 W7 piece P4a USP; research 38 phases
// U4 and U4b): user code can reach K (debt KEEP-SYM). Only the 2 classes, their brand checks and
// the node:url functions (which use the public getters and constructor forms) are there, with
// the URLPattern class and its brand check (phase U6c, web/url_pattern/class.rs: the slab id and the
// RegExp objects of an instance stay in its private fields); the hooks of node's static blocks
// and the private symbols of the constructor have no form in ep9. node has no such table, so
// each row prints undefined and 0 there too.
const K = globalThis[Symbol.for('ep9.rt')];
const record = K === undefined ? undefined : K.mods['ep9:url'];
const names = [
  'getURLSearchParamsList', 'setURLSearchParamsContext', 'setURLSearchParams',
  'setURLSearchParamsModified', 'onModified', 'getURLHref', 'isURLInstance', 'updateUrl',
  'urlComponents', 'kParseURLSymbol', 'kCreateURLFromPosixPathSymbol',
  'kCreateURLFromWindowsPathSymbol', 'URLParse',
];
const known = [
  'URL', 'URLSearchParams', 'isURL', 'isURLSearchParams', 'domainToASCII', 'domainToUnicode',
  'fileURLToPath', 'pathToFileURL', 'urlToHttpOptions', 'getURLOrigin', 'URLPattern', 'isURLPattern',
];
for (const name of names) print(name, typeof (record === undefined ? undefined : record[name]));
let other = 0;
if (record !== undefined) {
  for (const key of Reflect.ownKeys(record)) {
    if (!known.includes(key)) other++;
  }
}
print('other keys:', other);
