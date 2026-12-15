// ep9 code (research 38 section 10, aim S-B; phase U5c): the JS workload of the URL speed read.
// ep9rt and node run it; tools/url-ref/speed.mjs runs it in paired rounds on the VM (never CI).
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
//   <passes> timed passes, after one untimed pass that gives the check values; every pass must
//            give them again (so no engine can drop the loop body)
//
// stdout, one line, the same on every engine for one list (speed.mjs checks it on every run, the
// --expect-stdout rule of ep9-bench):
//   url-new mode=<mode> urls=<n> passes=<p> sum=<sum> mix=<mix>
//     sum: loop the UTF-16 length of the URLs; canparse the URLs that canParse takes; new the
//     URLs parsed; href the UTF-16 length of the hrefs. mix (href only, else 0): per URL
//     mix = mix * 31 + the code unit in the middle of the href, as uint32. s1-s4, j1, j2, j4,
//     j5: the URLs whose call gives a value (s4: the URLs that parse); j3: the sum and mix of
//     href over the hrefs of the 16 ring objects (ring[k] holds new URL(urls[k % n]).href, the
//     string the href mode checksums for that URL)
// stderr: url-new ns=<the nanoseconds of the timed passes, process.hrtime.bigint()>
// A URL that does not parse throws in the modes new and href (exit 1): the list holds none.
'use strict';

const fs = require('node:fs');

const MODES = ['loop', 'canparse', 'new', 'href'];
const USAGE =
  'usage: url-new.js <list> <loop|canparse|new|href|s1|s2|s3|s4|j1|j2|j3|j4|j5> <passes> | url-new.js <list> dump';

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
  }
  return [sum, mix];
}

const [, , listFile, mode, passesText] = process.argv;
if (!listFile || !(mode === 'dump' || MODES.includes(mode) || SPLIT_MODES.includes(mode))) fail(USAGE);
if (STEP_MODES.includes(mode) && bench === undefined) {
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
  let ring = null;
  if (mode === 'j3') {
    ring = [];
    for (let k = 0; k < 16; k++) {
      const h = new URL(urls[k % urls.length]).href;
      ring.push(TwinPrivate.withContext(h, new TwinContext(h)));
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
