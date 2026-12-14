// import of node:url (research 38 phase U4b): the default export is the module object; each of
// the 8 WHATWG exports is a named export (a copy made at the import; URLPattern: phase U6c).
import url, {
  URL as U, URLSearchParams as USP, domainToASCII, domainToUnicode, fileURLToPath, pathToFileURL,
  urlToHttpOptions, URLPattern as UP,
} from 'node:url';
import * as ns from 'url';

print('default', ns.default === url);
print('classes', U === URL, USP === URLSearchParams, UP === URLPattern);
print('functions', domainToASCII === url.domainToASCII, domainToUnicode === url.domainToUnicode,
  fileURLToPath === url.fileURLToPath, pathToFileURL === url.pathToFileURL,
  urlToHttpOptions === url.urlToHttpOptions);
print('namespace', ['URL', 'URLPattern', 'URLSearchParams', 'domainToASCII', 'domainToUnicode', 'pathToFileURL', 'fileURLToPath', 'urlToHttpOptions']
  .every((k) => ns[k] === url[k]));
// The path of this file round-trips through the 2 file URL functions (the platform's rules).
const path = process.argv[1];
const href = pathToFileURL(path).href;
print('round trip', fileURLToPath(href) === path, href.startsWith('file:///'), href.endsWith('/url_node_import.mjs'));
print('domain', domainToASCII('\u00df.example'), urlToHttpOptions(new U('http://[::1]:1/')).hostname);
