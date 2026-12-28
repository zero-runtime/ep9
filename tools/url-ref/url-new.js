// ep9 code (research 38 section 10, aim S-B; phase U5c): the JS workload of the URL speed read.
// ep9rt and node run it; tools/url-ref/speed.mjs runs it in paired rounds on the VM (never CI).
// The twins j1-j10 copy the JS form that the class had until 2026-12-27 (crates/ep9_rt/src/web/lib/url.js,
// only in the git history now); the class is Rust code since (crates/ep9_rt/src/web/url/class.rs).
//
//   ep9rt url-new.js <list> <mode> <passes>         node [--jitless] url-new.js <list> <mode> <passes>
//   ep9rt url-new.js <list> dump                    one line per URL: its href, or "fail"
//
//   <list>   one URL per line, UTF-8; empty lines are skipped (the list of speed.mjs sblist: the
//            DS1 lines of urlbench sets that node and ep9rt both parse to the same href)
//   <mode>   the loop body for each URL s. S-B is href; the 4 modes are the boundary workloads:
//            end-to-end URL-class timings. A step (a mode - the one before it) is an API
//            difference, not one of the component costs of R38 section 10.3 (in the default build
//            ep9_rt has no host function for its steps 1 and 2; the modes s1-s4 use the global
//            ep9UrlBench of a build with --features url-bench; tools/url-ref/README.md):
//              loop      sum += s.length               the loop and the list, no URL work
//              canparse  URL.canParse(s)               + the call (JS wrapper, host call), the
//                                                      view and can_parse (the check path, no
//                                                      href buffer: not a full parse)
//              new       new URL(s)                    + parse - can_parse, the 9 numbers, the
//                                                      href string and the URL object
//              href      new URL(s).href               + the getter and the checksum (sum +=
//                                                      length, mix): aim S-B
//            The A-1 split (R39 ticket A-1; tools/url-ref/README.md "The A-1 split"): 9 more
//            modes. s1-s4 call the 4 steps of R38 section 10.3 (ep9rt --features url-bench only;
//            another engine exits 2); j1-j5 are JS twins of the parts of new URL(s).href that are
//            JS (no host call; ep9rt and node):
//              s1        ep9UrlBench.echo(s, undefined, out)       step 1: the host call
//              s2        ep9UrlBench.scan(s, undefined, out)       + string args, flatten, view,
//                                                                  ASCII scan
//              s3        ep9UrlBench.scanParse(s, undefined, out)  + ep9_url::parse
//              s4        ep9UrlBench.parse(s, undefined, out)      + the 9 numbers and the href
//                                                                  string (= n.parse)
//              s4n       ep9UrlBench.parseNoNumbers(s, undefined, out)  s4 without the 9 numbers
//                                                                  (R39 ticket A-3): share9 =
//                                                                  s4 - s4n
//              j1        new A1TwinPrivate(s)    the URL constructor without the host call and
//                                                the new URLContext: 3 private fields, a
//                                                private method (the brand), the #context set
//              j2        new A1TwinPublic(s)     the j1 class with public fields
//              j3        ring[i & 15].href       the href getter (a private method call, 2
//                                                private gets) on 16 made objects that hold
//                                                the hrefs of new URL + the href checksum
//              j4        new TwinContext(s)      URLContext: a new object, 9 array loads, 10
//                                                named stores
//              j5        twinBinding.echo(s, undefined, out)   an empty JS method call (the base
//                                                of step 1)
//            The A-2 probes (R39 ticket A-2; tools/url-ref/README.md "The A-2 residual and class
//            reads"): 11 more modes. j8, j9, j10 and j16 call ep9UrlBench too (another engine
//            exits 2); the others run on ep9rt and node. "Dict" = a class after the 2 moves of
//            lib/url.js (its members re-defined enumerable: an attribute change, so ep9_vm puts
//            the class or its prototype in dictionary mode):
//              j6        new A2TwinPrivateDict(s)   U1 = j6 - j1: a cold construct of a
//                                                   dictionary-mode class, against j1's IC hit
//              j7        ringDict[i & 15].href      U2 = j7 - j3: a SLOW accessor get on a
//                                                   dictionary-mode prototype with URL.prototype's
//                                                   keys, against j3's GETTER hit (+ the checksum)
//              j8        s4, j1, j4 and j3 in one loop body    I = j8 - pred: the 4 parts run
//                                                   together
//              j9        j8 with A2TwinPrivateDict and ringDict   X = j9 - j8 - U1 - U2: U1 and
//                                                   U2 inside the one body, beyond their
//                                                   separate values
//              j10       new A2CopyURL(s).href      a copy of lib/url.js's S-B path, both moves
//                                                   in: N = j10 - j9, what the real path does
//                                                   beyond the twins; L = href - j10, the real
//                                                   URL beyond its copy
//              j11       A2StaticDict.canParse(s)   with j12, U5 = j11 - j12: the SLOW static
//                                                   get that the canparse cell pays
//              j12       A2StaticFast.canParse(s)   the fast base of U5
//              j13       new TwinContextInline(s)   URLContext in the C1 form (it stores its 10
//                                                   fields itself): C1 bound = j4 - j13
//              j14       new A2TwinMin(s)           S-MIN construct: 1 private field, no brand, a
//                                                   new 12-field state in the C1 form; bound =
//                                                   j1 + j13 - j14 - loop
//              j15       ringMin[i & 15].href       S-MIN getter: a try-wrapped #context get, an
//                                                   IC flag check, the href load; bound = j3 - j15
//              j16       j8 with ep9UrlBench.echo   I0 = j16 - (s1 + net j1 + net j4 + net j3):
//                                                   I without the Rust parse and the href string
//   <passes> timed passes, after one untimed pass that gives the check values; every pass must
//            give them again (so no engine can drop the loop body)
//
// stdout, one line, the same on every engine for one list (speed.mjs checks it on every run, the
// --expect-stdout rule of ep9-bench):
//   url-new mode=<mode> urls=<n> passes=<p> sum=<sum> mix=<mix>
//     sum: loop the UTF-16 length of the URLs; canparse the URLs that canParse takes; new the
//     URLs parsed; href the UTF-16 length of the hrefs. mix (href only, else 0): per URL
//     mix = mix * 31 + the code unit in the middle of the href, as uint32. s1-s4, s4n, j1, j2,
//     j4, j5: the URLs whose call gives a value (s4, s4n: the URLs that parse); j3: the sum and mix of
//     href over the hrefs of the 16 ring objects (ring[k] holds new URL(urls[k % n]).href, the
//     string the href mode checksums for that URL). j6, j11-j14: the URLs whose call gives a
//     value; j7, j15: as j3 (their rings hold the same hrefs); j8, j9, j16: 3 per URL that parses
//     (s1: per URL) plus j3's sum, and j3's mix; j10: as href
// stderr: url-new ns=<the nanoseconds of the timed passes, process.hrtime.bigint()>
// A URL that does not parse throws in the modes new and href (exit 1): the list holds none.
'use strict';

