#!/usr/bin/env node
// hono-vendor.mjs: the check of the vendored hono files of the HONO-SET programs (R40 W2-3):
// crates/ep9_rt/tests/hono/node_modules/hono, recorded in crates/ep9_rt/tests/hono/VENDOR.md.
// node core only. No network and no cargo; --write is the one mode that writes files.
//
//   node .github/scripts/hono-vendor.mjs [--root <repo>]            the checks; exit 0 if all pass, else 1
//   node .github/scripts/hono-vendor.mjs --tarball <tgz>            the checks, then the tarball checks
//   node .github/scripts/hono-vendor.mjs --tarball <tgz> --write    writes the vendored files (LICENSE, the
//                                                                   reduced package.json, the import closure
//                                                                   of ENTRIES) and the file table of
//                                                                   VENDOR.md from the tarball, then checks
//   node .github/scripts/hono-vendor.mjs --self-test                each check against its mutant; exit 0/1
//
// The checks (each error line starts with its name):
//
//   FILES    every file of the table in VENDOR.md exists with its byte count and sha256, and no
//            other file is under node_modules/hono
//   IMPORTS  every import of every listed .js file is relative (./ or ../: no bare import, no
//            node: import, no require, no computed import()) and resolves to a listed file
//   EXPORTS  package.json `exports` has exactly the ENTRIES keys, each `{ "default": <target> }`
//            with a listed target
//   PKG      package.json has exactly the keys of KEYS, in that order
//   TARBALL  (--tarball) the sha512 of the tarball is the integrity of VENDOR.md; each listed file
//            but package.json equals its tarball copy; package.json equals the reduction of the
//            tarball's package.json (KEYS, `exports` cut to ENTRIES)
//
// The tarball reader is a small ustar reader over zlib.gunzipSync (npm's tarballs: ustar, with
// pax headers allowed).
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, posix, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';

const HONO = 'crates/ep9_rt/tests/hono/node_modules/hono';
const VENDOR = 'crates/ep9_rt/tests/hono/VENDOR.md';
// The package.json keys that the reduction keeps, in this order.
const KEYS = ['name', 'version', 'main', 'type', 'module', 'exports', 'license'];
// The entries that the HONO-SET programs import (VENDOR.md lists them too).
const ENTRIES = [
  '.',
  './tiny',
  './quick',
  './http-exception',
  './router/reg-exp-router',
  './router/trie-router',
  './router/pattern-router',
  './router/linear-router',
  './router/smart-router',
  './cors',
  './secure-headers',
  './pretty-json',
  './logger',
  './timing',
  './timeout',
  './body-limit',
  './powered-by',
  './combine',
  './method-not-allowed',
  './cookie',
  './mount',
  './validator',
  './method-override',
  './html',
  './route',
  './csrf',
  './bearer-auth',
  './basic-auth',
];
const BEGIN = '<!-- hono-vendor files begin -->';
const END = '<!-- hono-vendor files end -->';

const sha256 = (buf) => createHash('sha256').update(buf).digest('hex');

// ---- input ------------------------------------------------------------------------------------

/** All files under `dir` as a map of posix paths (relative to `dir`) to bytes. */
function readTree(dir) {
  const out = new Map();
  const walk = (d) => {
    for (const name of readdirSync(d).sort()) {
      const p = join(d, name);
      if (statSync(p).isDirectory()) walk(p);
      else out.set(relative(dir, p).split(sep).join('/'), readFileSync(p));
    }
  };
  if (existsSync(dir)) walk(dir);
  return out;
}

