// The record of lib/url.js in ep9's keep table (K.mods["ep9:url"]) has no function that reads or
// changes the list or the URL context of an instance (map M4 W7 piece P4a USP; research 38 phase
// U4): user code can reach K (debt KEEP-SYM). Only the 2 classes and their brand checks are
// there; the hooks of node's static blocks stay inside lib/url.js. node has no such table, so each
// row prints undefined and 0 there too.
const K = globalThis[Symbol.for('ep9.rt')];
const record = K === undefined ? undefined : K.mods['ep9:url'];
const names = [
  'getURLSearchParamsList', 'setURLSearchParamsContext', 'setURLSearchParams',
  'setURLSearchParamsModified', 'onModified', 'getURLHref', 'isURLInstance', 'updateUrl',
  'urlComponents',
];
for (const name of names) print(name, typeof (record === undefined ? undefined : record[name]));
let other = 0;
if (record !== undefined) {
  for (const key of Reflect.ownKeys(record)) {
    if (key !== 'URL' && key !== 'URLSearchParams' && key !== 'isURL' && key !== 'isURLSearchParams') other++;
  }
}
print('other keys:', other);