const fs = require('node:fs');

const MODES = ['loop', 'canparse', 'new', 'href'];
const USAGE =
  'usage: url-new.js <list> <loop|canparse|new|href|s1|s2|s3|s4|s4n|j1|j2|j3|j4|j5|j6|j7|j8|j9|j10|j11|j12|j13|j14|j15|j16> <passes> | url-new.js <list> dump';

function fail(why) {
  process.stderr.write(`url-new: ${why}\n`);
  process.exit(2);
}

/** One pass of `mode` over `urls`: [sum, mix]. */
function pass(mode, urls) {
  let sum = 0;
  let mix = 0;
  switch (mode) {
    case 'loop':
      for (let i = 0; i < urls.length; i++) sum += urls[i].length;
      break;
    case 'canparse':
      for (let i = 0; i < urls.length; i++) if (URL.canParse(urls[i])) sum++;
      break;
    case 'new':
      for (let i = 0; i < urls.length; i++) if (new URL(urls[i])) sum++;
      break;
    case 'href':
      for (let i = 0; i < urls.length; i++) {
        const h = new URL(urls[i]).href;
        sum += h.length;
        mix = (Math.imul(mix, 31) + h.charCodeAt(h.length >> 1)) >>> 0;
      }
      break;
  }
  return [sum, mix];
}

// ---- the A-1 split (R39 ticket A-1; tools/url-ref/README.md "The A-1 split") ----
const SPLIT_MODES = ['s1', 's2', 's3', 's4', 'j1', 'j2', 'j3', 'j4', 'j5'];
const STEP_MODES = ['s1', 's2', 's3', 's4'];

// s1-s4: the host functions of an ep9rt built with --features url-bench
// (crates/ep9_rt/src/web/url/bench.rs).
const bench = globalThis.ep9UrlBench;
// The holder of the 9 numbers: a plain array of 9, as lib/url.js urlComponents.
const benchOut = [0, 0, 0, 0, 0, 0, 0, 0, 0];

