// Scratch (never merged). ep9's fetch.js text with its host functions in JS: the same JS on ep9rt and on node.
import { readFileSync } from 'node:fs';
const TOKEN = /^[!#$%&'*+\-.^_`|~0-9a-z]+$/;
const BAD = /[\0\r\n\u0100-\uffff]/;
const host = {
  utf8: 0,
  headerName(s) { const n = s.toLowerCase(); return TOKEN.test(n) ? n : -1; },
  headerValue(s) { return BAD.test(s) ? -1 : s; },
  isToken(s) { return TOKEN.test(s.toLowerCase()); },
  wellFormed(s) { return s; },
  requestUrl(s) { return s; },
  encode(s) { return new TextEncoder().encode(s); },
  decode(b) { return { text: new TextDecoder().decode(b), state: 0 }; },
  isURLSearchParams() { return false; },
  requestHeaders() { throw new TypeError('no server'); },
};
export function install(g) {
  const src = readFileSync(process.argv[1].replace(/tools\/bench\/http\/hhr\/.*$/, 'crates/ep9_rt/src/web/lib/fetch.js'), 'utf8');
  const c = (0, eval)(src)(host);
  for (const k of ['Headers', 'Request', 'Response']) Object.defineProperty(g, k, { value: c[k], writable: true, enumerable: false, configurable: true });
}
