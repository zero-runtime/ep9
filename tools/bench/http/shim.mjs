// ep9 code (R40 W4-0): a JS shim of the fetch classes Headers, Request and Response, with only
// the API of R40 3.3 (the part that hono uses). B0 runs hono on it on node, node --jitless and
// ep9rt (ep9rt has no fetch classes yet), so that the same JS runs on every engine.
//
//   import { install } from './shim.mjs'; install(globalThis);   // sets Headers, Request, Response
//
// Form (R40 3.5, from the A-2 read DL BOUNDARY-JS-READ): each object has one private field #s
// that holds one plain record; an accessor does at most 1 private-name operation; no closure is
// made per call. Not in the shim (they throw TypeError 'not in the B0 shim'): blob(), formData(),
// Request.signal, a stream body, a Blob or FormData body.
//
// Two forms of the shim differ from WHATWG on purpose (R40 3.4, F1 and F6):
// - a Request keeps its url as given (no URL parse): the server makes the URL string once. The
//   url must be an absolute URL in its normal form (B0 gives 'http://localhost' + the path).
// - a Request makes its Headers at the first read of `headers` (lazy headers); an init headers
//   record is read then.
// A body is a handle (a ShimBody) that holds the text or the bytes; `body` gives that handle, and
// `new Response(other.body, other)` takes it. The used flag is on the handle, as the disturbed
// flag is on a stream.