// j4: lib/url.js setURLContextFromBinding and URLContext (crates/ep9_rt/src/web/lib/url.js), with
// a fixed holder (the numbers of https://www.example.com/path; 4294967295 = omitted).
const twinComponents = [6, 8, 8, 23, 4294967295, 23, 4294967295, 4294967295, 2];
function setTwinContext(ctx, href) {
  const c = twinComponents;
  ctx.href = href;
  ctx.protocol_end = c[0];
  ctx.username_end = c[1];
  ctx.host_start = c[2];
  ctx.host_end = c[3];
  ctx.pathname_start = c[5];
  ctx.search_start = c[6];
  ctx.hash_start = c[7];
  ctx.port = c[4];
  ctx.scheme_type = c[8];
}
class TwinContext {
  static #omitted = 4294967295;
  constructor(href) {
    if (href === undefined) {
      this.href = '';
      this.protocol_end = 0;
      this.username_end = 0;
      this.host_start = 0;
      this.host_end = 0;
      this.pathname_start = 0;
      this.search_start = 0;
      this.hash_start = 0;
      this.port = 0;
      this.scheme_type = 1;
      return;
    }
    setTwinContext(this, href);
  }
  get hasPort() {
    return this.port !== TwinContext.#omitted;
  }
  get hasSearch() {
    return this.search_start !== TwinContext.#omitted;
  }
  get hasHash() {
    return this.hash_start !== TwinContext.#omitted;
  }
}
const twinContext = new TwinContext('https://www.example.com/path');
const twinNoContext = new TwinContext();

// j1, j3: lib/url.js class URL, its constructor with the host call taken out (s1-s4 hold it)
// and new URLContext taken out (j4 holds it); 3 private fields and a private method (the brand).
class TwinPrivate {
  #context;
  #searchParams;
  #searchParamsModified;

  constructor(input, base = undefined, parseSymbol = undefined) {
    if (arguments.length === 0) {
      throw new TypeError('url-new: twin: no input');
    }
    if (typeof input !== 'string') {
      input = `${input}`;
    }
    if (base !== undefined && typeof base !== 'string') {
      base = `${base}`;
    }
    let href;
    if (arguments.length < 3) {
      href = input; // lib/url.js: n.parse(input, base, urlComponents): modes s1-s4
      if (href === undefined) {
        throw new TypeError('url-new: twin: no href');
      }
    } else {
      href = parseSymbol === undefined ? input : undefined;
    }
    this.#context = href ? twinContext : twinNoContext; // lib/url.js: new URLContext(href): mode j4
  }

  // The j3 set-up only (untimed): an object with its own context.
  static withContext(input, context) {
    const o = new TwinPrivate(input);
    o.#context = context;
    return o;
  }

  #ensureSearchParamsUpdated() {
    if (this.#searchParamsModified) {
      this.#searchParamsModified = false;
    }
  }

  get href() {
    this.#ensureSearchParamsUpdated();
    return this.#context.href;
  }
}

// j2: the same class with public fields and a public method (no private name, no brand).
class TwinPublic {
  context;
  searchParams;
  searchParamsModified;

  constructor(input, base = undefined, parseSymbol = undefined) {
    if (arguments.length === 0) {
      throw new TypeError('url-new: twin: no input');
    }
    if (typeof input !== 'string') {
      input = `${input}`;
    }
    if (base !== undefined && typeof base !== 'string') {
      base = `${base}`;
    }
    let href;
    if (arguments.length < 3) {
      href = input;
      if (href === undefined) {
        throw new TypeError('url-new: twin: no href');
      }
    } else {
      href = parseSymbol === undefined ? input : undefined;
    }
    this.context = href ? twinContext : twinNoContext;
  }

  ensureSearchParamsUpdated() {
    if (this.searchParamsModified) {
      this.searchParamsModified = false;
    }
  }

  get href() {
    this.ensureSearchParamsUpdated();
    return this.context.href;
  }
}

// j5: an empty JS method call with the arguments of s1 (the base of step 1).
const twinBinding = {
  echo(input, base, out) {
    return input;
  },
};

// ---- the A-2 probes (R39 ticket A-2; tools/url-ref/README.md "The A-2 residual and class reads") ----
const A2_MODES = ['j6', 'j7', 'j8', 'j9', 'j10', 'j11', 'j12', 'j13', 'j14', 'j15', 'j16'];
// The step of the A-3 read (R39 ticket A-3; tools/url-ref/README.md "The A-3 boundary VM read").
const A3_MODES = ['s4n'];
// The modes that need the bench host functions (an engine without them exits 2).
const BENCH_MODES = [...STEP_MODES, 'j8', 'j9', 'j10', 'j16', 's4n'];

// j6, j7, j9: the j1/j3 class after the 2 moves of lib/url.js (the 2 ObjectDefineProperties after
// class URL: an attribute change of a class member, so ep9_vm moves the object to dictionary mode).
// Its prototype has the members of URL.prototype in lib/url.js's order (stub bodies off the timed
// path), and the move is lib/url.js's: at the move it holds 16 keys, as URL.prototype does, so
// ep9_vm gives it the same kind of table (above 8 keys: PROPS_INDEXED, a hash probe; with 2 keys it
// would be a PROPS table, a linear scan) and j7's SLOW get pays url.js's lookup.
const twinEnumerable = Object.freeze({ __proto__: null, enumerable: true });
class TwinPrivateDict {
  #context;
  #searchParams;
  #searchParamsModified;

