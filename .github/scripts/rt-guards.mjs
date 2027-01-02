#!/usr/bin/env node
// rt-guards.mjs: the rules of crates/ep9_rt (lane L5 stage 1; H40) that cargo, clippy and gc-lint
// do not check, and the manifest rules of crates/ep9_url and crates/ep9_http (URLCRATE, HTTPCRATE).
// File reads only: no cargo, no network.
//
//   node .github/scripts/rt-guards.mjs [--root <repo>]    the checks; exit 0 if all pass, else 1
//   node .github/scripts/rt-guards.mjs --self-test        each check against its mutants; exit 0/1
//
// crates/ep9_rt, crates/ep9_url and crates/ep9_http were their own Cargo workspaces until the join
// (lane L5 stage 6; DL RT-JOIN), and this script kept their locks, profiles and patch tables equal
// to the root ones. Now they are members of the root workspace:
//
//   MEMBER      each of the 3 crates is a plain member: the root [workspace] exclude does not have
//               it; the root lock has it as a path package; its Cargo.toml has no [workspace],
//               [profile*], [patch*] or [replace] table or dotted key and no package.workspace
//               key (cargo reads [profile] and [patch] only at the root, so one here would look
//               like a rule that no build has); it has no Cargo.lock of its own, and
//               crates/ep9_rt/lock-extra.txt (the list of the packages that only the ep9_rt lock
//               had) is gone. So ep9rt and ep9 have one lock, one set of profiles and one patch
//               table, and an ep9rt with another oxc than ep9 cannot be built.
//               tools/bench/startup/cold.mjs reads this check as its equal-builds rule
//   DEPS        dependencies: only path entries to ep9_builtins, ep9_bytecode, ep9_frontend,
//               ep9_heap, ep9_vm, ep9_url (H40 rule A-2: "the 5 engine crates and ep9_url", DL
//               URL-CRATE), ep9_http (DL RT-NET-DEPS), ep9_inspector (the protocol of the
//               debugger, M4 exit 5; no dependency), ep9_napi (native addons; optional), ep9_os and
//               ep9_platform (calls of the system), ep9_zlib (the codecs of node:zlib), ep9_crypto (what is
//               below node:crypto), ep9_tls (TLS of node:tls), and the
//               exact registry pins oxc_resolver = "=11.25.1" (plan 07:20; stage 2), tokio = { version =
//               "=1.55.0", features = ["net", "rt", "time"] } (plan 07:18; DL RT-NET-DEPS: the
//               feature list of that row) and mio = { version = "=1.2.6", default-features = false,
//               features = ["os-poll"] } (DL RT-TIMED-WAIT), no other feature list, no build-, dev- or
//               target dependencies; no [features] value names tokio or mio (tokio/x, tokio?/x,
//               dep:tokio would add a tokio feature with the same table and lock)
//   FORBID      #![forbid(unsafe_code)] in src/lib.rs and src/bin/ep9rt.rs (a bin is its own
//               crate root); no `unsafe` in src or tests, but the fixed lines of the counting
//               allocator in tests/serve_alloc.rs (a GlobalAlloc has no other form; R40 W4-4)
//   CHECKPOINT  perform_microtask_checkpoint once in src, in src/turn.rs; no with_cx_checkpoint
//               (H40 rule 1)
//   HOST        no with_module_host and no .run_module( (the text hook stays set; H40 rule 10)
//   LOOP        no ep9_vm in src/loop_ (the loop core names no VM type)
//   NET         no ep9_vm in src/net (the sockets name no VM type; DL RT-NET-DEPS)
//   TOKIO       tokio only in src/loop_/reactor.rs and under src/net/, and new_current_thread only
//               in src/loop_/reactor.rs (DL RT-NET-DEPS: one IO runtime, made at the first listen);
//               mio only in src/loop_/reactor.rs (DL RT-TIMED-WAIT)
//   MODE        no Preset, ExecOptions::jit, ExecOptions::jitless, build_default, from_name
//               (the runtime reads no mode name; H40 rule 6)
//   VALUE       no type name Value in src (gc-lint does not see a raw Value; H40 rule 3)
//   VEC         in turn.rs, serve.rs, keep.rs, globals.rs, module/cjs.rs, the node/ files that hold
//               JS values (all but node/path.rs), clone/ (but its tests) and web/ (TextEncoder,
//               TextDecoder, URLSearchParams, URL, URLPattern, atob, btoa, performance, the fetch classes;
//               all but web/codec.rs)
//               every Vec names its
//               element type on its line, not _, Local or Value, and every .collect has a
//               turbofish (the gc-lint gap)
//   DEAD        no allow(dead_code) in src (an item for a later stage has expect(dead_code))
//   URLCRATE    crates/ep9_url (the ada-url port; DL URL-CRATE, research 38 section 4.1) has 0
//               dependencies: its Cargo.toml has no dependency table or key of any kind
//               ([dependencies], [dev-dependencies], [build-dependencies],
//               [workspace.dependencies], dotted keys) and no [target.*] table, and every table
//               and key name is plain (bare keys and dots: no quote, escape or space around a
//               dot), so the text of a name is its key path. dep-guards.sh check 31 reads the same
//               rule in the graph (normal and build dependencies), and check 32 keeps every root
//               member but ep9_rt off this crate
//   HTTPCRATE   crates/ep9_http (the HTTP/1.1 request parser; R40 W4-3) has 1 dependency:
//               [dependencies] is exactly httparse = "=1.10.1" (a string, so no feature change);
//               no dev-, build-, target or workspace dependency and no [features], every table
//               and key name plain (the URLCRATE rule), no build.rs, #![forbid(unsafe_code)] in
//               src/lib.rs and no `unsafe` in src or tests. dep-guards.sh checks 33 and 34 read
//               the graph: 33 is the check 31 rule (only httparse here), and 34 is the check 32
//               rule (only ep9_rt depends on this crate)
//   ZLIBCRATE   crates/ep9_zlib (the codecs of node:zlib): the HTTPCRATE rule with the 4 dependencies and exact pins
//               of ZLIB_DEPS. dep-guards.sh checks 42 and 43 read the graph (no build script and no C code in it)
//   CRYPTOCRATE crates/ep9_crypto (what is below node:crypto): the ZLIBCRATE rule with the dependencies of CRYPTO_DEPS
//               (aws-lc-sys at its exact pin, the only C code of ep9), but #![deny(unsafe_code)] and `unsafe` only in
//               src/ffi. dep-guards.sh checks 45 and 46 read the graph
//   TLSCRATE    crates/ep9_tls (TLS of node:tls): the ZLIBCRATE rule with the dependencies and exact pins of TLS_DEPS. Its C
//               code is the one of ep9_crypto. dep-guards.sh checks 47 and 48 read the graph
//   OSCRATE     crates/ep9_os (the calls of the system that ep9_rt, which has no unsafe code, needs) has
//               #![deny(unsafe_code)] in src/lib.rs, and `unsafe` only in src/unix.rs, src/windows.rs,
//               src/random.rs and files of src/pipe, src/files, src/folder and src/watch (OS_UNSAFE). dep-guards.sh
//               checks 36 and 37 read its graph
//
// crates/ep9c (lane L6 A1, PR-B; a1-design.md 4.2) is still its own workspace, so these rules
// keep it equal to the root (A1 row E9, test inv_e9_lock_guard = the EP9C_* mutants
// of the self-test: the engine build id names no lock, so an ep9c with another oxc would write
// other bytecode under the same id):
//
//   EP9C_LOCK      every [[package]] of crates/ep9c/Cargo.lock but ep9c is in the root lock with
//                  the same name, version, source and checksum (no extra list); the same lock
//                  `version`
//   EP9C_PROFILE   [profile.release] and [profile.dev-opt] equal to the root ones, key by key; no
//                  other [profile.*] table
//   EP9C_PATCH     [patch.crates-io] has the root key of each patched package in the ep9c lock
//                  and no other key, each a path "../../" + the root path (an unused patch line
//                  makes cargo warn and write [[patch.unused]], so icu_calendar is not there)
//   EP9C_DEPS      dependencies: only path entries to the EP9C_DEPS crates, no feature list, and
//                  ep9_masm with its default features off (they are both finalizers: `jit` too); no
//                  registry, build-, dev- or target dependencies
//   EP9C_FEATURES  [features] is default = ["aot"], aot = ["ep9_masm/aot", "ep9_unit/aot"]
//                  (H27-Q1: aot only, no jit)
//   EP9C_EXCLUDE   the root [workspace] exclude has "crates/ep9c"
//
// Every Rust check reads code outside comments (strings stay); TOML checks read outside comments.
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const RT = 'crates/ep9_rt';
// The ada-url port (DL URL-CRATE): 0 dependencies.
const URL_CRATE = 'crates/ep9_url';
// The HTTP/1.1 request parser (R40 W4-3): 1 dependency.
const HTTP_CRATE = 'crates/ep9_http';
const HTTP_DEPS = { httparse: '=1.10.1' };
// The codecs of node:zlib: 4 dependencies, all in Rust, with no C code and no build script.
const ZLIB_CRATE = 'crates/ep9_zlib';
const ZLIB_DEPS = {
  // (portable-float: no log2 of the C library, so the packed bytes are the same on each system: H36)
  brotli: { version: '=9.1.6', features: ['portable-float'] },
  'brotli-decompressor': '=6.4.2',
  'structured-zstd': { version: '=0.5.0', 'default-features': false, features: ['hash', 'ldm', 'std', 'kernel-scalar', 'kernel-sse', 'kernel-bmi2', 'kernel-avx2', 'kernel-neon', 'kernel-sve'] },
  'zlib-rs': '=0.6.10',
};
// What is below node:crypto: aws-lc, a C library, and the block functions of 2 crates of ep9.
const CRYPTO_CRATE = 'crates/ep9_crypto';
const CRYPTO_DEPS = {
  // (prebuilt-nasm: a build on Windows x64 needs no assembler)
  'aws-lc-sys': { version: '=0.48.0', features: ['prebuilt-nasm'] },
  ep9_bytecode: { path: '../ep9_bytecode' },
  ep9_platform: { path: '../ep9_platform' },
};
// TLS: rustls with aws-lc, which is C code and assembler. No logging, no `prefer-post-quantum` (the groups are ours).
const TLS_CRATE = 'crates/ep9_tls';
const TLS_DEPS = {
  'aws-lc-rs': { version: '=1.20.0', 'default-features': false, features: ['aws-lc-sys'] },
  ep9_crypto: { path: '../ep9_crypto' },
  rustls: { version: '=0.23.49', 'default-features': false, features: ['std', 'tls12', 'aws-lc-rs'] },
  'rustls-native-certs': '=0.8.5',
};
// The calls of the system: the only crate of the runtime with unsafe code but ep9_crypto, in these files.
const OS_CRATE = 'crates/ep9_os';
const OS_UNSAFE = ['unix', 'windows', 'random', 'pipe/unix', 'pipe/windows', 'socket/unix', 'socket/windows', 'socket/give/unix', 'socket/give/windows', 'socket/udp/unix', 'socket/udp/windows', 'dns/macos', 'dns/windows', 'files/linux', 'files/macos', 'files/windows', 'folder/windows', 'watch/linux', 'watch/macos', 'watch/windows'].map((f) => `${OS_CRATE}/src/${f}.rs`);
// The crates of the join (MEMBER), and the lock files that they had before it: none may come back.
const JOINED = [RT, URL_CRATE, HTTP_CRATE, OS_CRATE, ZLIB_CRATE, CRYPTO_CRATE, TLS_CRATE];
const OWN_LOCK_FILES = [...JOINED.map((c) => `${c}/Cargo.lock`), `${RT}/lock-extra.txt`];
// H40 rule A-2 and DL URL-CRATE: the 5 engine crates and ep9_url (the URL class of research 38 phase U4);
// DL RT-NET-DEPS: ep9_http (the request bridge of R40 W4-4). ep9_inspector: the protocol of the
// debugger (M4 exit 5). ep9_os: terminals, node:os, pipes, the random source, files and folders
// (libc and windows-sys only: dep-guards.sh checks 36 and 37). ep9_platform: signals, child
// processes and the time zone, which H28 keeps there. ep9_napi: native addons, optional (feature `napi`;
// dep-guards.sh checks 39 to 41). ep9_zlib: the codecs of node:zlib. ep9_crypto: what is below node:crypto
// (dep-guards.sh checks 45 and 46). ep9_tls: TLS of node:tls (47 and 48).
const ALLOWED_DEPS = ['ep9_builtins', 'ep9_bytecode', 'ep9_crypto', 'ep9_frontend', 'ep9_heap', 'ep9_vm', 'ep9_url', 'ep9_http', 'ep9_inspector', 'ep9_math', 'ep9_napi', 'ep9_os', 'ep9_platform', 'ep9_tls', 'ep9_zlib'];
const OPTIONAL = ['ep9_napi'];
// The registry dependencies and their exact pins (stage 2: the package resolver of plan 07:20), in
// one exact form each: a string pin, or the exact table with this key order (show() compares).
const REGISTRY_DEPS = {
  // DL RT-TIMED-WAIT: the timed wait of the loop on macOS (kqueue), with what tokio needs of mio.
  mio: { version: '=1.2.6', 'default-features': false, features: ['os-poll'] },
  oxc_resolver: '=11.25.1',
  // DL RT-NET-DEPS (MVP item W4-2): the POLL reactor, with the feature list of that row.
  tokio: { version: '=1.55.0', features: ['net', 'rt', 'time'] },
};
const PROFILES = ['profile.release', 'profile.dev-opt'];
const EP9C = 'crates/ep9c';
// Stage A3 (native code in a unit, `ep9c::native`): the translator, the unwind writers and the layout constants.
const EP9C_DEPS = [
  'ep9_aot', 'ep9_baseline', 'ep9_bytecode', 'ep9_facts', 'ep9_frontend', 'ep9_opt', 'ep9_platform', 'ep9_unit', 'ep9_vm',
];
const EP9C_EXACT = { ep9_masm: { path: '../ep9_masm', 'default-features': false } };
const EP9C_FEATURES = { default: ['aot'], aot: ['ep9_masm/aot', 'ep9_unit/aot'] };