/** The file table of VENDOR.md: [{ path, bytes, sha256 }], or an error text. */
function parseTable(md) {
  const a = md.indexOf(BEGIN);
  const b = md.indexOf(END);
  if (a < 0 || b < a) return { err: `VENDOR.md has no ${BEGIN} ... ${END} block` };
  const rows = [];
  for (const line of md.slice(a + BEGIN.length, b).split('\n')) {
    const m = /^\| `([^`]+)` \| (\d+) \| `([0-9a-f]{64})` \|$/.exec(line.trim());
    if (m) rows.push({ path: m[1], bytes: Number(m[2]), sha256: m[3] });
  }
  if (rows.length === 0) return { err: 'VENDOR.md has an empty file table' };
  return { rows };
}

/** The repo input of the checks. */
function readInput(root) {
  const md = readFileSync(join(root, VENDOR), 'utf8');
  return { md, files: readTree(join(root, HONO)) };
}

// ---- the checks -------------------------------------------------------------------------------

/** The import specifiers of a JS source; `computed` counts import( calls with no string literal. */
function importsOf(src) {
  const specs = [];
  const statics = /\b(?:import|export)\s*(?:[\w$*{}\s,]+?\s*from\s*)?["']([^"'\n]+)["']/g;
  for (const m of src.matchAll(statics)) specs.push(m[1]);
  let computed = 0;
  for (const m of src.matchAll(/\bimport\s*\(\s*(["'][^"'\n]*["'])?/g)) {
    if (m[1]) specs.push(m[1].slice(1, -1));
    else computed++;
  }
  for (const m of src.matchAll(/\brequire\s*\(\s*(["'][^"'\n]*["'])?/g)) {
    if (m[1]) specs.push(m[1].slice(1, -1));
    else computed++;
  }
  return { specs, computed };
}

/** The errors of the 4 repo checks over `input` ({ md, files }). */
function check(input) {
  const errs = [];
  const t = parseTable(input.md);
  if (t.err) return [`FILES ${t.err}`];
  const listed = new Set(t.rows.map((r) => r.path));
  // FILES
  for (const r of t.rows) {
    const buf = input.files.get(r.path);
    if (!buf) errs.push(`FILES ${r.path}: listed, not on disk`);
    else if (buf.length !== r.bytes || sha256(buf) !== r.sha256) errs.push(`FILES ${r.path}: bytes or sha256 differ from VENDOR.md`);
  }
  for (const p of input.files.keys()) if (!listed.has(p)) errs.push(`FILES ${p}: on disk, not listed in VENDOR.md`);
  // IMPORTS
  for (const [p, buf] of input.files) {
    if (!p.endsWith('.js') || !listed.has(p)) continue;
    const { specs, computed } = importsOf(buf.toString('utf8'));
    if (computed > 0) errs.push(`IMPORTS ${p}: ${computed} import() or require() with no string literal`);
    for (const s of specs) {
      if (!s.startsWith('./') && !s.startsWith('../')) {
        errs.push(`IMPORTS ${p}: a bare import ${JSON.stringify(s)}`);
        continue;
      }
      const target = posix.normalize(posix.join(posix.dirname(p), s));
      if (!listed.has(target)) errs.push(`IMPORTS ${p}: ${JSON.stringify(s)} is not a listed file (${target})`);
    }
  }
  // PKG and EXPORTS
  let pkg;
  try {
    pkg = JSON.parse(input.files.get('package.json')?.toString('utf8') ?? 'null');
  } catch (e) {
    errs.push(`PKG package.json does not parse: ${e.message}`);
  }
  if (pkg === null || typeof pkg !== 'object' || Array.isArray(pkg)) {
    errs.push('PKG package.json is not an object');
    return errs;
  }
  const keys = Object.keys(pkg).join(',');
  if (keys !== KEYS.join(',')) errs.push(`PKG keys ${keys}, want ${KEYS.join(',')}`);
  const ex = pkg.exports;
  if (ex === null || typeof ex !== 'object' || Array.isArray(ex)) {
    errs.push('EXPORTS exports is not an object');
    return errs;
  }
  if (Object.keys(ex).join(',') !== ENTRIES.join(',')) errs.push(`EXPORTS keys ${Object.keys(ex).join(',')}, want ${ENTRIES.join(',')}`);
  for (const [k, v] of Object.entries(ex)) {
    const target = v !== null && typeof v === 'object' && Object.keys(v).join(',') === 'default' ? v.default : undefined;
    if (typeof target !== 'string' || !target.startsWith('./')) {
      errs.push(`EXPORTS ${k}: not { "default": "./..." }`);
      continue;
    }
    if (!listed.has(posix.normalize(target.slice(2)))) errs.push(`EXPORTS ${k}: target ${target} is not a listed file`);
  }
  return errs;
}

// ---- the tarball ------------------------------------------------------------------------------

/** The pax records of a pax header body ("<len> key=value\n" lines). */
function parsePax(body) {
  const out = {};
  let i = 0;
  while (i < body.length) {
    const sp = body.indexOf(0x20, i);
    if (sp < 0) break;
    const len = Number(body.subarray(i, sp).toString('ascii'));
    if (!Number.isInteger(len) || len <= 0) break;
    const rec = body.subarray(sp + 1, i + len - 1).toString('utf8');
    const eq = rec.indexOf('=');
    if (eq > 0) out[rec.slice(0, eq)] = rec.slice(eq + 1);
    i += len;
  }
  return out;
}

/** The regular files of a gzip ustar tarball: a map of paths (the leading `package/` cut) to bytes. */
function untar(tgz) {
  const buf = gunzipSync(tgz);
  const out = new Map();
  let off = 0;
  let paxPath = null;
  while (off + 512 <= buf.length) {
    const h = buf.subarray(off, off + 512);
    if (h.every((b) => b === 0)) break;
    const field = (a, b) => {
      const s = h.subarray(a, b);
      const z = s.indexOf(0);
      return s.subarray(0, z < 0 ? s.length : z).toString('utf8');
    };
    if (h[124] & 0x80) throw new Error('a base-256 size field: not read by this tool');
    const size = parseInt(field(124, 136).trim() || '0', 8);
    const type = h[156];
    const ustar = field(257, 263).startsWith('ustar');
    const name = ustar && field(345, 500) ? `${field(345, 500)}/${field(0, 100)}` : field(0, 100);
    const body = buf.subarray(off + 512, off + 512 + size);
    off += 512 + Math.ceil(size / 512) * 512;
    if (type === 0x78) {
      paxPath = parsePax(body).path ?? null; // 'x': the next entry's pax header
      continue;
    }
    if (type === 0x67) continue; // 'g': a global pax header
    const path = paxPath ?? name;
    paxPath = null;
    if (type === 0 || type === 0x30) out.set(path.replace(/^package\//, ''), Buffer.from(body));
  }
  return out;
}

/** The reduced package.json text of the tarball's package.json text. */
function reducePkg(text) {
  const src = JSON.parse(text);
  const out = {};
  for (const k of KEYS) {
    if (k === 'exports') {
      out.exports = {};
      for (const e of ENTRIES) {
        const v = src.exports?.[e];
        const target = typeof v === 'string' ? v : v?.default ?? v?.import;
        if (typeof target !== 'string') throw new Error(`the tarball's package.json has no default target for ${e}`);
        out.exports[e] = { default: target };
      }
    } else if (k in src) {
      out[k] = src[k];
    }
  }
  return `${JSON.stringify(out, null, 2)}\n`;
}