  constructor(input, base = undefined, parseSymbol = undefined) {
    if (arguments.length === 0) {
      throw new TypeError('url-new: twin: no input');
    }
    if (typeof input !== 'string') {
      input = `${input}`;
    }
    if (base !== undefined && typeof base !== 'string') {
      base = `${base}`;
    }
    let href;
    if (arguments.length < 3) {
      href = input; // lib/url.js: n.parse(input, base, urlComponents): modes s1-s4
      if (href === undefined) {
        throw new TypeError('url-new: twin: no href');
      }
    } else {
      href = parseSymbol === undefined ? input : undefined;
    }
    this.#context = href ? twinContext : twinNoContext; // lib/url.js: new URLContext(href): mode j4
  }

  // The j7 and j9 set-up only (untimed): an object with its own context.
  static withContext(input, context) {
    const o = new TwinPrivateDict(input);
    o.#context = context;
    return o;
  }

  [Symbol.for('nodejs.util.inspect.custom')]() {
    return 'TwinPrivateDict';
  }

  #ensureSearchParamsUpdated() {
    if (this.#searchParamsModified) {
      this.#searchParamsModified = false;
    }
  }

  toString() {
    return '';
  }

  get href() {
    this.#ensureSearchParamsUpdated();
    return this.#context.href;
  }

  set href(value) {}

  get origin() {
    return '';
  }

  get protocol() {
    return '';
  }

  set protocol(value) {}

  get username() {
    return '';
  }

  set username(value) {}

  get password() {
    return '';
  }

  set password(value) {}

  get host() {
    return '';
  }

  set host(value) {}

  get hostname() {
    return '';
  }

  set hostname(value) {}

  get port() {
    return '';
  }

  set port(value) {}

  get pathname() {
    return '';
  }

  set pathname(value) {}

  get search() {
    return '';
  }

  set search(value) {}

  get searchParams() {
    return null;
  }

  get hash() {
    return '';
  }

  set hash(value) {}

  toJSON() {
    return '';
  }
}
Object.defineProperties(TwinPrivateDict.prototype, {
  [Symbol.toStringTag]: { __proto__: null, configurable: true, value: 'URL' },
  toString: twinEnumerable,
  href: twinEnumerable,
  origin: twinEnumerable,
  protocol: twinEnumerable,
  username: twinEnumerable,
  password: twinEnumerable,
  host: twinEnumerable,
  hostname: twinEnumerable,
  port: twinEnumerable,
  pathname: twinEnumerable,
  search: twinEnumerable,
  searchParams: twinEnumerable,
  hash: twinEnumerable,
  toJSON: twinEnumerable,
});
Object.defineProperties(TwinPrivateDict, {
  withContext: { __proto__: null, configurable: true, writable: true, enumerable: true },
});

// j11, j12: a static method on a dictionary-mode class and on a fast one (the same body).
class StaticDict {
  static canParse(url, base = undefined) {
    return typeof url === 'string';
  }
}
Object.defineProperties(StaticDict, {
  canParse: { __proto__: null, configurable: true, writable: true, enumerable: true },
});
class StaticFast {
  static canParse(url, base = undefined) {
    return typeof url === 'string';
  }
}

// j13: URLContext in the C1 form: the constructor stores the 10 fields itself, in the order of
// setTwinContext (lib/url.js setURLContextFromBinding), with no second call.
class TwinContextInline {
  static #omitted = 4294967295;
  constructor(href) {
    if (href === undefined) {
      this.href = '';
      this.protocol_end = 0;
      this.username_end = 0;
      this.host_start = 0;
      this.host_end = 0;
      this.pathname_start = 0;
      this.search_start = 0;
      this.hash_start = 0;
      this.port = 0;
      this.scheme_type = 1;
      return;
    }
    const c = twinComponents;
    this.href = href;
    this.protocol_end = c[0];
    this.username_end = c[1];
    this.host_start = c[2];
    this.host_end = c[3];
    this.pathname_start = c[5];
    this.search_start = c[6];
    this.hash_start = c[7];
    this.port = c[4];
    this.scheme_type = c[8];
  }
  get hasPort() {
    return this.port !== TwinContextInline.#omitted;
  }
  get hasSearch() {
    return this.search_start !== TwinContextInline.#omitted;
  }
  get hasHash() {
    return this.hash_start !== TwinContextInline.#omitted;
  }
}