// ---- Rust and TOML text ------------------------------------------------------------------

const isIdent = (c) => c !== undefined && /[A-Za-z0-9_]/.test(c);
const blank = (t) => t.replace(/[^\n]/g, ' ');

/** Rust source with every comment replaced by spaces (newlines kept, so line numbers hold). */
export function stripRust(s) {
  let out = '';
  let i = 0;
  const n = s.length;
  const raw = /(?:b|c)?r(#*)"/y;
  const chr = /'(?:\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'/uy;
  while (i < n) {
    const c = s[i];
    const d = s[i + 1];
    if (c === '/' && d === '/') {
      let j = s.indexOf('\n', i);
      if (j < 0) j = n;
      out += blank(s.slice(i, j));
      i = j;
      continue;
    }
    if (c === '/' && d === '*') {
      let depth = 1;
      let j = i + 2;
      while (j < n && depth > 0) {
        if (s[j] === '/' && s[j + 1] === '*') {
          depth++;
          j += 2;
        } else if (s[j] === '*' && s[j + 1] === '/') {
          depth--;
          j += 2;
        } else {
          j++;
        }
      }
      out += blank(s.slice(i, j));
      i = j;
      continue;
    }
    if (!isIdent(s[i - 1])) {
      raw.lastIndex = i;
      const m = raw.exec(s);
      if (m) {
        const end = '"' + m[1];
        let j = s.indexOf(end, i + m[0].length);
        j = j < 0 ? n : j + end.length;
        out += s.slice(i, j);
        i = j;
        continue;
      }
    }
    if (c === '"') {
      let j = i + 1;
      while (j < n && s[j] !== '"') j += s[j] === '\\' ? 2 : 1;
      j = Math.min(j + 1, n);
      out += s.slice(i, j);
      i = j;
      continue;
    }
    if (c === "'") {
      chr.lastIndex = i;
      const m = chr.exec(s);
      if (m) {
        out += m[0];
        i += m[0].length;
        continue;
      }
    }
    out += c;
    i++;
  }
  return out;
}

/** TOML text with every `#` comment (outside a string) replaced by spaces. */
export function stripToml(s) {
  return s
    .split('\n')
    .map((line) => {
      let q = null;
      for (let i = 0; i < line.length; i++) {
        const c = line[i];
        if (q) {
          if (q === '"' && c === '\\') i++;
          else if (c === q) q = null;
        } else if (c === '"' || c === "'") {
          q = c;
        } else if (c === '#') {
          return line.slice(0, i) + blank(line.slice(i));
        }
      }
      return line;
    })
    .join('\n');
}

function balanced(text) {
  let depth = 0;
  let q = null;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (q) {
      if (q === '"' && c === '\\') i++;
      else if (c === q) q = null;
    } else if (c === '"' || c === "'") q = c;
    else if (c === '[' || c === '{') depth++;
    else if (c === ']' || c === '}') depth--;
  }
  return depth <= 0 && q === null;
}