const NOT_IN_SHIM = 'not in the B0 shim';
const TEXT_PLAIN = 'text/plain;charset=UTF-8';
const FORM_URLENCODED = 'application/x-www-form-urlencoded;charset=UTF-8';
const TOKEN = /^[!#$%&'*+\-.^_`|~0-9a-z]+$/;
const BAD_VALUE = /[\0\r\n]/;
const EDGE_WS = /^[\t\n\r ]+|[\t\n\r ]+$/g;
const METHODS = { DELETE: 'DELETE', GET: 'GET', HEAD: 'HEAD', OPTIONS: 'OPTIONS', POST: 'POST', PUT: 'PUT' };
const FORBIDDEN_METHODS = { CONNECT: 1, TRACE: 1, TRACK: 1 };
const NULL_BODY_STATUS = { 101: 1, 103: 1, 204: 1, 205: 1, 304: 1 };

let encoder = null;
let decoder = null;

function headerName(name) {
  const n = String(name).toLowerCase();
  if (!TOKEN.test(n)) throw new TypeError(`Headers: "${name}" is an invalid header name.`);
  return n;
}

function headerValue(value) {
  let v = String(value);
  const n = v.length;
  if (n !== 0) {
    const a = v.charCodeAt(0);
    const b = v.charCodeAt(n - 1);
    if (a === 32 || a === 9 || a === 10 || a === 13 || b === 32 || b === 9 || b === 10 || b === 13) v = v.replace(EDGE_WS, '');
  }
  if (BAD_VALUE.test(v)) throw new TypeError(`Headers: "${value}" is an invalid header value.`);
  return v;
}

function byName(a, b) {
  return a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0;
}

/** The sorted and combined pairs of a header record (WHATWG "sort and combine"; the set-cookie
 * values one by one). */
function pairsOf(s) {
  const out = [];
  for (const [k, v] of s.map) out.push([k, v]);
  for (const c of s.cookies) out.push(['set-cookie', c]);
  if (out.length > 1) out.sort(byName);
  return out;
}

/** The header list state: map holds lower-case name -> combined value (no set-cookie);
 * cookies holds the set-cookie values in order. */
function headerRecord() {
  return { map: new Map(), cookies: [] };
}

function appendTo(s, name, value) {
  const n = headerName(name);
  const v = headerValue(value);
  if (n === 'set-cookie') s.cookies.push(v);
  else {
    const old = s.map.get(n);
    s.map.set(n, old === undefined ? v : `${old}, ${v}`);
  }
}

export class Headers {
  #s;

  constructor(init) {
    const s = headerRecord();
    this.#s = s;
    if (init === undefined) return;
    if (init === null || (typeof init !== 'object' && typeof init !== 'function')) {
      throw new TypeError('Headers constructor: the argument is not a sequence of pairs or a record.');
    }
    if (init instanceof Headers) {
      const o = Headers.record(init);
      for (const [k, v] of o.map) s.map.set(k, v);
      for (const c of o.cookies) s.cookies.push(c);
    } else if (typeof init[Symbol.iterator] === 'function') {
      for (const pair of init) {
        const p = [...pair];
        if (p.length !== 2) throw new TypeError(`Headers constructor: expected name/value pair to be length 2, found ${p.length}.`);
        appendTo(s, p[0], p[1]);
      }
    } else {
      for (const k of Object.keys(init)) appendTo(s, k, init[k]);
    }
  }

  /** The record of a shim Headers (the brand check throws a TypeError for any other value). */
  static record(h) {
    return h.#s;
  }

  append(name, value) {
    appendTo(this.#s, name, value);
  }

  delete(name) {
    const s = this.#s;
    const n = headerName(name);
    if (n === 'set-cookie') s.cookies.length = 0;
    else s.map.delete(n);
  }

  get(name) {
    const s = this.#s;
    const n = headerName(name);
    if (n === 'set-cookie') return s.cookies.length === 0 ? null : s.cookies.join(', ');
    const v = s.map.get(n);
    return v === undefined ? null : v;
  }

  getSetCookie() {
    return this.#s.cookies.slice();
  }

  has(name) {
    const s = this.#s;
    const n = headerName(name);
    return n === 'set-cookie' ? s.cookies.length !== 0 : s.map.has(n);
  }

  set(name, value) {
    const s = this.#s;
    const n = headerName(name);
    const v = headerValue(value);
    if (n === 'set-cookie') {
      s.cookies.length = 0;
      s.cookies.push(v);
    } else s.map.set(n, v);
  }

  entries() {
    return pairsOf(this.#s)[Symbol.iterator]();
  }

  keys() {
    const p = pairsOf(this.#s);
    for (let i = 0; i < p.length; i++) p[i] = p[i][0];
    return p[Symbol.iterator]();
  }

  values() {
    const p = pairsOf(this.#s);
    for (let i = 0; i < p.length; i++) p[i] = p[i][1];
    return p[Symbol.iterator]();
  }

  forEach(callback, thisArg) {
    if (typeof callback !== 'function') throw new TypeError('Headers.forEach: the callback is not a function.');
    const p = pairsOf(this.#s);
    for (let i = 0; i < p.length; i++) callback.call(thisArg, p[i][1], p[i][0], this);
  }

  [Symbol.iterator]() {
    return pairsOf(this.#s)[Symbol.iterator]();
  }

  get [Symbol.toStringTag]() {
    return 'Headers';
  }
}

/** A body handle: the record { text, bytes, used } (one of text and bytes is set). */
export class ShimBody {
  #s;

  constructor(rec) {
    this.#s = rec;
  }

  /** The record of a body handle (the brand check throws a TypeError for any other value). */
  static record(b) {
    return b.#s;
  }

  get locked() {
    return false;
  }

  getReader() {
    throw new TypeError(NOT_IN_SHIM);
  }
}

/** The body of an init: [handle or null, default content type or null]. */
function extractBody(body) {
  if (body === undefined || body === null) return [null, null];
  if (typeof body === 'string') return [new ShimBody({ text: body, bytes: null, used: false }), TEXT_PLAIN];
  if (typeof body === 'object') {
    if (body instanceof ShimBody) {
      if (ShimBody.record(body).used) throw new TypeError('Response body object should not be disturbed or locked');
      return [body, null];
    }
    if (body instanceof ArrayBuffer) return [new ShimBody({ text: null, bytes: new Uint8Array(body.slice(0)), used: false }), null];
    if (ArrayBuffer.isView(body)) {
      const bytes = new Uint8Array(body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength));
      return [new ShimBody({ text: null, bytes, used: false }), null];
    }
    if (typeof URLSearchParams === 'function' && body instanceof URLSearchParams) {
      return [new ShimBody({ text: body.toString(), bytes: null, used: false }), FORM_URLENCODED];
    }
    if (typeof body.getReader === 'function' || typeof body.arrayBuffer === 'function' || typeof body.getAll === 'function') {
      throw new TypeError(NOT_IN_SHIM);
    }
  }
  return [new ShimBody({ text: String(body), bytes: null, used: false }), TEXT_PLAIN];
}

/** Marks the body used; the record, or null for no body. Throws a TypeError when used before. */
function takeBody(handle) {
  if (handle === null) return null;
  const rec = ShimBody.record(handle);
  if (rec.used) throw new TypeError('Body is unusable: Body has already been read');
  rec.used = true;
  return rec;
}

function textOf(rec) {
  if (rec === null) return '';
  if (rec.text !== null) return rec.text;
  decoder ??= new TextDecoder();
  return decoder.decode(rec.bytes);
}

function bufferOf(rec) {
  if (rec === null) return new ArrayBuffer(0);
  if (rec.bytes !== null) return rec.bytes.buffer.slice(rec.bytes.byteOffset, rec.bytes.byteOffset + rec.bytes.byteLength);
  encoder ??= new TextEncoder();
  return encoder.encode(rec.text).buffer;
}

function readText(handle) {
  try {
    return Promise.resolve(textOf(takeBody(handle)));
  } catch (e) {
    return Promise.reject(e);
  }
}

function readJson(handle) {
  try {
    return Promise.resolve(JSON.parse(textOf(takeBody(handle))));
  } catch (e) {
    return Promise.reject(e);
  }
}

function readBuffer(handle) {
  try {
    return Promise.resolve(bufferOf(takeBody(handle)));
  } catch (e) {
    return Promise.reject(e);
  }
}

function isUsed(handle) {
  return handle !== null && ShimBody.record(handle).used;
}

function methodOf(m) {
  const s = String(m);
  const up = s.toUpperCase();
  if (FORBIDDEN_METHODS[up] === 1) throw new TypeError(`'${s}' HTTP method is unsupported.`);
  if (!TOKEN.test(s.toLowerCase())) throw new TypeError(`'${s}' is not a valid HTTP method.`);
  return METHODS[up] ?? s;
}

/** The headers of a request record, made at the first read. */
function requestHeaders(s) {
  if (s.headers === null) {
    const h = new Headers(s.hinit === null ? undefined : s.hinit);
    if (s.ctype !== null && !h.has('content-type')) h.set('content-type', s.ctype);
    s.headers = h;
    s.hinit = null;
  }
  return s.headers;
}

export class Request {
  #s;

  constructor(input, init) {
    // s: { method, url, headers (a Headers or null until the first read), hinit (the init
    // headers until then), ctype (the default content type of the body or null), body (a handle
    // or null) }
    let s;
    if (input instanceof Request) {
      const o = Request.record(input);
      s = { method: o.method, url: o.url, headers: null, hinit: requestHeaders(o), ctype: null, body: o.body };
    } else {
      s = { method: 'GET', url: String(input), headers: null, hinit: null, ctype: null, body: null };
    }
    if (init !== undefined && init !== null) {
      if (init.method !== undefined) s.method = methodOf(init.method);
      if (init.headers !== undefined) s.hinit = init.headers;
      if (init.signal !== undefined && init.signal !== null) throw new TypeError(NOT_IN_SHIM);
      if (init.body !== undefined && init.body !== null) {
        if (s.method === 'GET' || s.method === 'HEAD') throw new TypeError('Request with GET/HEAD method cannot have body.');
        const [b, ct] = extractBody(init.body);
        s.body = b;
        s.ctype = ct;
      }
    }
    this.#s = s;
  }

  /** The record of a shim Request (the brand check throws a TypeError for any other value). */
  static record(r) {
    return r.#s;
  }

  get method() {
    return this.#s.method;
  }

  get url() {
    return this.#s.url;
  }

  get headers() {
    return requestHeaders(this.#s);
  }

  get body() {
    return this.#s.body;
  }

  get bodyUsed() {
    return isUsed(this.#s.body);
  }

  get signal() {
    throw new TypeError(NOT_IN_SHIM);
  }

  text() {
    return readText(this.#s.body);
  }

  json() {
    return readJson(this.#s.body);
  }

  arrayBuffer() {
    return readBuffer(this.#s.body);
  }

  blob() {
    throw new TypeError(NOT_IN_SHIM);
  }

  formData() {
    throw new TypeError(NOT_IN_SHIM);
  }

  clone() {
    const s = this.#s;
    if (isUsed(s.body)) throw new TypeError('Request.clone: Body has already been consumed.');
    const r = new Request(this);
    const c = Request.record(r);
    if (s.body !== null) {
      const o = ShimBody.record(s.body);
      c.body = new ShimBody({ text: o.text, bytes: o.bytes, used: false });
    }
    return r;
  }

  get [Symbol.toStringTag]() {
    return 'Request';
  }
}

export class Response {
  #s;

  constructor(body = null, init = undefined) {
    // s: { status, statusText, headers (a Headers), body (a handle or null) }
    let status = 200;
    let statusText = '';
    let headers;
    if (init !== undefined && init !== null) {
      const h = init.headers;
      const st = init.status;
      const tx = init.statusText;
      if (st !== undefined) {
        status = Math.trunc(Number(st));
        if (!(status >= 200 && status <= 599)) throw new RangeError('init["status"] must be in the range of 200 to 599, inclusive.');
      }
      if (tx !== undefined) statusText = String(tx);
      headers = new Headers(h);
    } else headers = new Headers();
    const [b, ct] = extractBody(body);
    if (b !== null && NULL_BODY_STATUS[status] === 1) throw new TypeError(`Response constructor: Invalid response status code ${status}`);
    if (ct !== null && !headers.has('content-type')) headers.set('content-type', ct);
    this.#s = { status, statusText, headers, body: b };
  }

  /** The record of a shim Response (the brand check throws a TypeError for any other value). */
  static record(r) {
    return r.#s;
  }

  get status() {
    return this.#s.status;
  }

  get ok() {
    const st = this.#s.status;
    return st >= 200 && st <= 299;
  }

  get statusText() {
    return this.#s.statusText;
  }

  get headers() {
    return this.#s.headers;
  }

  get body() {
    return this.#s.body;
  }

  get bodyUsed() {
    return isUsed(this.#s.body);
  }

  get type() {
    return 'default';
  }

  get redirected() {
    return false;
  }

  get url() {
    return '';
  }

  text() {
    return readText(this.#s.body);
  }

  json() {
    return readJson(this.#s.body);
  }

  arrayBuffer() {
    return readBuffer(this.#s.body);
  }

  blob() {
    throw new TypeError(NOT_IN_SHIM);
  }

  formData() {
    throw new TypeError(NOT_IN_SHIM);
  }

  get [Symbol.toStringTag]() {
    return 'Response';
  }
}

/** Sets g.Headers, g.Request and g.Response to the shim classes (as data properties: writable,
 * not enumerable, configurable, as the native ones). On node it replaces the native classes. */
export function install(g) {
  for (const [k, v] of [['Headers', Headers], ['Request', Request], ['Response', Response]]) {
    Object.defineProperty(g, k, { value: v, writable: true, enumerable: false, configurable: true });
  }
  return g;
}