// j14, j15: S-MIN (the A-2 plan's P2-C3): the state is the URLContext in the C1 form plus the
// URLSearchParams link (2 public fields); the URL class has 1 private field and no private
// method (no brand); the getter wraps its one private get to keep the brand text.
class TwinState {
  static #omitted = 4294967295;
  constructor(href) {
    if (href === undefined) {
      this.href = '';
      this.protocol_end = 0;
      this.username_end = 0;
      this.host_start = 0;
      this.host_end = 0;
      this.pathname_start = 0;
      this.search_start = 0;
      this.hash_start = 0;
      this.port = 0;
      this.scheme_type = 1;
      this.searchParams = undefined;
      this.searchParamsModified = false;
      return;
    }
    const c = twinComponents;
    this.href = href;
    this.protocol_end = c[0];
    this.username_end = c[1];
    this.host_start = c[2];
    this.host_end = c[3];
    this.pathname_start = c[5];
    this.search_start = c[6];
    this.hash_start = c[7];
    this.port = c[4];
    this.scheme_type = c[8];
    this.searchParams = undefined;
    this.searchParamsModified = false;
  }
  get hasPort() {
    return this.port !== TwinState.#omitted;
  }
  get hasSearch() {
    return this.search_start !== TwinState.#omitted;
  }
  get hasHash() {
    return this.hash_start !== TwinState.#omitted;
  }
}
function twinEnsureSearchParamsUpdated(st) {
  if (st.searchParamsModified) {
    st.searchParamsModified = false;
  }
}
function twinReceiverError(self) {
  return new TypeError(self == null ? `Cannot read properties of ${self} (reading '#<brand>')` : 'Receiver must be an instance of class URL');
}
class TwinMin {
  #context;

  constructor(input, base = undefined, parseSymbol = undefined) {
    if (arguments.length === 0) {
      throw new TypeError('url-new: twin: no input');
    }
    if (typeof input !== 'string') {
      input = `${input}`;
    }
    if (base !== undefined && typeof base !== 'string') {
      base = `${base}`;
    }
    let href;
    if (arguments.length < 3) {
      href = input; // lib/url.js: n.parse(input, base, urlComponents): modes s1-s4
      if (href === undefined) {
        throw new TypeError('url-new: twin: no href');
      }
    } else {
      href = parseSymbol === undefined ? input : undefined;
    }
    this.#context = href ? new TwinState(href) : new TwinState();
  }

  // The j15 set-up only (untimed): an object with its own state.
  static withContext(input, state) {
    const o = new TwinMin(input);
    o.#context = state;
    return o;
  }

  get href() {
    let st;
    try {
      st = this.#context;
    } catch {
      throw twinReceiverError(this);
    }
    if (st.searchParamsModified) twinEnsureSearchParamsUpdated(st);
    return st.href;
  }
}

// j10: a copy of lib/url.js's S-B path: setURLContextFromBinding, URLContext, class URL and the 2
// ObjectDefineProperties after it (crates/ep9_rt/src/web/lib/url.js). The code of the
// constructor, the static block, the 4 private methods, toString, get href, toJSON, static parse
// and static canParse is as there (node's comments left out), with these names swapped in:
//   n -> copyN, urlComponents -> copyComponents, URLContext -> CopyContext,
//   setURLContextFromBinding -> setCopyContext, URL -> CopyURL, the 3 symbols of the constructor
//   -> 3 local symbols, customInspectSymbol -> Symbol.for('nodejs.util.inspect.custom'),
//   kEnumerableProperty -> copyEnumerable, SymbolToStringTag -> Symbol.toStringTag,
//   ObjectDefineProperties -> Object.defineProperties, isURLInstance and
//   setURLSearchParamsModified -> 2 local lets, ERR_MISSING_ARGS / invalidURLFromBinding ->
//   a TypeError, n.pathToFileURL(...) -> copyN.parse(input, base, copyComponents) (never taken),
//   call(StringPrototypeSlice, s, a, b) -> s.slice(a, b), n.update(href, ...) -> href,
//   setURLSearchParams -> a no-op stub.
// The members off the S-B path have stub bodies, with the same keys in the same order, so that
// CopyURL.prototype's dictionary holds as many entries as URL.prototype's. copyN.parse is the
// Rust function of n.parse (crates/ep9_rt/src/web/url/bench.rs: parse = host_parse).
const copyN = { parse: bench === undefined ? undefined : bench.parse };
const copyComponents = [0, 0, 0, 0, 0, 0, 0, 0, 0];
const copyEnumerable = Object.freeze({ __proto__: null, enumerable: true });
const copyParseURLSymbol = Symbol('kParseURL');
const copyCreateURLFromPosixPathSymbol = Symbol('kCreateURLFromPosixPath');
const copyCreateURLFromWindowsPathSymbol = Symbol('kCreateURLFromWindowsPath');
function copySetURLSearchParams(usp, search) {}
let copySetURLSearchParamsModified;
let copyIsURLInstance;

function setCopyContext(ctx, href) {
  const c = copyComponents;
  ctx.href = href;
  ctx.protocol_end = c[0];
  ctx.username_end = c[1];
  ctx.host_start = c[2];
  ctx.host_end = c[3];
  ctx.pathname_start = c[5];
  ctx.search_start = c[6];
  ctx.hash_start = c[7];
  ctx.port = c[4];
  ctx.scheme_type = c[8];
}

class CopyContext {
  static #omitted = 4294967295;