/** One TOML value (the subset of Cargo files: strings, numbers, booleans, arrays, inline tables). */
function parseValue(text) {
  let i = 0;
  const ws = () => {
    while (i < text.length && /\s/.test(text[i])) i++;
  };
  const value = () => {
    ws();
    const c = text[i];
    if (c === '"') {
      let j = i + 1;
      while (j < text.length && text[j] !== '"') j += text[j] === '\\' ? 2 : 1;
      const s = JSON.parse(text.slice(i, j + 1));
      i = j + 1;
      return s;
    }
    if (c === "'") {
      const j = text.indexOf("'", i + 1);
      const s = text.slice(i + 1, j);
      i = j + 1;
      return s;
    }
    if (c === '[') {
      i++;
      const arr = [];
      for (;;) {
        ws();
        if (text[i] === ']') {
          i++;
          return arr;
        }
        arr.push(value());
        ws();
        if (text[i] === ',') i++;
        else if (text[i] !== ']') throw new Error(`bad array: ${text}`);
      }
    }
    if (c === '{') {
      i++;
      const obj = Object.create(null);
      for (;;) {
        ws();
        if (text[i] === '}') {
          i++;
          return obj;
        }
        const m = /^("[^"]*"|'[^']*'|[A-Za-z0-9_.-]+)\s*=/.exec(text.slice(i));
        if (!m) throw new Error(`bad inline table: ${text}`);
        i += m[0].length;
        obj[m[1].replace(/^["']|["']$/g, '')] = value();
        ws();
        if (text[i] === ',') i++;
        else if (text[i] !== '}') throw new Error(`bad inline table: ${text}`);
      }
    }
    const m = /^[^,\]}\s]+/.exec(text.slice(i));
    if (!m) throw new Error(`bad value: ${text}`);
    i += m[0].length;
    if (m[0] === 'true' || m[0] === 'false') return m[0] === 'true';
    if (/^[+-]?\d[\d_]*(\.\d+)?$/.test(m[0])) return Number(m[0].replace(/_/g, ''));
    return m[0];
  };
  const v = value();
  ws();
  if (i !== text.length) throw new Error(`text after a value: ${text}`);
  return v;
}

/** The tables of a TOML file: [{ name, array, line, entries: Map }]; the first has name ''. */
export function parseToml(text) {
  let cur = { name: '', array: false, line: 0, entries: new Map() };
  const tables = [cur];
  const lines = stripToml(text).split('\n');
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (!line) continue;
    let m = /^\[\[\s*(.+?)\s*\]\]$/.exec(line) ?? /^\[\s*([^[\]]+?)\s*\]$/.exec(line);
    if (m) {
      cur = { name: m[1], array: line.startsWith('[['), line: i + 1, entries: new Map() };
      tables.push(cur);
      continue;
    }
    m = /^("[^"]*"|'[^']*'|[A-Za-z0-9_.-]+)\s*=\s*(.*)$/.exec(line);
    if (!m) throw new Error(`line ${i + 1}: not a table or key = value line: ${line}`);
    let v = m[2];
    while (!balanced(v) && i + 1 < lines.length) v += ' ' + lines[++i].trim();
    cur.entries.set(m[1].replace(/^["']|["']$/g, ''), parseValue(v));
  }
  return tables;
}

const table = (tables, name) => tables.find((t) => t.name === name && !t.array);
const show = (v) => JSON.stringify(v);

// ---- the inputs ----------------------------------------------------------------------------

function walk(dir, ext, out) {
  for (const e of readdirSync(dir).sort()) {
    const p = join(dir, e);
    if (statSync(p).isDirectory()) walk(p, ext, out);
    else if (p.endsWith(ext)) out.push(p);
  }
  return out;
}

/** The files the checks read, as text; `rust` maps a repo path (with /) to its text. */
export function load(root) {
  const read = (p) => readFileSync(join(root, p), 'utf8').replace(/\r\n/g, '\n');
  const rust = new Map();
  for (const sub of ['src', 'tests']) {
    for (const p of walk(join(root, RT, sub), '.rs', [])) {
      const rel = relative(root, p).split(sep).join('/');
      rust.set(rel, read(rel));
    }
  }
  // crates/ep9_http (HTTPCRATE), ep9_zlib (ZLIBCRATE), ep9_crypto (CRYPTOCRATE) and ep9_tls (TLSCRATE) are read when they are there, as crates/ep9c below.
  for (const dir of [HTTP_CRATE, ZLIB_CRATE, CRYPTO_CRATE, TLS_CRATE].flatMap((c) => [join(root, c, 'src'), join(root, c, 'tests')])) {
    if (!existsSync(dir)) continue;
    for (const p of walk(dir, '.rs', [])) {
      const rel = relative(root, p).split(sep).join('/');
      rust.set(rel, read(rel));
    }
  }
  // crates/ep9_os (OSCRATE), the same way.
  if (existsSync(join(root, OS_CRATE, 'src'))) {
    for (const p of walk(join(root, OS_CRATE, 'src'), '.rs', [])) {
      const rel = relative(root, p).split(sep).join('/');
      rust.set(rel, read(rel));
    }
  }
  // crates/ep9c is read when it is there (null otherwise: its checks then fail), so MEMBER alone
  // (tools/bench/startup/cold.mjs) works without it. A tree from before the join fails MEMBER.
  const maybe = (p) => (existsSync(join(root, p)) ? read(p) : null);
  return {
    rootToml: read('Cargo.toml'),
    rtToml: read(`${RT}/Cargo.toml`),
    urlToml: read(`${URL_CRATE}/Cargo.toml`),
    rootLock: read('Cargo.lock'),
    ownLocks: OWN_LOCK_FILES.filter((p) => existsSync(join(root, p))),
    ep9cToml: maybe(`${EP9C}/Cargo.toml`),
    ep9cLock: maybe(`${EP9C}/Cargo.lock`),
    httpToml: maybe(`${HTTP_CRATE}/Cargo.toml`),
    osToml: maybe(`${OS_CRATE}/Cargo.toml`),
    httpBuildRs: existsSync(join(root, HTTP_CRATE, 'build.rs')),
    zlibToml: maybe(`${ZLIB_CRATE}/Cargo.toml`),
    zlibBuildRs: existsSync(join(root, ZLIB_CRATE, 'build.rs')),
    cryptoToml: maybe(`${CRYPTO_CRATE}/Cargo.toml`),
    cryptoBuildRs: existsSync(join(root, CRYPTO_CRATE, 'build.rs')),
    tlsToml: maybe(`${TLS_CRATE}/Cargo.toml`),
    tlsBuildRs: existsSync(join(root, TLS_CRATE, 'build.rs')),
    rust,
  };
}

// ---- the checks ----------------------------------------------------------------------------

/** HTTPCRATE, ZLIBCRATE, CRYPTOCRATE and TLSCRATE: `crate` has exactly the dependencies `pins`, and no build script of its own. Unsafe code: none, or only below `unsafeIn`. */
function pinned(input, crate, toml, hasBuildRs, pins, unsafeIn) {
  if (toml === null) return { errs: [`${crate}/Cargo.toml is missing`] };
  const tables = parseToml(toml);
  const errs = [];
  // The URLCRATE name rule (plain names only, so the text is the key path), then: no
  // dependency table or key but the one [dependencies] table, no [target.*], no [features].
  const plain = /^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*$/;
  const banned = (path) =>
    /(^|\.)((dev|build)[-_])?dependencies(\.|$)/.test(path) || /^target(\.|$)/.test(path) || /(^|\.)features(\.|$)/.test(path);
  for (const t of tables) {
    if (t.name !== '' && !plain.test(t.name)) {
      errs.push(`[${t.name}] is not a plain dotted name (${crate}: bare keys only, no quote, escape or space around a dot)`);
      continue;
    }
    if (t.name !== 'dependencies' && banned(t.name)) {
      errs.push(`[${t.name}] (${crate} has only the [dependencies] table, no target or features table)`);
      continue;
    }
    for (const k of t.entries.keys()) {
      if (!plain.test(k)) {
        errs.push(`key ${show(k)} ${t.name ? `in [${t.name}]` : 'at the top'} is not a plain dotted name (${crate}: bare keys only)`);
        continue;
      }
      const path = [t.name, k].filter(Boolean).join('.');
      if (t.name !== 'dependencies' && banned(path)) errs.push(`${path} (${crate} has no dependency, target or features key outside [dependencies])`);
    }
  }
  // [dependencies]: one table, exactly the keys of pins, each its exact pin in one exact form.
  const depTables = tables.filter((t) => t.name === 'dependencies');
  if (depTables.length !== 1) errs.push(`${depTables.length} [dependencies] tables, want 1`);
  const deps = table(tables, 'dependencies');
  const got = deps ? [...deps.entries.keys()].sort().join(', ') : '';
  const want = Object.keys(pins).sort().join(', ');
  if (got !== want) errs.push(`[dependencies] keys {${got}}, want {${want}}`);
  for (const [name, pin] of Object.entries(pins)) {
    const v = deps?.entries.get(name);
    if (v !== undefined && show(v) !== show(pin)) errs.push(`${name} = ${show(v)}, want ${show(pin)} (an exact pin, no other form)`);
  }
  if (hasBuildRs) errs.push(`${crate}/build.rs exists (no build script)`);
  const lib = input.rust.get(`${crate}/src/lib.rs`);
  if (lib === undefined) errs.push(`${crate}/src/lib.rs is missing`);
  else {
    const level = unsafeIn ? 'deny' : 'forbid';
    if (!new RegExp(`#!\\[\\s*${level}\\s*\\(\\s*unsafe_code\\s*\\)\\s*\\]`).test(stripRust(lib))) errs.push(`${crate}/src/lib.rs has no #![${level}(unsafe_code)]`);
  }
  for (const at of hits(input, `${crate}/`, /\bunsafe\b/)) {
    if (!unsafeIn || !at.startsWith(unsafeIn)) errs.push(`unsafe at ${at}${unsafeIn ? ` (only in ${unsafeIn})` : ''}`);
  }
  return { errs, note: `${crate}: ${want} only` };
}

/** Code lines of the Rust files under `prefix`: [{ path, line, text }]. */
function codeLines(input, prefix) {
  const out = [];
  for (const [path, text] of input.rust) {
    if (!path.startsWith(prefix)) continue;
    stripRust(text)
      .split('\n')
      .forEach((t, i) => out.push({ path, line: i + 1, text: t }));
  }
  return out;
}

/** The code lines under `prefix` that match `re`, as "path:line" texts. */
function hits(input, prefix, re) {
  return codeLines(input, prefix)
    .filter((l) => re.test(l.text))
    .map((l) => `${l.path}:${l.line}`);
}

/** The only lines with `unsafe` in ep9_rt: tests/serve_alloc.rs forwards GlobalAlloc to System. */
const COUNTING_ALLOC = [
  /^unsafe impl GlobalAlloc for CountingAlloc \{$/,
  /^ {4}unsafe fn (?:alloc|alloc_zeroed)\(&self, layout: Layout\) -> \*mut u8 \{$/,
  /^ {4}unsafe fn dealloc\(&self, ptr: \*mut u8, layout: Layout\) \{$/,
  /^ {4}unsafe fn realloc\(&self, ptr: \*mut u8, layout: Layout, new_size: usize\) -> \*mut u8 \{$/,
  /^ {8}unsafe \{ System\.(?:alloc|alloc_zeroed)\(layout\) \}$/,
  /^ {8}unsafe \{ System\.dealloc\(ptr, layout\) \}$/,
  /^ {8}unsafe \{ System\.realloc\(ptr, layout, new_size\) \}$/,
];

function lockPackages(text) {
  const tables = parseToml(text);
  const version = tables[0].entries.get('version');
  const packages = tables
    .filter((t) => t.array && t.name === 'package')
    .map((t) => ({
      name: t.entries.get('name'),
      version: t.entries.get('version'),
      source: t.entries.get('source'),
      checksum: t.entries.get('checksum'),
    }));
  return { version, packages };
}

/** The PROFILE rule for the manifest `toml` of `who`: [profile.release] and [profile.dev-opt]
 * equal to the root ones, key by key, and no other [profile.*] table. */
function profileErrs(rootToml, toml, who) {
  const root = parseToml(rootToml);
  const own = parseToml(toml);
  const errs = [];
  for (const t of own) {
    if (/^profile(\.|$)/.test(t.name) && !PROFILES.includes(t.name)) {
      errs.push(`[${t.name}] is not a root copy`);
    }
  }
  for (const name of PROFILES) {
    const a = table(root, name);
    const b = table(own, name);
    if (!a || !b) {
      errs.push(`[${name}] is missing (root ${!!a}, ${who} ${!!b})`);
      continue;
    }
    const keys = new Set([...a.entries.keys(), ...b.entries.keys()]);
    for (const k of keys) {
      if (show(a.entries.get(k)) !== show(b.entries.get(k))) {
        errs.push(`[${name}] ${k}: ${show(b.entries.get(k))}, root ${show(a.entries.get(k))}`);
      }
    }
  }
  return errs;
}

/** The DEPS rule for the manifest `toml`: only [dependencies] path entries `{ path = "../<name>" }`
 *  to the crates in `allowed` and the exact registry entries in `registry` (a string pin, or the
 *  exact table of a pin and its feature list); no other feature list, no build-, dev- or target
 *  dependencies. */
function depsCheck(toml, allowed, registry) {
  const tables = parseToml(toml);
  const errs = [];
  // A dependency table by its header (quotes removed: ["dev-dependencies"]) or by the full
  // dotted path of an entry: a top-level `dev-dependencies = { .. }` or
  // `dev-dependencies.x = ".."`, or `dependencies = { .. }` under [target.'cfg(..)'].
  const depPath = /(^|\.)((dev|build)[-_])?dependencies(\.|$)/;
  const unquote = (s) => s.replace(/["']/g, '');
  for (const t of tables) {
    const name = unquote(t.name);
    if (depPath.test(name) && name !== 'dependencies') {
      errs.push(`[${t.name}] (only [dependencies] path entries)`);
      continue;
    }
    if (name === 'dependencies') continue;
    for (const k of t.entries.keys()) {
      const path = [name, unquote(k)].filter(Boolean).join('.');
      if (depPath.test(path)) errs.push(`${path} (only [dependencies] path entries)`);
    }
  }
  const deps = table(tables, 'dependencies');
  if (!deps) return { errs: [...errs, 'no [dependencies]'] };
  for (const [name, v] of deps.entries) {
    if (Object.hasOwn(registry, name)) {
      // One exact form: the same string, or the same table with the same key order.
      if (show(v) !== show(registry[name])) {
        const form = typeof registry[name] === 'string' ? 'an exact pin, no table' : 'this exact table, keys in this order';
        errs.push(`${name} = ${show(v)}, want ${show(registry[name])} (${form})`);
      }
      continue;
    }
    if (!allowed.includes(name)) {
      errs.push(`${name} is not one of ${[...allowed, ...Object.keys(registry)].join(', ')}`);
    }
    else if (OPTIONAL.includes(name)) {
      if (show(v) !== show({ path: `../${name}`, optional: true })) errs.push(`${name} = ${show(v)}, want { path = "../${name}", optional = true }`);
    } else if (!v || typeof v !== 'object' || Object.keys(v).join() !== 'path' || v.path !== `../${name}`) {
      errs.push(`${name} = ${show(v)}, want { path = "../${name}" } (no features)`);
    }
  }
  return { errs, note: [...deps.entries.keys()].join(', ') };
}

/** Each value of the feature lists of `toml` as [feature, value]: the [features] table and
 *  dotted `features.<name>` keys. */
function featureValues(toml) {
  const out = [];
  const unquote = (s) => s.replace(/["']/g, '');
  for (const t of parseToml(toml)) {
    for (const [k, v] of t.entries) {
      const path = [unquote(t.name), unquote(k)].filter(Boolean).join('.');
      if (!path.startsWith('features.')) continue;
      for (const f of Array.isArray(v) ? v : [v]) out.push([path.slice('features.'.length), f]);
    }
  }
  return out;
}

export const CHECKS = {
  MEMBER(input) {
    const errs = [];
    const ex = table(parseToml(input.rootToml), 'workspace')?.entries.get('exclude');
    if (!Array.isArray(ex)) errs.push(`the root [workspace] exclude is ${show(ex)}, want a list`);
    // A path package has no source line in a lock.
    const local = new Set(lockPackages(input.rootLock).packages.filter((p) => p.source === undefined).map((p) => p.name));
    // The text of a name with no quotes and no spaces: `[profile . "release"]` is profile.release.
    const plain = (n) => n.replace(/["'\s]/g, '');
    const tomls = { [RT]: input.rtToml, [URL_CRATE]: input.urlToml, [HTTP_CRATE]: input.httpToml, [OS_CRATE]: input.osToml, [ZLIB_CRATE]: input.zlibToml, [CRYPTO_CRATE]: input.cryptoToml, [TLS_CRATE]: input.tlsToml };
    for (const crate of JOINED) {
      if (Array.isArray(ex) && ex.includes(crate)) errs.push(`the root [workspace] exclude has "${crate}"`);
      if (!local.has(crate.slice('crates/'.length))) errs.push(`the root Cargo.lock has no path package of ${crate}`);
      if (tomls[crate] === null) {
        errs.push(`${crate}/Cargo.toml is missing`);
        continue;
      }
      for (const t of parseToml(tomls[crate])) {
        // The table by its header, and each key by its full path (`profile.release.lto` at the top).
        for (const path of [plain(t.name), ...[...t.entries.keys()].map((k) => [plain(t.name), plain(k)].filter(Boolean).join('.'))]) {
          if (/^(workspace|profile|patch|replace|package\.workspace)(\.|$)/.test(path)) {
            errs.push(`${crate}/Cargo.toml has ${path} (only the root manifest has it)`);
          }
        }
      }
    }
    for (const p of input.ownLocks) errs.push(`${p} exists (the root Cargo.lock is the only lock)`);
    return { errs, note: JOINED.join(', ') };
  },

  DEPS(input) {
    const r = depsCheck(input.rtToml, ALLOWED_DEPS, REGISTRY_DEPS);
    // DL RT-NET-DEPS: tokio's features are the list of its [dependencies] entry only.
    for (const [feature, value] of featureValues(input.rtToml)) {
      if (/^(dep:)?(tokio|mio)([?/]|$)/.test(value)) {
        r.errs.push(`[features] ${feature} has ${show(value)} (features of tokio and mio only in the [dependencies] entry)`);
      }
    }
    return r;
  },

  FORBID(input) {
    const errs = [];
    for (const p of [`${RT}/src/lib.rs`, `${RT}/src/bin/ep9rt.rs`]) {
      const text = input.rust.get(p);
      if (text === undefined) errs.push(`${p} is missing`);
      else if (!/#!\[\s*forbid\s*\(\s*unsafe_code\s*\)\s*\]/.test(stripRust(text))) {
        errs.push(`${p} has no #![forbid(unsafe_code)]`);
      }
    }
    for (const l of codeLines(input, `${RT}/`)) {
      if (!/\bunsafe\b/.test(l.text)) continue;
      if (l.path === `${RT}/tests/serve_alloc.rs` && COUNTING_ALLOC.some((re) => re.test(l.text))) continue;
      errs.push(`unsafe at ${l.path}:${l.line}`);
    }
    return { errs };
  },

  CHECKPOINT(input) {
    const errs = [];
    const calls = hits(input, `${RT}/src/`, /\bperform_microtask_checkpoint\b/);
    if (calls.length !== 1 || !calls[0].startsWith(`${RT}/src/turn.rs:`)) {
      errs.push(`perform_microtask_checkpoint ${calls.length} times (want once, in turn.rs): ${calls.join(' ')}`);
    }
    for (const at of hits(input, `${RT}/src/`, /\bwith_cx_checkpoint\b/)) errs.push(`with_cx_checkpoint at ${at}`);
    return { errs };
  },

  HOST(input) {
    const errs = [];
    for (const at of hits(input, `${RT}/src/`, /\bwith_module_host\b/)) errs.push(`with_module_host at ${at}`);
    for (const at of hits(input, `${RT}/src/`, /\.\s*run_module\s*\(/)) errs.push(`.run_module( at ${at}`);
    return { errs };
  },

  LOOP(input) {
    return { errs: hits(input, `${RT}/src/loop_/`, /\bep9_vm\b/).map((at) => `ep9_vm at ${at}`) };
  },

  NET(input) {
    return { errs: hits(input, `${RT}/src/net/`, /\bep9_vm\b/).map((at) => `ep9_vm at ${at}`) };
  },

  TOKIO(input) {
    const reactor = `${RT}/src/loop_/reactor.rs`;
    const errs = [];
    for (const l of codeLines(input, `${RT}/src/`)) {
      const at = `${l.path}:${l.line}`;
      if (/\btokio\b/.test(l.text) && l.path !== reactor && !l.path.startsWith(`${RT}/src/net/`)) {
        errs.push(`tokio at ${at} (only in src/loop_/reactor.rs and src/net/)`);
      }
      // DL RT-TIMED-WAIT: one more event source, and only behind the Reactor trait.
      if (/\bmio\b/.test(l.text) && l.path !== reactor) {
        errs.push(`mio at ${at} (only in src/loop_/reactor.rs)`);
      }
      if (/\bnew_current_thread\b/.test(l.text) && l.path !== reactor) {
        errs.push(`new_current_thread at ${at} (only in src/loop_/reactor.rs)`);
      }
    }
    return { errs };
  },

  MODE(input) {
    const errs = [];
    const res = [
      /\bPreset\b/,
      /\bExecOptions\s*::\s*jit\b/,
      /\bExecOptions\s*::\s*jitless\b/,
      /\bbuild_default\b/,
      /\bfrom_name\b/,
    ];
    for (const re of res) for (const at of hits(input, `${RT}/src/`, re)) errs.push(`${re.source} at ${at}`);
    return { errs };
  },

  VALUE(input) {
    return { errs: hits(input, `${RT}/src/`, /\bValue\b/).map((at) => `Value at ${at}`) };
  },

  VEC(input) {
    const errs = [];
    const files = [
      'turn.rs',
      // The web/ files of URLSearchParams (map M4 W7 piece P4a), and of URLPattern (research
      // 38 phase U6c).
      'web/mod.rs',
      'web/url.rs',
      'web/url_pattern.rs',
      'keep.rs',
      'globals.rs',
      // The web/ files that hold JS values (web/codec.rs holds none).
      'web/mod.rs',
      'web/encoding.rs',
      // atob, btoa and performance (R40 W2-2).
      'web/base64.rs',
      'web/performance.rs',
      // The fetch classes (R40 W2-1).
      'web/fetch/mod.rs',
      'web/fetch/headers.rs',
      'web/fetch/request.rs',
      'web/fetch/response.rs',
      'web/fetch/body.rs',
      'web/fetch/class.rs',
      'web/fetch/init.rs',
      'web/fetch/list.rs',
      'web/fetch/webidl.rs',
      'web/class_data.rs',
      // Ep9.serve (R40 W4-4; serve/target.rs holds no JS value).
      'serve.rs',
      'serve/ep9.rs',
      'module/cjs.rs',
      'module/meta.rs',
      'node/mod.rs',
      'node/event_target.rs',
      'node/event_target/data.rs',
      'node/event_target/event.rs',
      'node/event_target/fail.rs',
      'node/event_target/js.rs',
      'node/event_target/listener.rs',
      'node/event_target/target.rs',
      'node/lazy_global.rs',
      'node/process.rs',
      'node/process/console.rs',
      'node/process/env.rs',
      'node/process/more.rs',
      'node/process/report.rs',
      'node/process/warning.rs',
      'node/process/worker.rs',
      'node/readline.rs',
      'node/sys.rs',
      'node/console.rs',
      'node/inspect.rs',
      'node/util.rs',
      'node/util/colors.rs',
      'node/util/inspect_glue.rs',
      'node/util/text.rs',
      'node/util/types.rs',
      'node/util/wrap.rs',
      'node/fs.rs',
      'node/fs/front.rs',
      'node/fs/more.rs',
      'node/fs/ops.rs',
      'node/fs/dir.rs',
      'node/fs/cp.rs',
      'node/fs/copy.rs',
      'node/fs/work.rs',
      'node/os.rs',
      'node/module/mod.rs',
      'node/module/load.rs',
      'node/module/resolve.rs',
      'node/module/hooks_bridge.rs',
      'node/source_map.rs',
      'node/stack.rs',
      'node/vm/arrow.rs',
      'node/vm/compile.rs',
      'node/vm/context.rs',
      'node/vm/function.rs',
      'node/vm/mod.rs',
      'node/vm/script.rs',
      // The modules of M4 exit 3 (node/buffer/codec.rs, node/fs/files.rs, node/fs/remove.rs hold no JS value).
      'node/abort.rs',
      'node/assert/mod.rs',
      'node/assert/async_checks.rs',
      'node/assert/checks.rs',
      'node/assert/compare.rs',
      'node/assert/diff.rs',
      'node/assert/error.rs',
      'node/assert/source.rs',
      'node/buffer/mod.rs',
      'node/buffer/binding.rs',
      'node/buffer/check.rs',
      'node/buffer/class.rs',
      'node/buffer/exports.rs',
      'node/buffer/methods.rs',
      'node/buffer/numbers.rs',
      'node/string_decoder.rs',
      'node/querystring.rs',
      'node/url_legacy.rs',
      'node/crypto.rs',
      'node/crypto/calls.rs',
      'node/crypto/checks.rs',
      'node/crypto/constants.rs',
      'node/crypto/data.rs',
      'node/crypto/hash.rs',
      'node/crypto/random_values.rs',
      'node/crypto/stream.rs',
      'node/crypto/webcrypto.rs',
      'node/crypto/args.rs',
      'node/crypto/certificate.rs',
      'node/crypto/cipher.rs',
      'node/crypto/dh.rs',
      'node/crypto/hmac.rs',
      'node/crypto/info.rs',
      'node/crypto/jobs.rs',
      'node/crypto/kdf.rs',
      'node/crypto/kem.rs',
      'node/crypto/keygen.rs',
      'node/crypto/keys.rs',
      'node/crypto/native.rs',
      'node/crypto/prime.rs',
      'node/crypto/rsa.rs',
      'node/crypto/seam.rs',
      'node/crypto/sig.rs',
      'node/crypto/webcrypto/idl.rs',
      'node/crypto/webcrypto/import.rs',
      'node/crypto/webcrypto/key.rs',
      'node/crypto/x509.rs',
      'node/net_names.rs',
      'node/perf_hooks.rs',
      'node/stream.rs',
      'node/message_event.rs',
      'node/worker.rs',
      'node/worker/class.rs',
      'node/worker_threads.rs',
      'node/worker_threads/io.rs',
      'clone/mod.rs',
      'clone/domexception.rs',
      'clone/write.rs',
      'clone/read.rs',
    ].map((f) => `${RT}/src/${f}`);
    for (const l of codeLines(input, `${RT}/src/`)) {
      if (!files.includes(l.path)) continue;
      const at = `${l.path}:${l.line}`;
      if (/\bVec\b|\bvec!/.test(l.text)) {
        const named = [...l.text.matchAll(/\bVec\s*<\s*([A-Za-z_][\w:]*)/g)].map((m) => m[1]);
        const bad = named.filter((t) => t === '_' || /(^|::)(Local|Value)$/.test(t));
        if (named.length === 0 || bad.length > 0) errs.push(`a Vec with no allowed element type at ${at}`);
      }
      if (/\.\s*collect\b(?!\s*::\s*<)/.test(l.text)) errs.push(`.collect with no turbofish at ${at}`);
    }
    return { errs };
  },

  DEAD(input) {
    return {
      errs: hits(input, `${RT}/src/`, /allow\s*\(\s*dead_code\b/).map((at) => `allow(dead_code) at ${at}`),
    };
  },

  URLCRATE(input) {
    const tables = parseToml(input.urlToml);
    const errs = [];
    // Every table and key name is plain: bare keys joined by dots, with no quote, escape or
    // space around a dot. TOML drops those spaces and reads those escapes, so for any other
    // spelling the text is not the key path: `[target . 'cfg(unix)' . dev-dependencies]` and
    // `["dev-dependencie\u0073"]` are dependency tables to cargo. On a plain name the text is
    // the path, and the tests below read it: a dependency table by its header or by the full
    // dotted path of a key, as in DEPS; here [dependencies] itself is not allowed either, and
    // no [target.*] table at all. (parseToml drops the quotes around a key; what is left must be
    // plain too.)
    const plain = /^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*$/;
    const depPath = /(^|\.)((dev|build)[-_])?dependencies(\.|$)/;
    for (const t of tables) {
      if (t.name !== '' && !plain.test(t.name)) {
        errs.push(`[${t.name}] is not a plain dotted name (${URL_CRATE}: bare keys only, no quote, escape or space around a dot)`);
        continue;
      }
      if (depPath.test(t.name) || /^target(\.|$)/.test(t.name)) {
        errs.push(`[${t.name}] (${URL_CRATE} has no dependency or target table)`);
        continue;
      }
      for (const k of t.entries.keys()) {
        if (!plain.test(k)) {
          errs.push(`key ${show(k)} ${t.name ? `in [${t.name}]` : 'at the top'} is not a plain dotted name (${URL_CRATE}: bare keys only)`);
          continue;
        }
        const path = [t.name, k].filter(Boolean).join('.');
        if (depPath.test(path) || /^target(\.|$)/.test(path)) errs.push(`${path} (${URL_CRATE} has no dependency or target key)`);
      }
    }
    return { errs, note: `${URL_CRATE}: 0 dependencies` };
  },

  HTTPCRATE(input) {
    return pinned(input, HTTP_CRATE, input.httpToml, input.httpBuildRs, HTTP_DEPS);
  },

  ZLIBCRATE(input) {
    return pinned(input, ZLIB_CRATE, input.zlibToml, input.zlibBuildRs, ZLIB_DEPS);
  },

  CRYPTOCRATE(input) {
    return pinned(input, CRYPTO_CRATE, input.cryptoToml, input.cryptoBuildRs, CRYPTO_DEPS, `${CRYPTO_CRATE}/src/ffi/`);
  },

  TLSCRATE(input) {
    return pinned(input, TLS_CRATE, input.tlsToml, input.tlsBuildRs, TLS_DEPS);
  },

  OSCRATE(input) {
    const errs = [];
    const lib = input.rust.get(`${OS_CRATE}/src/lib.rs`);
    if (lib === undefined) errs.push(`${OS_CRATE}/src/lib.rs is missing`);
    else if (!/#!\[\s*deny\s*\(\s*unsafe_code\s*\)\s*\]/.test(stripRust(lib))) errs.push(`${OS_CRATE}/src/lib.rs has no #![deny(unsafe_code)]`);
    for (const at of hits(input, `${OS_CRATE}/`, /\bunsafe\b/)) {
      if (!OS_UNSAFE.some((f) => at.startsWith(`${f}:`))) errs.push(`unsafe at ${at} (only in ${OS_UNSAFE.join(', ')})`);
    }
    return { errs, note: `${OS_CRATE}: unsafe only in ${OS_UNSAFE.length} files` };
  },

  // ---- crates/ep9c (A1 PR-B; row E9) ----

  EP9C_LOCK(input) {
    if (input.ep9cLock === null) return { errs: [`${EP9C}/Cargo.lock is missing`] };
    const root = lockPackages(input.rootLock);
    const ws = lockPackages(input.ep9cLock);
    const errs = [];
    if (ws.version !== root.version) errs.push(`lock version ${show(ws.version)}, root ${show(root.version)}`);
    if (!ws.packages.some((p) => p.name === 'ep9c')) errs.push('no ep9c package');
    const key = (p) => `${p.name} ${p.version}`;
    const byKey = new Map(root.packages.map((p) => [key(p), p]));
    let n = 0;
    for (const p of ws.packages) {
      if (p.name === 'ep9c') continue;
      n++;
      const r = byKey.get(key(p));
      if (!r) errs.push(`${key(p)} is not in the root lock`);
      else if (r.source !== p.source || r.checksum !== p.checksum) {
        errs.push(`${key(p)}: source or checksum differs from the root lock`);
      }
    }
    return { errs, note: `${n} packages equal to the root lock` };
  },

  EP9C_PROFILE(input) {
    if (input.ep9cToml === null) return { errs: [`${EP9C}/Cargo.toml is missing`] };
    return { errs: profileErrs(input.rootToml, input.ep9cToml, 'ep9c'), note: PROFILES.join(', ') };
  },

  EP9C_PATCH(input) {
    if (input.ep9cToml === null || input.ep9cLock === null) {
      return { errs: [`${EP9C}/Cargo.toml or Cargo.lock is missing`] };
    }
    const root = table(parseToml(input.rootToml), 'patch.crates-io');
    const tables = parseToml(input.ep9cToml);
    const ws = table(tables, 'patch.crates-io');
    const errs = [];
    if (!root || !ws) return { errs: ['[patch.crates-io] is missing'] };
    for (const t of tables) {
      if (t.name.startsWith('patch.') && t.name !== 'patch.crates-io') errs.push(`[${t.name}]`);
    }
    // The root patch keys of the packages in the ep9c lock: each must be patched here too.
    const inLock = new Set(lockPackages(input.ep9cLock).packages.map((p) => p.name));
    const want = [...root.entries.keys()].filter((k) => inLock.has(k));
    for (const k of new Set([...want, ...ws.entries.keys()])) {
      const a = root.entries.get(k);
      const b = ws.entries.get(k);
      const path = a && typeof a.path === 'string' ? `../../${a.path}` : undefined;
      if (!a) errs.push(`${k} is not a root [patch.crates-io] key`);
      else if (!want.includes(k)) errs.push(`${k}: not in the ep9c lock (an unused patch line)`);
      else if (!b || Object.keys(b).join() !== 'path' || b.path !== path) {
        errs.push(`${k}: ${show(b)}, want { path = ${show(path)} }`);
      }
    }
    return { errs, note: want.join(', ') };
  },

  EP9C_DEPS(input) {
    if (input.ep9cToml === null) return { errs: [`${EP9C}/Cargo.toml is missing`] };
    return depsCheck(input.ep9cToml, EP9C_DEPS, EP9C_EXACT);
  },

  EP9C_FEATURES(input) {
    if (input.ep9cToml === null) return { errs: [`${EP9C}/Cargo.toml is missing`] };
    const f = table(parseToml(input.ep9cToml), 'features');
    const sorted = (o) => o && Object.fromEntries(Object.entries(o).sort(([a], [b]) => (a < b ? -1 : 1)));
    const got = f ? sorted(Object.fromEntries(f.entries)) : null;
    const ok = show(got) === show(sorted(EP9C_FEATURES));
    return { errs: ok ? [] : [`[features] ${show(got)}, want ${show(EP9C_FEATURES)} (aot only, no jit)`] };
  },

  EP9C_EXCLUDE(input) {
    const ws = table(parseToml(input.rootToml), 'workspace');
    const ex = ws?.entries.get('exclude');
    const ok = Array.isArray(ex) && ex.includes(EP9C);
    return { errs: ok ? [] : [`the root [workspace] exclude ${show(ex)} has no "${EP9C}"`] };
  },
};

export function runChecks(input) {
  const results = [];
  for (const [name, check] of Object.entries(CHECKS)) {
    let r;
    try {
      r = check(input);
    } catch (e) {
      r = { errs: [`the check failed to read its input: ${e.message}`] };
    }
    results.push({ name, errs: r.errs, note: r.note });
  }
  return results;
}

// ---- the self-test -------------------------------------------------------------------------

/** A field name that is a Rust file (a key of `input.rust`). */
const isRustField = (field) => field.startsWith(`${RT}/`) || field.startsWith(`${HTTP_CRATE}/`) || field.startsWith(`${OS_CRATE}/`) || field.startsWith(`${ZLIB_CRATE}/`) || field.startsWith(`${CRYPTO_CRATE}/`) || field.startsWith(`${TLS_CRATE}/`);

/** A copy of `input` with `f` applied to one field or one Rust file. */
function mutate(input, field, f) {
  const out = { ...input, rust: new Map(input.rust) };
  if (isRustField(field)) out.rust.set(field, f(input.rust.get(field) ?? ''));
  else out[field] = f(input[field]);
  return out;
}

const add = (code) => (t) => `${t}\n${code}\n`;
const pre = (code) => (t) => `${code}\n${t}`;
const sub = (a, b) => (t) => t.replace(a, b);

/** [check, field, change, what] for each mutant: the check must fail on it. */
const MUTANTS = [
  ['MEMBER', 'rootToml', sub('"crates/ep9c"', '"crates/ep9c", "crates/ep9_rt"'), 'ep9_rt in exclude'],
  ['MEMBER', 'rootToml', sub('"crates/ep9c"', '"crates/ep9c", "crates/ep9_url"'), 'ep9_url in exclude'],
  ['MEMBER', 'rootToml', sub('"crates/ep9c"', '"crates/ep9c", "crates/ep9_http"'), 'ep9_http in exclude'],
  ['MEMBER', 'rootToml', sub('"crates/ep9c"', '"crates/ep9c", "crates/ep9_os"'), 'ep9_os in exclude'],
  ['MEMBER', 'osToml', add('[profile.release]\nlto = false'), 'an ep9_os profile table'],
  ['MEMBER', 'rootLock', sub('\nname = "ep9_rt"\n', '\nname = "ep9_rx"\n'), 'a root lock with no ep9_rt'],
  ['MEMBER', 'rootLock', sub('\nname = "ep9_http"\nversion = "0.0.0"\n', '\nname = "ep9_http"\nversion = "0.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n'), 'ep9_http from the registry'],
  ['MEMBER', 'rtToml', add('[workspace]'), 'an ep9_rt [workspace] table'],
  ['MEMBER', 'rtToml', sub('license.workspace = true', 'license.workspace = true\nworkspace = "../ep9c"'), 'another workspace root'],
  ['MEMBER', 'urlToml', add('[profile.release]\nlto = "fat"'), 'an ep9_url release profile'],
  ['MEMBER', 'urlToml', add('[profile . "dev"]\nopt-level = 1'), 'a [profile.dev] table, spaces and quotes'],
  ['MEMBER', 'httpToml', pre('profile.release.lto = false'), 'a top-level dotted profile key'],
  ['MEMBER', 'httpToml', add('[patch.crates-io]\nhttparse = { path = "../../third_party/httparse" }'), 'an ep9_http patch table'],
  ['MEMBER', 'ownLocks', () => [`${URL_CRATE}/Cargo.lock`], 'an own lock'],
  ['MEMBER', 'ownLocks', () => [`${RT}/lock-extra.txt`], 'lock-extra.txt'],
  ['DEPS', 'rtToml', sub('\n[features]', '\nserde = "1"\n\n[features]'), 'a registry dependency'],
  ['DEPS', 'rtToml', sub('oxc_resolver = "=11.25.1"', 'oxc_resolver = "11.25.1"'), 'a pin that is not exact'],
  ['DEPS', 'rtToml', sub('oxc_resolver = "=11.25.1"', 'oxc_resolver = { version = "=11.25.1", features = ["yarn_pnp"] }'), 'a resolver feature list'],
  ['DEPS', 'rtToml', sub('ep9_vm = { path = "../ep9_vm" }', 'ep9_vm = { path = "../ep9_vm", features = ["jit"] }'), 'a feature list'],
  ['DEPS', 'rtToml', sub('ep9_url = { path = "../ep9_url" }', 'ep9_url = { path = "../ep9_url", features = ["std"] }'), 'an ep9_url feature list'],
  ['DEPS', 'rtToml', sub('ep9_url = { path = "../ep9_url" }', 'ep9_url = { path = "../../crates/ep9_url" }'), 'an ep9_url path that is not ../ep9_url'],
  ['DEPS', 'rtToml', sub('ep9_url = { path = "../ep9_url" }', 'ep9_url = "0.0.0"'), 'ep9_url from the registry'],
  ['DEPS', 'rtToml', sub('ep9_http = { path = "../ep9_http" }', 'ep9_http = { path = "../ep9_http", features = ["std"] }'), 'an ep9_http feature list'],
  ['DEPS', 'rtToml', sub('ep9_os = { path = "../ep9_os" }', 'ep9_os = { path = "../ep9_platform", package = "ep9_platform" }'), 'ep9_platform under the name ep9_os'],
  ['DEPS', 'rtToml', sub('ep9_os = { path = "../ep9_os" }', 'ep9_os = { path = "../ep9_os" }\nlibc = "0.2.191"'), 'libc in ep9_rt itself'],
  ['DEPS', 'rtToml', sub('ep9_http = { path = "../ep9_http" }', 'ep9_http = { path = "../../crates/ep9_http" }'), 'an ep9_http path that is not ../ep9_http'],
  ['DEPS', 'rtToml', sub('ep9_http = { path = "../ep9_http" }', 'ep9_http = "0.0.0"'), 'ep9_http from the registry'],
  // DL RT-TIMED-WAIT: mio only at the exact pin with exactly the feature list of the row.
  ['DEPS', 'rtToml', sub('mio = { version = "=1.2.6"', 'mio = { version = "1.2.6"'), 'a mio pin that is not exact'],
  ['DEPS', 'rtToml', sub('features = ["os-poll"]', 'features = ["net", "os-poll"]'), 'an added mio feature'],
  ['DEPS', 'rtToml', sub('ep9_inspector = { path = "../ep9_inspector" }', 'ep9_inspector = "0.0.0"'), 'ep9_inspector from the registry'],
  ['DEPS', 'rtToml', sub('ep9_os = { path = "../ep9_os" }', 'ep9_os = { path = "../ep9_os", features = ["std"] }'), 'an ep9_os feature list'],
  ['DEPS', 'rtToml', sub('ep9_napi = { path = "../ep9_napi", optional = true }', 'ep9_napi = { path = "../ep9_napi" }'), 'ep9_napi in every build'],
  // DL RT-NET-DEPS: tokio only at the exact pin with exactly the feature list of the row.
  ['DEPS', 'rtToml', sub('tokio = { version = "=1.55.0", features = ["net", "rt", "time"] }', 'tokio = { version = "1.55.0", features = ["net", "rt", "time"] }'), 'a tokio pin that is not exact'],
  ['DEPS', 'rtToml', sub('tokio = { version = "=1.55.0", features = ["net", "rt", "time"] }', 'tokio = { version = "=1.55.0", features = ["net", "rt", "time", "macros"] }'), 'an added tokio feature'],
  ['DEPS', 'rtToml', sub('tokio = { version = "=1.55.0", features = ["net", "rt", "time"] }', 'tokio = { version = "=1.55.0", features = ["net", "rt", "rt-multi-thread", "time"] }'), 'tokio rt-multi-thread'],
  ['DEPS', 'rtToml', sub('tokio = { version = "=1.55.0", features = ["net", "rt", "time"] }', 'tokio = "=1.55.0"'), 'tokio with no feature list'],
  // A tokio feature through a feature of ep9_rt: the dependency table and the lock stay the same.
  ['DEPS', 'rtToml', sub('jit = ["ep9_vm/jit"]', 'jit = ["ep9_vm/jit", "tokio/rt-multi-thread"]'), 'tokio rt-multi-thread through [features]'],
  ['DEPS', 'rtToml', sub('url-bench = []', 'url-bench = ["tokio?/macros"]'), 'a weak tokio feature through [features]'],
  ['DEPS', 'rtToml', sub('url-bench = []', 'url-bench = ["mio/net"]'), 'a mio feature through [features]'],
  ['DEPS', 'rtToml', add('[dev-dependencies]\ntempfile = "3"'), 'a dev-dependency'],
  ['DEPS', 'rtToml', pre('dev-dependencies = { tempfile = "3" }'), 'a top-level inline dev-dependency'],
  ['DEPS', 'rtToml', add("[target.'cfg(unix)']\ndependencies = { tempfile = \"3\" }"), 'an inline target dependency'],
  ['DEPS', 'rtToml', add('["dev-dependencies"]\ntempfile = "3"'), 'a quoted dev-dependency header'],
  ['FORBID', `${RT}/src/bin/ep9rt.rs`, sub('#![forbid(unsafe_code)]', ''), 'no forbid in the bin'],
  ['FORBID', `${RT}/src/keep.rs`, add('fn f() { unsafe {} }'), 'an unsafe block'],
  ['FORBID', `${RT}/tests/serve.rs`, add('unsafe impl GlobalAlloc for CountingAlloc {}'), 'an allocator in another test'],
  ['FORBID', `${RT}/tests/serve_alloc.rs`, add('fn f() { unsafe {} }'), 'an unsafe block in the allocation test'],
  ['FORBID', `${RT}/tests/serve_alloc.rs`, add('unsafe { System.alloc(l); g() }'), 'more than the System call'],
  ['FORBID', `${RT}/tests/serve_alloc.rs`, add('unsafe fn other() {}'), 'another unsafe function'],
  ['CHECKPOINT', `${RT}/src/runtime.rs`, add('fn x(cx: &mut Cx) { cx.perform_microtask_checkpoint(); }'), 'a second checkpoint call'],
  ['CHECKPOINT', `${RT}/src/turn.rs`, add('fn x(i: &mut Isolate) { i.with_cx_checkpoint(|_| ()); }'), 'with_cx_checkpoint'],
  ['HOST', `${RT}/src/turn.rs`, add('fn y(cx: &mut Cx, u: U) { cx.run_module(u); }'), '.run_module('],
  ['HOST', `${RT}/src/turn.rs`, add('fn y(cx: &mut Cx) { cx.with_module_host(a, b, f); }'), 'with_module_host'],
  ['LOOP', `${RT}/src/loop_/mod.rs`, add('use ep9_vm::Cx;'), 'a VM type in the loop'],
  ['NET', `${RT}/src/net/mod.rs`, add('use ep9_vm::Cx;'), 'a VM type in net/'],
  ['TOKIO', `${RT}/src/runtime.rs`, add('use tokio::net::TcpStream;'), 'tokio in runtime.rs'],
  ['TOKIO', `${RT}/src/net/mod.rs`, add('fn q() { let _ = mio::Poll::new(); }'), 'mio in net/'],
  ['TOKIO', `${RT}/src/net/mod.rs`, add('fn r() { let _ = tokio::runtime::Builder::new_current_thread(); }'), 'a second runtime maker in net/'],
  ['MODE', `${RT}/src/options.rs`, add('fn m() -> ExecOptions { ExecOptions::jitless() }'), 'a mode name'],
  ['VALUE', `${RT}/src/keep.rs`, add('type V = ep9_vm::Value;'), 'a raw Value'],
  ['VEC', `${RT}/src/web/url.rs`, add("fn u<'s>(a: Vec<Local<'s>>) {}"), "Vec<Local<'s>> in web/url.rs"],
  ['VEC', `${RT}/src/web/url_pattern.rs`, add('fn c(i: I) -> u32 { let v = i.collect(); 0 }'), '.collect() in web/url_pattern.rs'],
  ['VEC', `${RT}/src/turn.rs`, sub('Vec<Exception>', 'Vec<_>'), 'Vec<_>'],
  ['VEC', `${RT}/src/globals.rs`, add("fn v<'s>(a: Vec<Local<'s>>) {}"), "Vec<Local<'s>>"],
  ['VEC', `${RT}/src/web/encoding.rs`, add('fn c(i: I) -> u32 { let v = i.collect(); 0 }'), '.collect() in web/encoding.rs'],
  ['VEC', `${RT}/src/web/base64.rs`, add("fn b<'s>(a: Vec<Local<'s>>) {}"), "Vec<Local<'s>> in web/base64.rs"],
  ['VEC', `${RT}/src/web/fetch/headers.rs`, add('fn c(i: I) -> u32 { let v = i.collect(); 0 }'), '.collect() in web/fetch/headers.rs'],
  ['VEC', `${RT}/src/serve.rs`, add("fn s<'s>(a: Vec<Local<'s>>) {}"), "Vec<Local<'s>> in serve.rs"],
  ['VEC', `${RT}/src/keep.rs`, add('fn c(i: I) -> u32 { let v = i.collect(); 0 }'), '.collect()'],
  ['VEC', `${RT}/src/module/cjs.rs`, add("fn w<'s>(a: Vec<Local<'s>>) {}"), "Vec<Local<'s>> in cjs.rs"],
  ['VEC', `${RT}/src/node/inspect.rs`, add("fn w<'s>(a: Vec<Local<'s>>) {}"), "Vec<Local<'s>> in node/inspect.rs"],
  ['VEC', `${RT}/src/clone/write.rs`, add("fn w<'s>(a: Vec<Local<'s>>) {}"), "Vec<Local<'s>> in clone/write.rs"],
  ['DEAD', `${RT}/src/state.rs`, add('#[allow(dead_code)]\nfn z() {}'), 'allow(dead_code)'],
  ['URLCRATE', 'urlToml', add('[dependencies]\nidna = "1"'), 'a dependency'],
  ['URLCRATE', 'urlToml', add('[dependencies]'), 'an empty [dependencies] table'],
  ['URLCRATE', 'urlToml', add('[dev-dependencies]\nproptest = "1"'), 'a dev-dependency'],
  ['URLCRATE', 'urlToml', add('[build-dependencies]\ncc = "1"'), 'a build-dependency'],
  ['URLCRATE', 'urlToml', add("[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\""), 'a target dependency'],
  ['URLCRATE', 'urlToml', pre('dependencies.url = "2"'), 'a top-level dotted dependency key'],
  ['URLCRATE', 'urlToml', add('[workspace]\ndependencies = { url = "2" }'), 'a workspace dependency key'],
  // TOML drops the spaces around a dot and reads the escapes of a quoted name: each of these is a
  // table or key that cargo reads, but its text hides it from a test on the raw name.
  ['URLCRATE', 'urlToml', add("[target . 'cfg(unix)' . dev-dependencies]\nlibc = \"0.2\""), 'a target dev-dependency, spaces around the dots'],
  ['URLCRATE', 'urlToml', add('[dependencies . libc]\nversion = "0.2"'), 'a dependency table, spaces around the dot'],
  ['URLCRATE', 'urlToml', add('["dev-dependencie\\u0073"]\nproptest = "1"'), 'a dev-dependency header with an escape'],
  ['URLCRATE', 'urlToml', pre('"dev-dependencie\\u0073" = { proptest = "1" }'), 'a top-level dev-dependency key with an escape'],
  ['URLCRATE', 'urlToml', add('[profile . dev]\nopt-level = 1'), 'a [profile.dev] table, spaces around the dot'],
  // crates/ep9_http (R40 W4-3): 1 dependency, httparse at its exact pin.
  ['HTTPCRATE', 'httpToml', sub('httparse = "=1.10.1"', 'httparse = "=1.10.1"\nitoa = "1"'), 'a second dependency'],
  ['HTTPCRATE', 'httpToml', sub('httparse = "=1.10.1"', 'httparse = "1.10.1"'), 'a pin that is not exact'],
  ['HTTPCRATE', 'httpToml', sub('httparse = "=1.10.1"', 'httparse = "=1.10.0"'), 'another version'],
  ['HTTPCRATE', 'httpToml', sub('httparse = "=1.10.1"', 'httparse = { version = "=1.10.1", default-features = false }'), 'a table form (a feature change)'],
  ['HTTPCRATE', 'httpToml', add('[dev-dependencies]\nproptest = "1"'), 'a dev-dependency'],
  ['HTTPCRATE', 'httpToml', add('[build-dependencies]\ncc = "1"'), 'a build-dependency'],
  ['HTTPCRATE', 'httpToml', add("[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\""), 'a target dependency'],
  ['HTTPCRATE', 'httpToml', add('[features]\nsimd = []'), 'a [features] table'],
  ['HTTPCRATE', 'httpToml', add('[workspace]\ndependencies = { itoa = "1" }'), 'a workspace dependency key'],
  ['HTTPCRATE', 'httpToml', pre('dependencies.itoa = "1"'), 'a top-level dotted dependency key'],
  ['HTTPCRATE', 'httpToml', add('[dependencies]\nitoa = "1"'), 'a second [dependencies] table'],
  ['HTTPCRATE', `${HTTP_CRATE}/src/lib.rs`, sub(/^#!\[forbid\(unsafe_code\)\]$/m, ''), 'no forbid in src/lib.rs'],
  ['HTTPCRATE', `${HTTP_CRATE}/src/limits.rs`, add('fn f() { unsafe {} }'), 'an unsafe block'],
  ['HTTPCRATE', 'httpBuildRs', () => true, 'a build.rs'],
  // crates/ep9_zlib: the same rule with 4 dependencies.
  ['MEMBER', 'rootToml', sub('"crates/ep9c"', '"crates/ep9c", "crates/ep9_zlib"'), 'ep9_zlib in exclude'],
  ['MEMBER', 'zlibToml', add('[profile.release]\nlto = false'), 'an ep9_zlib profile table'],
  ['ZLIBCRATE', 'zlibToml', sub('zlib-rs = "=0.6.10"', 'zlib-rs = "=0.6.10"\nlibz-sys = "1"'), 'a dependency with C code'],
  ['ZLIBCRATE', 'zlibToml', sub('zlib-rs = "=0.6.10"', 'zlib-rs = "0.6.10"'), 'a pin that is not exact'],
  ['ZLIBCRATE', 'zlibToml', sub('default-features = false', 'default-features = true'), 'the default features of the zstd crate'],
  ['ZLIBCRATE', 'zlibToml', add('[dev-dependencies]\nzstd = "0.13"'), 'a dev-dependency'],
  ['ZLIBCRATE', `${ZLIB_CRATE}/src/lib.rs`, sub(/^#!\[forbid\(unsafe_code\)\]$/m, ''), 'no forbid in src/lib.rs'],
  ['ZLIBCRATE', `${ZLIB_CRATE}/src/zstd.rs`, add('fn f() { unsafe {} }'), 'an unsafe block'],
  ['ZLIBCRATE', 'zlibBuildRs', () => true, 'a build.rs'],
  // crates/ep9_crypto: the same rule, with unsafe code in src/ffi.
  ['MEMBER', 'rootToml', sub('"crates/ep9c"', '"crates/ep9c", "crates/ep9_crypto"'), 'ep9_crypto in exclude'],
  ['CRYPTOCRATE', 'cryptoToml', sub('[dependencies]', '[dependencies]\nopenssl = "0.10"'), 'another C library'],
  ['CRYPTOCRATE', 'cryptoToml', sub('"=0.48.0"', '"0.48.0"'), 'a pin that is not exact'],
  ['CRYPTOCRATE', 'cryptoToml', sub('features = ["prebuilt-nasm"]', 'features = ["prebuilt-nasm", "bindgen"]'), 'another feature of the C library'],
  ['CRYPTOCRATE', `${CRYPTO_CRATE}/src/lib.rs`, sub(/^#!\[deny\(unsafe_code\)\]$/m, ''), 'no deny in src/lib.rs'],
  ['CRYPTOCRATE', `${CRYPTO_CRATE}/src/key.rs`, add('fn f() { unsafe {} }'), 'an unsafe block outside src/ffi'],
  ['CRYPTOCRATE', 'cryptoBuildRs', () => true, 'a build.rs'],
  // crates/ep9_tls: the same rule with its 4 dependencies, and no unsafe code.
  ['MEMBER', 'tlsToml', add('[profile.release]\nlto = false'), 'an ep9_tls profile table'],
  ['TLSCRATE', 'tlsToml', sub('rustls-native-certs = "=0.8.5"', 'rustls-native-certs = "=0.8.5"\nring = "=0.17.14"'), 'another crypto library'],
  ['TLSCRATE', 'tlsToml', sub('"std", "tls12", "aws-lc-rs"', '"std", "tls12", "aws-lc-rs", "logging"'), 'another feature of rustls'],
  ['TLSCRATE', 'tlsToml', sub('"=0.23.49"', '"0.23.49"'), 'a pin that is not exact'],
  ['TLSCRATE', `${TLS_CRATE}/src/lib.rs`, sub(/^#!\[forbid\(unsafe_code\)\]$/m, ''), 'no forbid in src/lib.rs'],
  ['TLSCRATE', `${TLS_CRATE}/src/engine.rs`, add('fn f() { unsafe {} }'), 'an unsafe block'],
  ['TLSCRATE', 'tlsBuildRs', () => true, 'a build.rs'],
  // crates/ep9_os: unsafe code in the files of OS_UNSAFE.
  ['OSCRATE', `${OS_CRATE}/src/lib.rs`, sub(/^#!\[deny\(unsafe_code\)\]$/m, ''), 'no deny in src/lib.rs'],
  ['OSCRATE', `${OS_CRATE}/src/linux.rs`, add('fn f() { unsafe {} }'), 'an unsafe block outside OS_UNSAFE'],
  // crates/ep9c (row E9: these are inv_e9_lock_guard).
  ['EP9C_LOCK', 'ep9cLock', sub(/(\[\[package\]\]\nname = "[^"]+"\nversion = ")([^"]+)"/, '$1$2.9"'), 'a version off the root'],
  ['EP9C_LOCK', 'ep9cLock', sub(/\nversion = (\d+)\n/, '\nversion = 99\n'), 'another lock version'],
  ['EP9C_LOCK', 'ep9cLock', add('[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"'), 'a package the root lock does not have'],
  ['EP9C_PROFILE', 'ep9cToml', sub('codegen-units = 1', 'codegen-units = 2'), 'codegen-units 2'],
  ['EP9C_PROFILE', 'ep9cToml', sub('panic = "abort"', 'panic = "unwind"'), 'panic unwind'],
  ['EP9C_PROFILE', 'ep9cToml', add('[profile.dev]\nopt-level = 1'), 'a [profile.dev] table'],
  ['EP9C_PATCH', 'ep9cToml', sub('path = "../../third_party/regress"', 'path = "../third_party/regress"'), 'a wrong patch path'],
  ['EP9C_PATCH', 'ep9cToml', sub(/\noxc_parser = \{[^}]*\}/, ''), 'no oxc_parser patch'],
  ['EP9C_PATCH', 'ep9cToml', add('icu_calendar = { path = "../../third_party/icu4x/components/calendar" }'), 'an unused patch line'],
  ['EP9C_DEPS', 'ep9cToml', sub('\n[features]', '\nserde = "1"\n\n[features]'), 'a registry dependency'],
  ['EP9C_DEPS', 'ep9cToml', sub('ep9_unit = { path = "../ep9_unit" }', 'ep9_unit = { path = "../ep9_unit", features = ["aot"] }'), 'a feature list'],
  ['EP9C_DEPS', 'ep9cToml', sub('\n[features]', '\nep9_tier = { path = "../ep9_tier" }\n\n[features]'), 'a direct ep9_tier edge (the JIT)'],
  ['EP9C_DEPS', 'ep9cToml', sub(', default-features = false }', ' }'), 'ep9_masm with its default features (jit)'],
  ['EP9C_DEPS', 'ep9cToml', add('[dev-dependencies]\nep9_cli = { path = "../ep9_cli" }'), 'a dev-dependency'],
  ['EP9C_FEATURES', 'ep9cToml', sub('aot = ["ep9_masm/aot", "ep9_unit/aot"]', 'aot = ["ep9_masm/aot", "ep9_unit/aot"]\njit = ["ep9_unit/jit"]'), 'a jit feature'],
  ['EP9C_FEATURES', 'ep9cToml', sub('default = ["aot"]', 'default = []'), 'aot off by default'],
  ['EP9C_EXCLUDE', 'rootToml', sub(/,\s*"crates\/ep9c"/, ''), 'no exclude entry'],
];

/** Code in a comment is not code: each of these must leave every check passing. */
const COMMENT_CONTROLS = [
  [`${RT}/src/keep.rs`, add('// unsafe { } Value allow(dead_code) .collect() Vec<_> perform_microtask_checkpoint')],
  [`${RT}/src/loop_/mod.rs`, add('/* ep9_vm /* nested */ .run_module( ExecOptions::jit */')],
  [`${RT}/src/globals.rs`, add('const S: &str = "// not a comment"; // Value .collect()')],
  [`${RT}/src/net/mod.rs`, add('// ep9_vm tokio new_current_thread')],
];

function selfTest(root) {
  const failures = [];
  // The stripper itself.
  const cases = [
    ['a // b\nc', 'a     \nc'],
    ['a /* b /* c */ d */ e', 'a                   e'],
    ['"// x" y', '"// x" y'],
    [`r#"/* "# z`, `r#"/* "# z`],
    ["'\"' x // y", "'\"' x     "],
    ["fn f<'a>(x: &'a str) // c", "fn f<'a>(x: &'a str)     "],
    ["'/' // c", "'/'     "],
  ];
  for (const [src, want] of cases) {
    const got = stripRust(src);
    if (got !== want) failures.push(`stripRust(${show(src)}) = ${show(got)}, want ${show(want)}`);
  }
  if (stripToml('a = "x # y" # z') !== 'a = "x # y"    ') failures.push('stripToml keeps a # in a string');
  const input = load(root);
  const base = runChecks(input);
  for (const r of base) {
    if (r.errs.length > 0) failures.push(`${r.name} fails on the tree itself: ${r.errs.join('; ')}`);
  }
  for (const [name, field, change, what] of MUTANTS) {
    const before = isRustField(field) ? input.rust.get(field) : input[field];
    const m = mutate(input, field, change);
    const after = isRustField(field) ? m.rust.get(field) : m[field];
    if (after === before) {
      failures.push(`${name} mutant "${what}" does not apply to ${field}`);
      continue;
    }
    const errs = CHECKS[name](m).errs;
    if (errs.length === 0) failures.push(`${name} passes the mutant "${what}"`);
  }
  for (const [field, change] of COMMENT_CONTROLS) {
    for (const r of runChecks(mutate(input, field, change))) {
      if (r.errs.length > 0) failures.push(`${r.name} reads a comment or string as code: ${r.errs.join('; ')}`);
    }
  }
  const names = new Set(MUTANTS.map((m) => m[0]));
  for (const name of Object.keys(CHECKS)) {
    if (!names.has(name)) failures.push(`${name} has no mutant`);
  }
  return failures;
}

// ---- main ------------------------------------------------------------------------------------

function main(argv) {
  let root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
  let self = false;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--self-test') self = true;
    else if (argv[i] === '--root' && i + 1 < argv.length) root = resolve(argv[++i]);
    else {
      console.error(`rt-guards: unknown argument ${argv[i]}\nusage: rt-guards.mjs [--self-test] [--root <repo>]`);
      return 2;
    }
  }
  if (self) {
    const failures = selfTest(root);
    for (const f of failures) console.log(`rt-guards self-test: FAIL ${f}`);
    // A1 row E9: the EP9C_* checks pass on the tree and fail on each of their mutants.
    const e9 = failures.filter((f) => /\bEP9C_/.test(f)).length;
    const e9n = MUTANTS.filter((m) => m[0].startsWith('EP9C_')).length;
    console.log(`rt-guards self-test: inv_e9_lock_guard ${e9 === 0 ? 'ok' : 'FAIL'} (${e9n} ep9c mutants)`);
    console.log(
      `rt-guards self-test: ${failures.length === 0 ? 'ok' : 'FAILED'} (${Object.keys(CHECKS).length} checks, ` +
        `${MUTANTS.length} mutants, ${COMMENT_CONTROLS.length} comment controls)`,
    );
    return failures.length === 0 ? 0 : 1;
  }
  const results = runChecks(load(root));
  let bad = 0;
  for (const r of results) {
    if (r.errs.length === 0) {
      console.log(`rt-guards: ok ${r.name}${r.note ? ` (${r.note})` : ''}`);
    } else {
      bad++;
      for (const e of r.errs) console.log(`rt-guards: FAIL ${r.name}: ${e}`);
    }
  }
  console.log(`rt-guards: ${bad === 0 ? 'all' : results.length - bad} of ${results.length} checks pass`);
  return bad === 0 ? 0 : 1;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2));
}