/** The integrity value of VENDOR.md (npm's dist.integrity form). */
function integrityOf(md) {
  return /`(sha512-[A-Za-z0-9+/]+=*)`/.exec(md)?.[1];
}

/** The errors of the tarball check. */
function checkTarball(input, tgz) {
  const errs = [];
  const want = integrityOf(input.md);
  const got = `sha512-${createHash('sha512').update(tgz).digest('base64')}`;
  if (want !== got) errs.push(`TARBALL integrity ${got}, VENDOR.md has ${want}`);
  const tar = untar(tgz);
  const t = parseTable(input.md);
  if (t.err) return [...errs, `TARBALL ${t.err}`];
  for (const r of t.rows) {
    const mine = input.files.get(r.path);
    if (r.path === 'package.json') {
      const reduced = reducePkg(tar.get('package.json')?.toString('utf8') ?? '{}');
      if (mine?.toString('utf8') !== reduced) errs.push('TARBALL package.json is not the reduction of the tarball copy');
    } else if (!mine || !tar.has(r.path) || !mine.equals(tar.get(r.path))) {
      errs.push(`TARBALL ${r.path}: differs from the tarball copy (or is not in it)`);
    }
  }
  return errs;
}

/** The import closure of the ENTRIES targets in the tarball files. */
function closure(tar, pkgText) {
  const pkg = JSON.parse(pkgText);
  const seen = new Set();
  const walk = (p) => {
    if (seen.has(p)) return;
    const buf = tar.get(p);
    if (!buf) throw new Error(`${p} is not in the tarball`);
    seen.add(p);
    for (const s of importsOf(buf.toString('utf8')).specs) {
      if (s.startsWith('./') || s.startsWith('../')) walk(posix.normalize(posix.join(posix.dirname(p), s)));
    }
  };
  for (const e of ENTRIES) walk(posix.normalize(pkg.exports[e].default.slice(2)));
  return [...seen].sort();
}

