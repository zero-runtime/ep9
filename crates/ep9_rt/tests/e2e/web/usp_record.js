// The record of lib/url.js in ep9's keep table (K.mods["ep9:url"]) has no function that reads or
// changes the list or the URL context of an instance (map M4 W7 piece P4a USP): user code can
// reach K (debt KEEP-SYM). Only the class and the brand check are there; the hooks of node's
// static blocks stay inside lib/url.js. node has no such table, so each row prints undefined
// and 0 there too.
const K = globalThis[Symbol.for('ep9.rt')];
const record = K === undefined ? undefined : K.mods['ep9:url'];
const names = [
  'getURLSearchParamsList', 'setURLSearchParamsContext', 'setURLSearchParams',
  'setURLSearchParamsModified', 'onModified',
];
for (const name of names) print(name, typeof (record === undefined ? undefined : record[name]));
let other = 0;
if (record !== undefined) {
  for (const key of Reflect.ownKeys(record)) {
    if (key !== 'URLSearchParams' && key !== 'isURLSearchParams') other++;
  }
}
print('other keys:', other);
