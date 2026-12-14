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
//            difference, not one of the component costs of R38 section 10.3 (ep9_rt has no host
//            function for its steps 1 and 2; tools/url-ref/README.md):
//              loop      sum += s.length               the loop and the list, no URL work
//              canparse  URL.canParse(s)               + the call (JS wrapper, host call), the
//                                                      view and can_parse (the check path, no
//                                                      href buffer: not a full parse)
//              new       new URL(s)                    + parse - can_parse, the 9 numbers, the
//                                                      href string and the URL object
//              href      new URL(s).href               + the getter and the checksum (sum +=
//                                                      length, mix): aim S-B
//   <passes> timed passes, after one untimed pass that gives the check values; every pass must
//            give them again (so no engine can drop the loop body)
//
// stdout, one line, the same on every engine for one list (speed.mjs checks it on every run, the
// --expect-stdout rule of ep9-bench):
//   url-new mode=<mode> urls=<n> passes=<p> sum=<sum> mix=<mix>
//     sum: loop the UTF-16 length of the URLs; canparse the URLs that canParse takes; new the
//     URLs parsed; href the UTF-16 length of the hrefs. mix (href only, else 0): per URL
//     mix = mix * 31 + the code unit in the middle of the href, as uint32
// stderr: url-new ns=<the nanoseconds of the timed passes, process.hrtime.bigint()>
// A URL that does not parse throws in the modes new and href (exit 1): the list holds none.
'use strict';

const fs = require('node:fs');

const MODES = ['loop', 'canparse', 'new', 'href'];
const USAGE = 'usage: url-new.js <list> <loop|canparse|new|href> <passes> | url-new.js <list> dump';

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

const [, , listFile, mode, passesText] = process.argv;
if (!listFile || !(mode === 'dump' || MODES.includes(mode))) fail(USAGE);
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
  const [sum, mix] = pass(mode, urls);
  const start = process.hrtime.bigint();
  for (let p = 0; p < passes; p++) {
    const [s, m] = pass(mode, urls);
    if (s !== sum || m !== mix) fail(`pass ${p + 1} gave sum=${s} mix=${m}, the check pass sum=${sum} mix=${mix}`);
  }
  const ns = process.hrtime.bigint() - start;
  process.stdout.write(`url-new mode=${mode} urls=${urls.length} passes=${passes} sum=${sum} mix=${mix}\n`);
  process.stderr.write(`url-new ns=${ns}\n`);
}