/** --write: the vendored files and the table of VENDOR.md from the tarball. */
function write(root, tgz) {
  const tar = untar(tgz);
  const pkgText = reducePkg(tar.get('package.json')?.toString('utf8') ?? '{}');
  const files = new Map([
    ['LICENSE', tar.get('LICENSE')],
    ['package.json', Buffer.from(pkgText)],
  ]);
  for (const p of closure(tar, pkgText)) files.set(p, tar.get(p));
  const dir = join(root, HONO);
  rmSync(dir, { recursive: true, force: true });
  for (const [p, buf] of files) {
    if (!buf) throw new Error(`${p} is not in the tarball`);
    mkdirSync(dirname(join(dir, p)), { recursive: true });
    writeFileSync(join(dir, p), buf);
  }
  const rows = [...files].map(([p, buf]) => `| \`${p}\` | ${buf.length} | \`${sha256(buf)}\` |`);
  const table = ['', '| File | Bytes | sha256 |', '|---|---|---|', ...rows, ''].join('\n');
  const mdPath = join(root, VENDOR);
  const md = readFileSync(mdPath, 'utf8');
  const a = md.indexOf(BEGIN);
  const b = md.indexOf(END);
  if (a < 0 || b < a) throw new Error(`VENDOR.md has no ${BEGIN} ... ${END} block`);
  writeFileSync(mdPath, md.slice(0, a + BEGIN.length) + table + md.slice(b));
  console.log(`wrote ${files.size} files and the VENDOR.md table`);
}

// ---- the self-test ----------------------------------------------------------------------------

/** A copy of `input` with `p` set to `buf` (or removed for null) and its table row updated when `rehash`. */
function mutate(input, p, buf, rehash) {
  const files = new Map(input.files);
  if (buf === null) files.delete(p);
  else files.set(p, buf);
  let md = input.md;
  if (rehash) {
    const row = new RegExp(`^\\| \`${p.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\` \\| \\d+ \\| \`[0-9a-f]{64}\` \\|$`, 'm');
    md = md.replace(row, `| \`${p}\` | ${buf.length} | \`${sha256(buf)}\` |`);
  }
  return { md, files };
}

function selfTest(root) {
  const input = readInput(root);
  const base = check(input);
  let fails = 0;
  if (base.length > 0) {
    console.log(`FAIL: the tree itself does not pass:\n  ${base.join('\n  ')}`);
    fails++;
  }
  const js = (p) => input.files.get(p).toString('utf8');
  const pkg = () => JSON.parse(js('package.json'));
  const text = (o) => Buffer.from(`${JSON.stringify(o, null, 2)}\n`);
  const compose = Buffer.from(input.files.get('dist/compose.js'));
  compose[0] ^= 1;
  const extraKey = pkg();
  extraKey.scripts = {};
  const badTarget = pkg();
  badTarget.exports['./cors'] = { default: './dist/middleware/cors/other.js' };
  const mutants = [
    ['FILES', 'one byte changed', mutate(input, 'dist/compose.js', compose, false)],
    ['FILES', 'an extra file', mutate(input, 'dist/extra.js', Buffer.from('export {};\n'), false)],
    ['FILES', 'a missing file', mutate(input, 'dist/utils/color.js', null, false)],
    ['IMPORTS', 'a bare import', mutate(input, 'dist/utils/body.js', Buffer.from(`import "node:fs";\n${js('dist/utils/body.js')}`), true)],
    ['PKG', 'an extra package.json key', mutate(input, 'package.json', text(extraKey), true)],
    ['EXPORTS', 'an export target that is not listed', mutate(input, 'package.json', text(badTarget), true)],
  ];
  for (const [name, what, m] of mutants) {
    const errs = check(m);
    if (errs.some((e) => e.startsWith(`${name} `))) console.log(`ok: ${name} catches ${what}`);
    else {
      console.log(`FAIL: ${name} does not catch ${what} (errors: ${errs.join(' | ') || 'none'})`);
      fails++;
    }
  }
  console.log(fails === 0 ? `self-test: all ${mutants.length} mutants caught` : `self-test: ${fails} failures`);
  return fails === 0;
}

// ---- main -------------------------------------------------------------------------------------

function main() {
  const args = process.argv.slice(2);
  const opt = (name) => {
    const i = args.indexOf(name);
    return i >= 0 ? args[i + 1] : undefined;
  };
  const here = dirname(fileURLToPath(import.meta.url));
  const root = resolve(opt('--root') ?? join(here, '..', '..'));
  if (args.includes('--self-test')) return selfTest(root);
  const tarball = opt('--tarball');
  if (args.includes('--write')) {
    if (!tarball) {
      console.log('--write needs --tarball <tgz>');
      return false;
    }
    write(root, readFileSync(tarball));
  }
  const input = readInput(root);
  const errs = check(input);
  if (tarball) errs.push(...checkTarball(input, readFileSync(tarball)));
  for (const e of errs) console.log(e);
  const n = parseTable(input.md).rows?.length ?? 0;
  console.log(errs.length === 0 ? `hono-vendor: ${n} files pass${tarball ? ' (and the tarball checks)' : ''}` : `hono-vendor: ${errs.length} errors`);
  return errs.length === 0;
}

process.exitCode = main() ? 0 : 1;