  constructor(href) {
    if (href === undefined) {
      this.href = '';
      this.protocol_end = 0;
      this.username_end = 0;
      this.host_start = 0;
      this.host_end = 0;
      this.pathname_start = 0;
      this.search_start = 0;
      this.hash_start = 0;
      this.port = 0;
      this.scheme_type = 1;
      return;
    }
    setCopyContext(this, href);
  }

  get hasPort() {
    return this.port !== CopyContext.#omitted;
  }

  get hasSearch() {
    return this.search_start !== CopyContext.#omitted;
  }

  get hasHash() {
    return this.hash_start !== CopyContext.#omitted;
  }
}

class CopyURL {
  #context;
  #searchParams;
  #searchParamsModified;

  static {
    copyIsURLInstance = (value) => typeof value === 'object' && value !== null && #context in value;

    copySetURLSearchParamsModified = (obj) => {
      obj.#searchParamsModified = true;

      if (obj.#context.hasSearch) {
        obj.#updateContext(obj.#context.href);
      }
    };
  }

  constructor(input, base = undefined, parseSymbol = undefined) {
    if (arguments.length === 0) {
      throw new TypeError('url-new: copy: no input');
    }

    if (typeof input !== 'string') {
      input = `${input}`;
    }

    if (base !== undefined && typeof base !== 'string') {
      base = `${base}`;
    }

    let href;
    if (arguments.length < 3) {
      href = copyN.parse(input, base, copyComponents);
      if (href === undefined) {
        throw new TypeError('url-new: copy: invalid URL');
      }
    } else {
      const raiseException = parseSymbol !== copyParseURLSymbol;
      const interpretAsWindowsPath = parseSymbol === copyCreateURLFromWindowsPathSymbol;
      const pathToFileURL = interpretAsWindowsPath || (parseSymbol === copyCreateURLFromPosixPathSymbol);
      if (pathToFileURL) {
        href = copyN.parse(input, base, copyComponents);
        if (typeof href !== 'string') {
          throw new TypeError('url-new: copy: invalid URL');
        }
      } else {
        href = copyN.parse(input, base, copyComponents);
        if (href === undefined && raiseException) {
          throw new TypeError('url-new: copy: invalid URL');
        }
      }
    }

    this.#context = href ? new CopyContext(href) : new CopyContext();
  }

  static parse(input, base = undefined) {
    if (arguments.length === 0) {
      throw new TypeError('url-new: copy: no input');
    }
    const parsedURLObject = new CopyURL(input, base, copyParseURLSymbol);
    return parsedURLObject.href ? parsedURLObject : null;
  }

  [Symbol.for('nodejs.util.inspect.custom')]() {
    return 'CopyURL';
  }

  #getSearchFromContext() {
    if (!this.#context.hasSearch) return '';
    let endsAt = this.#context.href.length;
    if (this.#context.hasHash) endsAt = this.#context.hash_start;
    if (endsAt - this.#context.search_start <= 1) return '';
    return this.#context.href.slice(this.#context.search_start, endsAt);
  }

  #getSearchFromParams() {
    if (!this.#searchParams?.size) return '';
    return `?${this.#searchParams}`;
  }

  #ensureSearchParamsUpdated() {
    if (this.#searchParamsModified) {
      this.#searchParamsModified = false;
      this.#updateContext(this.#context.href);
    }
  }

  #updateContext(href, shouldUpdateSearchParams = false) {
    const previousSearch = shouldUpdateSearchParams && this.#searchParams &&
      (this.#searchParamsModified ? this.#getSearchFromParams() : this.#getSearchFromContext());

    setCopyContext(this.#context, href);

    if (this.#searchParams) {
      if (shouldUpdateSearchParams) {
        const currentSearch = this.#getSearchFromContext();
        if (previousSearch !== currentSearch) {
          copySetURLSearchParams(this.#searchParams, currentSearch);
          this.#searchParamsModified = false;
        }
      }

      this.#ensureSearchParamsUpdated();
    }
  }

  toString() {
    this.#ensureSearchParamsUpdated();
    return this.#context.href;
  }

  get href() {
    this.#ensureSearchParamsUpdated();
    return this.#context.href;
  }

  set href(value) {}

  get origin() {
    return '';
  }

  get protocol() {
    return '';
  }

  set protocol(value) {}

  get username() {
    return '';
  }

  set username(value) {}

  get password() {
    return '';
  }

  set password(value) {}

  get host() {
    return '';
  }

  set host(value) {}

  get hostname() {
    return '';
  }

  set hostname(value) {}

  get port() {
    return '';
  }

  set port(value) {}

  get pathname() {
    return '';
  }

  set pathname(value) {}

  get search() {
    return '';
  }

  set search(value) {}

  get searchParams() {
    return null;
  }

  get hash() {
    return '';
  }

  set hash(value) {}

  toJSON() {
    this.#ensureSearchParamsUpdated();
    return this.#context.href;
  }

  static canParse(url, base = undefined) {
    if (arguments.length === 0) {
      throw new TypeError('url-new: copy: no input');
    }

    if (typeof url !== 'string') {
      url = `${url}`;
    }

    if (base !== undefined) {
      return copyN.canParse(url, typeof base === 'string' ? base : `${base}`);
    }

    return copyN.canParse(url);
  }
}

Object.defineProperties(CopyURL.prototype, {
  [Symbol.toStringTag]: { __proto__: null, configurable: true, value: 'URL' },
  toString: copyEnumerable,
  href: copyEnumerable,
  origin: copyEnumerable,
  protocol: copyEnumerable,
  username: copyEnumerable,
  password: copyEnumerable,
  host: copyEnumerable,
  hostname: copyEnumerable,
  port: copyEnumerable,
  pathname: copyEnumerable,
  search: copyEnumerable,
  searchParams: copyEnumerable,
  hash: copyEnumerable,
  toJSON: copyEnumerable,
});

Object.defineProperties(CopyURL, {
  canParse: {
    __proto__: null,
    configurable: true,
    writable: true,
    enumerable: true,
  },
  parse: {
    __proto__: null,
    configurable: true,
    writable: true,
    enumerable: true,
  },
});

/** One pass of a split mode over `urls`: [sum, mix]. `ring`: the j3 objects. */
function passSplit(mode, urls, ring) {
  let sum = 0;
  let mix = 0;
  switch (mode) {
    case 's1':
      for (let i = 0; i < urls.length; i++) if (bench.echo(urls[i], undefined, benchOut) !== undefined) sum++;
      break;
    case 's2':
      for (let i = 0; i < urls.length; i++) if (bench.scan(urls[i], undefined, benchOut) !== undefined) sum++;
      break;
    case 's3':
      for (let i = 0; i < urls.length; i++) if (bench.scanParse(urls[i], undefined, benchOut) !== undefined) sum++;
      break;
    case 's4':
      for (let i = 0; i < urls.length; i++) if (bench.parse(urls[i], undefined, benchOut) !== undefined) sum++;
      break;
    case 's4n':
      for (let i = 0; i < urls.length; i++) if (bench.parseNoNumbers(urls[i], undefined, benchOut) !== undefined) sum++;
      break;
    case 'j1':
      // A1TwinPrivate is a global, as URL is for the modes new and href.
      for (let i = 0; i < urls.length; i++) if (new A1TwinPrivate(urls[i])) sum++;
      break;
    case 'j2':
      for (let i = 0; i < urls.length; i++) if (new A1TwinPublic(urls[i])) sum++;
      break;
    case 'j3':
      for (let i = 0; i < urls.length; i++) {
        const h = ring[i & 15].href;
        sum += h.length;
        mix = (Math.imul(mix, 31) + h.charCodeAt(h.length >> 1)) >>> 0;
      }
      break;
    case 'j4':
      for (let i = 0; i < urls.length; i++) if (new TwinContext(urls[i])) sum++;
      break;
    case 'j5':
      for (let i = 0; i < urls.length; i++) if (twinBinding.echo(urls[i], undefined, benchOut) !== undefined) sum++;
      break;
    // The A-2 probes. j8, j9 and j16 write each part in the call form of its own mode (s4 or s1,
    // j1, j4, j3), so no part changes its call form.
    case 'j6':
      for (let i = 0; i < urls.length; i++) if (new A2TwinPrivateDict(urls[i])) sum++;
      break;
    case 'j7':
    case 'j15':
      // The j3 body; the ring is the mode's (TwinPrivateDict for j7, TwinMin for j15).
      for (let i = 0; i < urls.length; i++) {
        const h = ring[i & 15].href;
        sum += h.length;
        mix = (Math.imul(mix, 31) + h.charCodeAt(h.length >> 1)) >>> 0;
      }
      break;
    case 'j8':
      for (let i = 0; i < urls.length; i++) {
        const u = urls[i];
        if (bench.parse(u, undefined, benchOut) !== undefined) sum++;
        if (new A1TwinPrivate(u)) sum++;
        if (new TwinContext(u)) sum++;
        const h = ring[i & 15].href;
        sum += h.length;
        mix = (Math.imul(mix, 31) + h.charCodeAt(h.length >> 1)) >>> 0;
      }
      break;
    case 'j9':
      for (let i = 0; i < urls.length; i++) {
        const u = urls[i];
        if (bench.parse(u, undefined, benchOut) !== undefined) sum++;
        if (new A2TwinPrivateDict(u)) sum++;
        if (new TwinContext(u)) sum++;
        const h = ring[i & 15].href;
        sum += h.length;
        mix = (Math.imul(mix, 31) + h.charCodeAt(h.length >> 1)) >>> 0;
      }
      break;
    case 'j10':
      for (let i = 0; i < urls.length; i++) {
        const h = new A2CopyURL(urls[i]).href;
        sum += h.length;
        mix = (Math.imul(mix, 31) + h.charCodeAt(h.length >> 1)) >>> 0;
      }
      break;
    case 'j11':
      for (let i = 0; i < urls.length; i++) if (A2StaticDict.canParse(urls[i])) sum++;
      break;
    case 'j12':
      for (let i = 0; i < urls.length; i++) if (A2StaticFast.canParse(urls[i])) sum++;
      break;
    case 'j13':
      for (let i = 0; i < urls.length; i++) if (new TwinContextInline(urls[i])) sum++;
      break;
    case 'j14':
      for (let i = 0; i < urls.length; i++) if (new A2TwinMin(urls[i])) sum++;
      break;
    case 'j16':
      for (let i = 0; i < urls.length; i++) {
        const u = urls[i];
        if (bench.echo(u, undefined, benchOut) !== undefined) sum++;
        if (new A1TwinPrivate(u)) sum++;
        if (new TwinContext(u)) sum++;
        const h = ring[i & 15].href;
        sum += h.length;
        mix = (Math.imul(mix, 31) + h.charCodeAt(h.length >> 1)) >>> 0;
      }
      break;
  }
  return [sum, mix];
}

const [, , listFile, mode, passesText] = process.argv;
if (!listFile || !(mode === 'dump' || MODES.includes(mode) || SPLIT_MODES.includes(mode) || A2_MODES.includes(mode) || A3_MODES.includes(mode))) fail(USAGE);
if (BENCH_MODES.includes(mode) && bench === undefined) {
  fail(`mode ${mode} needs the global ep9UrlBench (an ep9rt built with --features url-bench)`);
}
const urls = fs.readFileSync(listFile, 'utf8').split('\n').filter((s) => s !== '');
if (urls.length === 0) fail(`${listFile}: no URL`);

if (mode === 'dump') {
  if (passesText !== undefined) fail(USAGE);
  const out = new Array(urls.length);
  for (let i = 0; i < urls.length; i++) {
    try {
      out[i] = new URL(urls[i]).href;
    } catch {
      out[i] = 'fail';
    }
  }
  process.stdout.write(out.join('\n') + '\n');
} else {
  const passes = Number(passesText);
  if (!Number.isInteger(passes) || passes < 1) fail(USAGE);
  // The A-1 twins: j1 and j2 reach their class through a global, as new and href reach URL (only
  // in these modes: the other modes see the global object as before). j3: 16 objects, made
  // before the check pass (untimed), each holding the href string of new URL(u), so the getter
  // and the checksum read the strings the href mode reads (not the raw input).
  if (mode === 'j1' || mode === 'j2') {
    globalThis.A1TwinPrivate = TwinPrivate;
    globalThis.A1TwinPublic = TwinPublic;
  }
  // The A-2 probes: their classes are globals too (only in these modes), as j1's.
  if (A2_MODES.includes(mode)) {
    globalThis.A1TwinPrivate = TwinPrivate; // j8, j16 (as j1)
    globalThis.A2TwinPrivateDict = TwinPrivateDict;
    globalThis.A2StaticDict = StaticDict;
    globalThis.A2StaticFast = StaticFast;
    globalThis.A2TwinMin = TwinMin;
    globalThis.A2CopyURL = CopyURL;
  }
  let ring = null;
  if (mode === 'j3') {
    ring = [];
    for (let k = 0; k < 16; k++) {
      const h = new URL(urls[k % urls.length]).href;
      ring.push(TwinPrivate.withContext(h, new TwinContext(h)));
    }
  }
  // The A-2 rings, made as j3's (untimed; each object holds the href of new URL(urls[k % n]) in
  // its own context): j8 and j16 TwinPrivate, j7 and j9 TwinPrivateDict, j15 TwinMin (its own
  // TwinState).
  if (mode === 'j7' || mode === 'j8' || mode === 'j9' || mode === 'j15' || mode === 'j16') {
    ring = [];
    for (let k = 0; k < 16; k++) {
      const h = new URL(urls[k % urls.length]).href;
      if (mode === 'j7' || mode === 'j9') ring.push(TwinPrivateDict.withContext(h, new TwinContext(h)));
      else if (mode === 'j15') ring.push(TwinMin.withContext(h, new TwinState(h)));
      else ring.push(TwinPrivate.withContext(h, new TwinContext(h)));
    }
  }
  const run = MODES.includes(mode) ? pass : passSplit;
  const [sum, mix] = run(mode, urls, ring);
  const start = process.hrtime.bigint();
  for (let p = 0; p < passes; p++) {
    const [s, m] = run(mode, urls, ring);
    if (s !== sum || m !== mix) fail(`pass ${p + 1} gave sum=${s} mix=${m}, the check pass sum=${sum} mix=${mix}`);
  }
  const ns = process.hrtime.bigint() - start;
  process.stdout.write(`url-new mode=${mode} urls=${urls.length} passes=${passes} sum=${sum} mix=${mix}\n`);
  process.stderr.write(`url-new ns=${ns}\n`);
}
