//! The A1 invalidation list (`expectations/a1-invalidation.txt`; a1-design.md section 6): the
//! rows that name ep9_unit, the meta-test that ties the list to the `inv_` functions of this
//! crate's tests, and the equality invariant (section 3.5) on a corpus sample (the default
//! run) and on the full BytecodeGen corpus (ignored by default; run it in release).
//!
//! Every cache row uses a cache with the store floor 0 and checks the counts: a MISS or DROP
//! row ends with a store. The tree state and the id text are arguments (section 3.6), so no
//! test depends on the checkout. Row E3 is in `bunit.rs`.

mod a1;
mod common;

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use a1::*;
use common::{Rng, par_map, rehash};
use ep9_bytecode::{ABI_VERSION, CompiledUnit, EvalContext, header_offsets as uo, unit_flags};
use ep9_frontend::CompileOptions;
use ep9_unit::bunit::{self, OpenError, Opened};
use ep9_unit::cache::{
    Config, DropReason, Key, Kind, Lookup, Off, Request, Skip, Stored, Tree, encode_entry,
    key_text, open_with_id_text, read_entry, stored_unit_bytes, unit_size_bound,
};
use ep9_unit::{Outcome, check, offsets as co};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

// ---- The list and the meta-test --------------------------------------------------------------

struct Row {
    id: String,
    test: String,
    places: Vec<String>,
}

fn list() -> Vec<Row> {
    let path = repo_root().join("expectations/a1-invalidation.txt");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n");
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let cols: Vec<&str> = l.split(" | ").collect();
            assert_eq!(cols.len(), 6, "6 columns: {l}");
            assert!(cols.iter().all(|c| !c.trim().is_empty()), "{l}");
            Row {
                id: cols[0].to_string(),
                test: cols[4].to_string(),
                places: cols[5].split(' ').map(str::to_string).collect(),
            }
        })
        .collect()
}

/// The `fn inv_...` names in the test files of this crate.
fn test_functions() -> BTreeSet<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut out = BTreeSet::new();
    for e in fs::read_dir(&dir).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        for line in fs::read_to_string(&p).unwrap().lines() {
            if let Some(rest) = line.trim_start().strip_prefix("fn inv_") {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                out.insert(format!("inv_{name}"));
            }
        }
    }
    out
}

/// The list has the 37 rows of a1-design.md section 6, each test name has the form of its id,
/// each place word is known, and the rows that name ep9_unit and the `inv_` functions of this
/// crate's tests are the same set.
#[test]
fn a1_list_and_tests_agree() {
    let rows = list();
    let mut want: Vec<String> = Vec::new();
    for (c, n) in [('I', 10), ('E', 10), ('F', 4), ('D', 4), ('X', 9)] {
        want.extend((1..=n).map(|i| format!("{c}{i}")));
    }
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids, want, "the 37 ids, in order");
    for r in &rows {
        let prefix = format!("inv_{}_", r.id.to_ascii_lowercase());
        assert!(
            r.test.starts_with(&prefix) && r.test.len() > prefix.len(),
            "{}: {}",
            r.id,
            r.test
        );
        assert!(
            r.test
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "{}",
            r.test
        );
        assert!(!r.places.is_empty());
        for p in &r.places {
            let known = matches!(p.as_str(), "ep9_unit" | "ep9_cli" | "ep9c" | "ci" | "guard")
                || matches!(p.strip_prefix("later:"), Some("C1-b" | "C2-b" | "C3-b"));
            assert!(known, "{}: place {p:?}", r.id);
        }
    }
    let tests: BTreeSet<String> = rows.iter().map(|r| r.test.clone()).collect();
    assert_eq!(tests.len(), rows.len(), "one test per row");
    let listed: BTreeSet<String> = rows
        .iter()
        .filter(|r| r.places.iter().any(|p| p == "ep9_unit"))
        .map(|r| r.test.clone())
        .collect();
    let found = test_functions();
    let no_test: Vec<&String> = listed.difference(&found).collect();
    let no_row: Vec<&String> = found.difference(&listed).collect();
    assert!(
        no_test.is_empty() && no_row.is_empty(),
        "rows that name ep9_unit without a test: {no_test:?}; tests without such a row: \
         {no_row:?}"
    );
}

// ---- The equality invariant ------------------------------------------------------------------

/// The CommonJS wrapper form (the runtime's wrapper text is its own; the key takes the text
/// that the front end gets).
fn commonjs(text: &str) -> String {
    format!("(function (exports, require, module, __filename, __dirname) {{ {text}\n}})")
}

/// The `.js` and `.mjs` files (with `cjs`, also `.cjs`) under `dir` of at most `max_len` bytes,
/// sorted; `.git` and `node_modules` are passed over.
fn files_under(dir: &Path, cjs: bool, max_len: u64) -> Vec<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    let mut found = Vec::new();
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name()
                    .is_some_and(|n| n != ".git" && n != "node_modules")
                {
                    stack.push(p);
                }
            } else if p
                .extension()
                .is_some_and(|x| x == "js" || x == "mjs" || (cjs && x == "cjs"))
                && fs::metadata(&p).is_ok_and(|m| m.len() <= max_len)
            {
                found.push(p);
            }
        }
    }
    found.sort();
    found
}

/// A corpus file, and whether it is a test262 test (its front matter can name the module flag).
type CorpusFile = (PathBuf, bool);

/// The sample of the default run: the e2e programs of ep9_cli (in the repo; at least 300), the
/// test262 harness and every 40th test262 file under 16 KiB of `test/language` (when the
/// checkout is there), and the Octane and V8 v7 pins (when they are there). The corpus that
/// section 3.5 names is [`corpus_full`].
fn corpus_sample() -> Vec<CorpusFile> {
    let root = repo_root();
    let tp = root.join("third_party");
    let mut files: Vec<CorpusFile> = Vec::new();
    let e2e = files_under(&root.join("crates/ep9_cli/tests/e2e"), true, u64::MAX);
    assert!(e2e.len() >= 300, "the e2e programs: {}", e2e.len());
    files.extend(e2e.into_iter().map(|p| (p, false)));
    let harness = files_under(&tp.join("test262/harness"), true, u64::MAX);
    files.extend(harness.into_iter().map(|p| (p, false)));
    let language = files_under(&tp.join("test262/test/language"), true, 16 << 10);
    files.extend(language.into_iter().step_by(40).map(|p| (p, true)));
    for pin in ["bench-octane", "bench-v8v7"] {
        let pin = files_under(&tp.join(pin), true, u64::MAX);
        files.extend(pin.into_iter().map(|p| (p, false)));
    }
    files
}

/// The BytecodeGen corpus of section 3.5 (`corpus_files` in ep9_frontend's
/// `bytecodegen/corpus.rs`): all of test262 `test/`, the test262 harness and the 3 bench pins,
/// `.js` and `.mjs`. Each of the 5 directories must have files.
fn corpus_full() -> Vec<CorpusFile> {
    let tp = repo_root().join("third_party");
    let mut files: Vec<CorpusFile> = Vec::new();
    for (dir, test262) in [
        ("test262/test", true),
        ("test262/harness", false),
        ("bench-octane", false),
        ("bench-v8v7", false),
        ("bench-jetstream", false),
    ] {
        let found = files_under(&tp.join(dir), false, u64::MAX);
        assert!(
            !found.is_empty(),
            "third_party/{dir} has no .js or .mjs file: run scripts/sync-test262.sh and \
             scripts/sync-bench.sh first"
        );
        files.extend(found.into_iter().map(|p| (p, test262)));
    }
    files
}

/// Whether a test262 front matter (`/*--- ... ---*/`) names the `module` flag: inline
/// (`flags: [module]`) or as a block list (`flags:`, then `- module` lines).
fn module_flag(text: &str) -> bool {
    let Some(front) = text
        .split("/*---")
        .nth(1)
        .and_then(|rest| rest.split("---*/").next())
    else {
        return false;
    };
    let mut lines = front.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = line.trim_start().strip_prefix("flags:") else {
            continue;
        };
        if rest.trim().is_empty() {
            return lines
                .map_while(|l| l.trim().strip_prefix('-'))
                .any(|f| f.trim() == "module");
        }
        return rest
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "module");
    }
    false
}

/// Whether the test262 harness runs `text` (of `path`) as a module: a `.mjs` file, or a test262
/// test whose front matter names the module flag.
fn is_module(path: &Path, test262: bool, text: &str) -> bool {
    path.extension().is_some_and(|x| x == "mjs") || (test262 && module_flag(text))
}

#[test]
fn module_flag_reads_both_list_forms() {
    let front = |flags: &str| format!("/*---\ndescription: x\n{flags}\n---*/\nexport {{}};\n");
    assert!(module_flag(&front("flags: [module]")));
    assert!(module_flag(&front("flags: [onlyStrict, module]")));
    assert!(module_flag(&front("flags:\n  - module\n  - async")));
    assert!(module_flag(&front("flags:\n  - async\n  - module")));
    assert!(!module_flag(&front("flags: [onlyStrict]")));
    assert!(!module_flag(&front(
        "flags:\n  - noStrict\nnegative:\n  type: module"
    )));
    assert!(!module_flag(&front("features: [module-thing]")));
    assert!(!module_flag("export {};\n"));
}

/// Section 3.5 on `files`: for each text and each kind (a module: the module kind only; else
/// sloppy and strict script, completion and the CommonJS wrapper), a lookup after the store
/// gives the unit that the compile gives (the build id apart), with the same content hash. A
/// key that an earlier text of the run gave (two files with one text) is checked once. Each
/// entry is removed after its check, and the cache root at the end. Gives the unit count.
///
/// The bytecode unit of each one opens in full (`bunit::open`), and the strict script unit fits a
/// sloppy run only if the text is strict by itself (`bunit::stale_reason`).
fn check_corpus(name: &str, files: &[CorpusFile]) -> usize {
    let cache = open(name);
    let host = test_host();
    let seen: Mutex<HashSet<[u8; 32]>> = Mutex::new(HashSet::new());
    // Per file: [units, compile errors, keys seen before, files not read as UTF-8, texts with a Use
    // Strict Directive, the ones of them that `stale_reason` is not sure of].
    let counts = par_map(files, |(path, test262)| {
        let mut n = [0usize; 6];
        let Ok(text) = fs::read_to_string(path) else {
            n[3] = 1;
            return n;
        };
        let module = is_module(path, *test262, &text);
        let wrapped;
        let reqs = if module {
            vec![Request::js(Kind::Module, true, &text).unwrap()]
        } else {
            wrapped = commonjs(&text);
            vec![
                Request::js(Kind::Script, false, &text).unwrap(),
                Request::js(Kind::Script, true, &text).unwrap(),
                Request::js(Kind::Completion, false, &text).unwrap(),
                Request::js(Kind::CommonJs, false, &wrapped).unwrap(),
            ]
        };
        let mut by_text = None; // the sloppy script unit is strict
        for req in &reqs {
            let key = cache.key(req);
            if !seen.lock().unwrap().insert(*key.id()) {
                n[2] += 1;
                continue;
            }
            let Some(unit) = compile(req) else {
                n[1] += 1;
                continue;
            };
            assert!(
                matches!(cache.lookup(&key, req.text()), Lookup::Miss),
                "{}",
                path.display()
            );
            assert_eq!(
                cache.store(&key, &unit),
                Stored::Written,
                "{}",
                path.display()
            );
            match cache.lookup(&key, req.text()) {
                Lookup::Hit(hit) => assert_same_unit(&hit, &unit),
                other => panic!("{} {:?}: {other:?}", path.display(), req.kind()),
            }
            fs::remove_file(cache.entry_path(&key)).expect("the checked entry is removed");
            n[0] += 1;
            let bytes = bytecode_unit(&unit, req.text(), &host).encode();
            let opened = bunit::open(&bytes, &host).outcome_name();
            assert_eq!(opened, "load", "{} {:?}", path.display(), req.kind());
            if req.kind() == Kind::Script && req.flags() & unit_flags::STRICT == 0 {
                by_text = Some(unit.header.strict);
            } else if req.kind() == Kind::Script
                && let Some(by_text) = by_text
            {
                let fits = bunit::fits_text(&unit, &text, reqs[0].flags());
                assert!(by_text || !fits, "{}", path.display());
                n[4] += usize::from(by_text);
                n[5] += usize::from(by_text && !fits);
            }
        }
        n
    });
    let sum = |i: usize| counts.iter().map(|c| c[i]).sum::<usize>();
    let (units, errors, seen_before, unread) = (sum(0), sum(1), sum(2), sum(3));
    let s = cache.stats();
    println!(
        "{name}: {} files, {units} units, {errors} compile errors, {seen_before} keys seen \
         before, {unread} files not UTF-8; {} texts with a directive, {} of them not seen; {s}",
        files.len(),
        sum(4),
        sum(5)
    );
    assert!(sum(5) * 100 <= sum(4), "the scan of the directives");
    assert_eq!((s.hit, s.store, s.drop()), (units as u64, units as u64, 0));
    // Each entry is gone: remove the root with its directories (`cc1/<build>/<2 hex>`).
    let root = cache.dir().ancestors().nth(2).expect("the cache root");
    fs::remove_dir_all(root).expect("the corpus cache root is removed");
    units
}

/// Section 3.5 on [`corpus_sample`], the default run. Debug and release.
#[test]
fn hit_equals_compile_on_the_corpus() {
    let units = check_corpus("corpus", &corpus_sample());
    assert!(units >= 1000, "{units} units");
}

/// Section 3.5 on [`corpus_full`], the corpus that the design names (about 54,000 files; it
/// needs the test262 and bench checkouts). Ignored by default; run it in release:
/// `cargo test -p ep9_unit --release --locked --test invalidation -- --ignored --nocapture`.
#[test]
#[ignore = "the full corpus: needs the test262 and bench checkouts; run in release on demand"]
fn hit_equals_compile_on_the_full_corpus() {
    let units = check_corpus("full-corpus", &corpus_full());
    assert!(units >= 100_000, "{units} units");
}

// ---- Rows I ----------------------------------------------------------------------------------

/// Stores the compile of `req`; it must be a new entry (MISS, or after a DROP).
fn store_new(cache: &ep9_unit::cache::Cache, req: &Request<'_>) -> ep9_bytecode::VerifiedUnit {
    let key = cache.key(req);
    let unit = compile(req).expect("compiles");
    assert_eq!(cache.store(&key, &unit), Stored::Written);
    unit
}

fn hit(cache: &ep9_unit::cache::Cache, req: &Request<'_>) -> ep9_bytecode::VerifiedUnit {
    match cache.lookup(&cache.key(req), req.text()) {
        Lookup::Hit(u) => *u,
        other => panic!("a hit: {other:?}"),
    }
}

fn miss(cache: &ep9_unit::cache::Cache, req: &Request<'_>) {
    let got = cache.lookup(&cache.key(req), req.text());
    assert!(matches!(got, Lookup::Miss), "a miss: {got:?}");
}

#[test]
fn inv_i1_source_byte() {
    let cache = open("i1");
    let a = program(30, 300);
    let b = a.replacen("return a *", "return b *", 1);
    assert_eq!(a.len(), b.len());
    assert_ne!(a, b);
    let (ra, rb) = (script(&a), script(&b));
    assert_ne!(cache.key(&ra), cache.key(&rb));
    let ua = store_new(&cache, &ra);
    miss(&cache, &rb);
    store_new(&cache, &rb);
    assert_same_unit(&hit(&cache, &ra), &ua);
    assert_eq!(cache.stats().store, 2);
    // The bytecode unit of a is stale for b.
    assert!(bunit::fits_text(&ua, &a, ra.flags()));
    assert!(!bunit::fits_text(&ua, &b, rb.flags()));
}

#[test]
fn inv_i4_bom() {
    let cache = open("i4");
    let a = program(31, 200);
    let b = format!("\u{FEFF}{a}");
    let (ra, rb) = (script(&a), script(&b));
    assert_ne!(cache.key(&ra), cache.key(&rb));
    let ua = store_new(&cache, &ra);
    miss(&cache, &rb);
    // U+FEFF is JS white space: the text with the BOM compiles too.
    let ub = store_new(&cache, &rb);
    assert_same_unit(&hit(&cache, &rb), &ub);
    assert_same_unit(&hit(&cache, &ra), &ua);
    assert_eq!(cache.stats().store, 2);
    assert!(!bunit::fits_text(&ua, &b, rb.flags()));
}

#[test]
fn inv_i6_kind() {
    let cache = open("i6");
    let text = program(32, 200);
    let reqs: Vec<Request<'_>> = Kind::ALL
        .into_iter()
        .map(|k| Request::js(k, false, &text).unwrap())
        .collect();
    let keys: BTreeSet<[u8; 32]> = reqs.iter().map(|r| *cache.key(r).id()).collect();
    assert_eq!(keys.len(), 4, "one entry per kind");
    let units: Vec<_> = reqs.iter().map(|r| store_new(&cache, r)).collect();
    for (r, u) in reqs.iter().zip(&units) {
        assert_same_unit(&hit(&cache, r), u);
    }
    assert_eq!(cache.stats().store, 4);
    // A script unit under the module key: another code kind.
    let module_key = cache.key(&reqs[2]);
    let entry = encode_entry(&module_key, &stored_unit_bytes(&units[0], cache.build_id()));
    assert_eq!(
        read_entry(&entry, &module_key, cache.build_id(), &text).err(),
        Some(DropReason::Kind)
    );
    // The bytecode unit: source flags that differ from the unit's are a load error.
    let host = test_host();
    let mut t = bytecode_unit(&units[0], &text, &host);
    t.header.source_flags = reqs[2].flags();
    let bytes = t.encode();
    assert!(matches!(
        bunit::open(&bytes, &host),
        Opened::LoadError(OpenError::Disagree("flags"))
    ));
    assert!(!bunit::fits_text(&units[0], &text, reqs[2].flags()));
}

#[test]
fn inv_i7_strict() {
    let cache = open("i7");
    let text = program(33, 200);
    let sloppy = Request::js(Kind::Script, false, &text).unwrap();
    let strict = Request::js(Kind::Script, true, &text).unwrap();
    assert_ne!(cache.key(&sloppy), cache.key(&strict));
    let us = store_new(&cache, &sloppy);
    miss(&cache, &strict);
    let ut = store_new(&cache, &strict);
    assert_same_unit(&hit(&cache, &sloppy), &us);
    assert_same_unit(&hit(&cache, &strict), &ut);
    assert_eq!(cache.stats().store, 2);
    // A sloppy unit under the strict key.
    let key = cache.key(&strict);
    let entry = encode_entry(&key, &stored_unit_bytes(&us, cache.build_id()));
    assert_eq!(
        read_entry(&entry, &key, cache.build_id(), &text).err(),
        Some(DropReason::Flags)
    );
    assert!(!bunit::fits_text(&us, &text, strict.flags()));
    // The strict unit for the sloppy run: the text has no directive, so it is another program.
    assert!(!bunit::fits_text(&ut, &text, sloppy.flags()));
    assert!(bunit::fits_text(&ut, &text, strict.flags()));
}

#[test]
fn inv_i8_ts_flags() {
    let cache = open("i8");
    let text = program(34, 100);
    let ts = unit_flags::TYPESCRIPT;
    let variants = [
        0,
        ts,
        ts | unit_flags::TS_USE_DEFINE_FOR_CLASS_FIELDS,
        ts | unit_flags::TS_EXPERIMENTAL_DECORATORS,
        ts | unit_flags::TS_EMIT_DECORATOR_METADATA,
    ];
    let reqs: Vec<Request<'_>> = variants
        .iter()
        .map(|&f| Request::new(Kind::Script, f, &text).unwrap())
        .collect();
    let keys: BTreeSet<[u8; 32]> = reqs.iter().map(|r| *cache.key(r).id()).collect();
    assert_eq!(keys.len(), variants.len(), "each TS bit is in the key");
    let js = store_new(&cache, &reqs[0]);
    for r in &reqs[1..] {
        miss(&cache, r);
        // Key level until H3 builds TS: a JavaScript unit under a TS key is dropped.
        let key = cache.key(r);
        let entry = encode_entry(&key, &stored_unit_bytes(&js, cache.build_id()));
        assert_eq!(
            read_entry(&entry, &key, cache.build_id(), &text).err(),
            Some(DropReason::Flags)
        );
        assert!(!bunit::fits_text(&js, &text, r.flags()));
    }
    assert_eq!(cache.stats().store, 1);
}

/// MC-w32-5 (KR-3): two eval texts that differ only in a lone surrogate have one source hash
/// (each lone surrogate is U+FFFD in the parse text), but their keys differ: the key hashes the
/// exact text that the front end gets.
#[test]
fn inv_i10_shim_text_key() {
    let (a, b) = ("'\u{FDD0}d800';", "'\u{FDD0}dc00';");
    assert_eq!(
        ep9_frontend::eval_source_text(&[0x27, 0xd800, 0x27, 0x3b]),
        a,
        "the shim text form"
    );
    let ctx = EvalContext::default();
    let ua = ep9_frontend::compile_eval(a, &ctx, CompileOptions::default()).unwrap();
    let ub = ep9_frontend::compile_eval(b, &ctx, CompileOptions::default()).unwrap();
    assert_eq!(ua.header.source_hash, ub.header.source_hash);
    let build = [7u8; 16];
    let ka = Key::new(&build, ABI_VERSION, &script(a));
    let kb = Key::new(&build, ABI_VERSION, &script(b));
    assert_ne!(ka.id(), kb.id());
    assert_ne!(ka.text_digest(), kb.text_digest());
    assert_ne!(
        *ka.text_digest(),
        ua.header.source_hash,
        "never source_hash"
    );
}

// ---- Rows E ----------------------------------------------------------------------------------

#[test]
fn inv_e1_build_id() {
    let root = fresh_dir("e1");
    let a = open_in(&root, &id_text("1.99.1"));
    let b = open_in(&root, &id_text("1.99.2"));
    assert_ne!(a.build_id(), b.build_id());
    assert_ne!(a.dir(), b.dir());
    let text = program(40, 200);
    let req = script(&text);
    let (ka, kb) = (a.key(&req), b.key(&req));
    assert_ne!(ka, kb, "the build line");
    let unit = store_new(&a, &req);
    miss(&b, &req);
    // A changed id in a file: b's key, a unit of a's build.
    let entry = encode_entry(&kb, &stored_unit_bytes(&unit, a.build_id()));
    let path = b.entry_path(&kb);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &entry).unwrap();
    assert!(matches!(
        b.lookup(&kb, &text),
        Lookup::Drop(DropReason::BuildId)
    ));
    assert!(!path.exists(), "a dropped entry is deleted");
    store_new(&b, &req);
    assert_same_unit(&hit(&b, &req), &unit);
    assert_eq!(b.stats().store, 1);
    // The bytecode unit of another build: SOURCE.
    let host = test_host();
    let mut t = bytecode_unit(&unit, &text, &host);
    t.header.engine_build_id = *b"another-build-id";
    let bytes = t.encode();
    match bunit::open(&bytes, &host) {
        Opened::Source { source, .. } => assert_eq!(source, text),
        other => panic!("{other:?}"),
    }
}

#[test]
fn inv_e2_abi() {
    let cache = open("e2");
    let text = program(41, 200);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).unwrap();
    let inner = changed_unit_bytes(&unit, cache.build_id(), |b| {
        b[uo::ABI_VERSION..uo::ABI_VERSION + 4].copy_from_slice(&(ABI_VERSION + 1).to_le_bytes());
    });
    let path = cache.entry_path(&key);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, encode_entry(&key, &inner)).unwrap();
    assert!(matches!(
        cache.lookup(&key, &text),
        Lookup::Drop(DropReason::Abi)
    ));
    store_new(&cache, &req);
    hit(&cache, &req);
    assert_eq!(cache.stats().store, 1);
    // The bytecode unit: another bytecode ABI in the header is SOURCE.
    let host = test_host();
    let mut t = bytecode_unit(&unit, &text, &host);
    t.header.versions.bytecode_abi += 1;
    let bytes = t.encode();
    assert_eq!(check(&bytes, &host), Outcome::Source);
    assert_eq!(bunit::open(&bytes, &host).outcome_name(), "source");
}

/// KR-7: no cache for a dirty or unknown tree, an id text that names no commit, or another
/// commit than the tree's.
#[test]
fn inv_e4_dirty_build_off() {
    let root = fresh_dir("e4");
    let with = |tree: Tree, id: &str| -> Result<(), Off> {
        open_with_id_text(Config::new(&root, tree), id).map(|_| ())
    };
    let clean = Tree::Clean {
        commit: COMMIT.into(),
    };
    let id = default_id_text();
    assert_eq!(with(clean.clone(), &id), Ok(()));
    assert_eq!(
        with(Tree::from_line(&format!("commit {COMMIT} dirty")), &id),
        Err(Off::Dirty)
    );
    assert_eq!(with(Tree::Dirty, &id), Err(Off::Dirty));
    assert_eq!(with(Tree::Unknown, &id), Err(Off::Unknown));
    assert_eq!(
        with(Tree::from_line("commit unknown"), &id),
        Err(Off::Unknown)
    );
    let other = Tree::Clean {
        commit: "f".repeat(40),
    };
    assert_eq!(with(other, &id), Err(Off::CommitDiffers));
    let unknown_id = id.replace(COMMIT, "unknown");
    assert_eq!(with(clean.clone(), &unknown_id), Err(Off::Unknown));
    assert_eq!(with(clean.clone(), "garbage\n"), Err(Off::Unknown));
    assert_eq!(with(clean.clone(), ""), Err(Off::Unknown));
    assert_eq!(
        with(clean, &id.replace(COMMIT, &COMMIT.to_uppercase())),
        Ok(()),
        "hex case"
    );
    assert!(!root.join("cc1").exists(), "nothing written");
}

#[test]
fn inv_e8_format_versions() {
    let cache = open("e8");
    let text = program(42, 200);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).unwrap();
    let good = encode_entry(&key, &stored_unit_bytes(&unit, cache.build_id()));
    let path = cache.entry_path(&key);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // The envelope version.
    let mut e = good.clone();
    e[8] = 2;
    fs::write(&path, &e).unwrap();
    assert!(matches!(
        cache.lookup(&key, &text),
        Lookup::Drop(DropReason::Version)
    ));
    // The hash algorithm id of the CompiledUnit (content hash made right again).
    let inner = changed_unit_bytes(&unit, cache.build_id(), |b| b[uo::HASH_ALGORITHM] = 2);
    fs::write(&path, encode_entry(&key, &inner)).unwrap();
    assert!(matches!(
        cache.lookup(&key, &text),
        Lookup::Drop(DropReason::Decode)
    ));
    store_new(&cache, &req);
    assert_eq!(cache.stats().store, 1);
    // The bytecode unit: the container version and the hash algorithm id.
    let host = test_host();
    let bytes = bytecode_unit(&unit, &text, &host).encode();
    for (at, value) in [(co::CONTAINER_VERSION, 5u8), (co::HASH_ALG, 2)] {
        let mut b = bytes.clone();
        b[at] = value;
        rehash(&mut b);
        assert!(
            matches!(
                bunit::open(&b, &host),
                Opened::LoadError(OpenError::Check(_))
            ),
            "byte {at}"
        );
    }
}

#[test]
fn inv_e10_override_build_off() {
    let root = fresh_dir("e10");
    for id in [
        "override 00112233445566778899aabbccddeeff\n",
        "override 00112233445566778899AABBCCDDEEFF\n",
    ] {
        let clean = Tree::Clean {
            commit: COMMIT.into(),
        };
        assert_eq!(
            open_with_id_text(Config::new(&root, clean), id).err(),
            Some(Off::Override)
        );
    }
}

// ---- Rows D ----------------------------------------------------------------------------------

/// The key text has no snapshot line, and a lookup reads no host field: a hit does not depend
/// on a snapshot. A bytecode unit on a host with another root-shape hash (a loaded snapshot)
/// is NATIVE-N/A, with the same unit. The run test with a snapshot waits for C1-b.
#[test]
fn inv_d1_snapshot() {
    let kt = key_text(&[0; 16], ABI_VERSION, Kind::Script, 0, 1, &[0; 32]);
    for line in kt.lines() {
        let word = line.split(' ').next().unwrap();
        assert!(
            !["snapshot", "root", "shapes", "cpu", "host"]
                .iter()
                .any(|w| word.contains(w)),
            "{line}"
        );
    }
    let cache = open("d1");
    let text = program(50, 150);
    let unit = store_new(&cache, &script(&text));
    assert_same_unit(&hit(&cache, &script(&text)), &unit);
    let host = test_host();
    let bytes = bytecode_unit(&unit, &text, &host).encode();
    let mut snap_host = host;
    snap_host.root_shapes = *b"snapshot";
    match bunit::open(&bytes, &snap_host) {
        Opened::NativeNa { unit: u, .. } => assert_same_unit(&u, &unit),
        other => panic!("{other:?}"),
    }
}

#[test]
fn inv_d3_module_kind() {
    let cache = open("d3");
    let text = program(51, 200);
    let s = Request::js(Kind::Script, false, &text).unwrap();
    let m = Request::js(Kind::Module, true, &text).unwrap();
    let c = Request::js(Kind::CommonJs, false, &text).unwrap();
    assert_ne!(cache.key(&s), cache.key(&m));
    assert_ne!(cache.key(&c), cache.key(&m));
    let us = store_new(&cache, &s);
    miss(&cache, &m);
    let um = store_new(&cache, &m);
    assert_eq!(cache.stats().store, 2);
    assert!(!bunit::fits_text(&us, &text, m.flags()), "stale");
    assert!(!bunit::fits_text(&um, &text, s.flags()), "stale");
}

// ---- Rows X ----------------------------------------------------------------------------------

/// A small entry and its key, text and unit.
fn sample_entry(
    cache: &ep9_unit::cache::Cache,
    seed: u32,
) -> (String, Key, ep9_bytecode::VerifiedUnit, Vec<u8>) {
    let text = program(seed, 60);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).unwrap();
    let entry = encode_entry(&key, &stored_unit_bytes(&unit, cache.build_id()));
    (text, key, unit, entry)
}

#[test]
fn inv_x1_truncation() {
    let cache = open("x1");
    let (text, key, unit, entry) = sample_entry(&cache, 60);
    let id = *cache.build_id();
    assert!(read_entry(&entry, &key, &id, &text).is_ok());
    for n in 0..entry.len() {
        assert!(
            read_entry(&entry[..n], &key, &id, &text).is_err(),
            "length {n}"
        );
    }
    // A torn file on disk: dropped and deleted, then stored again.
    let path = cache.entry_path(&key);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    for n in [0, 1, 63, 64, 65, entry.len() / 2, entry.len() - 1] {
        fs::write(&path, &entry[..n]).unwrap();
        assert!(matches!(cache.lookup(&key, &text), Lookup::Drop(_)), "{n}");
        assert!(!path.exists());
    }
    store_new(&cache, &script(&text));
    assert!(cache.stats().store >= 1);
    // The bytecode unit: every length below the whole is a load error.
    let host = test_host();
    let bytes = bytecode_unit(&unit, &text, &host).encode();
    for n in 0..bytes.len() {
        assert_eq!(bunit::open(&bytes[..n], &host).outcome_name(), "load-error");
    }
}

/// 10^5 random bit flips of an entry and of a bytecode unit: never a panic, never a hit, and a
/// load error for each unit.
#[test]
fn inv_x2_bit_flips() {
    let cache = open("x2");
    let (text, key, unit, entry) = sample_entry(&cache, 61);
    let id = *cache.build_id();
    let host = test_host();
    let bytes = bytecode_unit(&unit, &text, &host).encode();
    const CASES: u64 = 100_000;
    let seeds: Vec<u64> = (0..64).collect();
    let per = CASES.div_ceil(seeds.len() as u64);
    par_map(&seeds, |&seed| {
        let mut rng = Rng::new(0xa1 ^ seed << 8);
        let (mut e, mut b) = (entry.clone(), bytes.clone());
        for _ in 0..per {
            let i = rng.below(e.len() as u64) as usize;
            let bit = 1u8 << rng.below(8);
            e[i] ^= bit;
            assert!(read_entry(&e, &key, &id, &text).is_err(), "entry byte {i}");
            e[i] ^= bit;
            let j = rng.below(b.len() as u64) as usize;
            b[j] ^= bit;
            assert_eq!(
                bunit::open(&b, &host).outcome_name(),
                "load-error",
                "unit byte {j}"
            );
            b[j] ^= bit;
        }
    });
    assert!(read_entry(&entry, &key, &id, &text).is_ok());
}

/// Each envelope field and each CompiledUnit header field changed (with the unit's content hash
/// right again) drops the entry by its reason; every header byte changed drops it. For a
/// bytecode unit, each header byte changed (and rehashed) gives the S3 outcome of its field,
/// and a load error where the sections then disagree.
#[test]
fn inv_x3_field_mutations() {
    let cache = open("x3");
    let (text, key, unit, entry) = sample_entry(&cache, 62);
    let id = *cache.build_id();
    let read = |e: &[u8]| read_entry(e, &key, &id, &text).err();
    // The envelope.
    let envelope: [(usize, DropReason); 6] = [
        (0, DropReason::Magic),
        (8, DropReason::Version),
        (12, DropReason::HeaderSize),
        (16, DropReason::Key),
        (48, DropReason::Length),
        (56, DropReason::Reserved),
    ];
    for (at, want) in envelope {
        let mut e = entry.clone();
        e[at] ^= 1;
        assert_eq!(read(&e), Some(want), "envelope byte {at}");
    }
    // The CompiledUnit header, its content hash made right again.
    let fl = uo::FLAGS;
    type Edit = Box<dyn Fn(&mut Vec<u8>)>;
    fn ed(f: impl Fn(&mut Vec<u8>) + 'static) -> Edit {
        Box::new(f)
    }
    let unit_fields: Vec<(&str, Edit, DropReason)> = vec![
        ("magic", ed(|b| b[0] ^= 1), DropReason::UnitHeader),
        ("abi", ed(|b| b[uo::ABI_VERSION] ^= 1), DropReason::Abi),
        (
            "header size",
            ed(|b| b[uo::HEADER_SIZE] ^= 1),
            DropReason::UnitHeader,
        ),
        (
            "total size",
            ed(|b| b[uo::TOTAL_SIZE] ^= 1),
            DropReason::Decode,
        ),
        (
            "an undefined flag",
            ed(move |b| b[fl + 3] |= 0x80),
            DropReason::Decode,
        ),
        (
            "the TS flag",
            ed(move |b| b[fl + 1] |= 1),
            DropReason::Flags,
        ),
        (
            "hash algorithm",
            ed(|b| b[uo::HASH_ALGORITHM] = 2),
            DropReason::Decode,
        ),
        ("reserved", ed(|b| b[uo::RESERVED0] = 1), DropReason::Decode),
        (
            "source hash",
            ed(|b| b[uo::SOURCE_HASH] ^= 1),
            DropReason::SourceHash,
        ),
        (
            "build id",
            ed(|b| b[uo::BUILD_ID] ^= 1),
            DropReason::BuildId,
        ),
        (
            "source length",
            ed(|b| b[uo::SOURCE_LEN] ^= 1),
            DropReason::SourceLen,
        ),
        (
            "reserved 1",
            ed(|b| b[uo::RESERVED1] = 1),
            DropReason::Decode,
        ),
        (
            "section table",
            ed(|b| b[uo::SECTIONS] ^= 1),
            DropReason::Decode,
        ),
    ];
    for (name, edit, want) in &unit_fields {
        let inner = changed_unit_bytes(&unit, &id, edit);
        assert_eq!(read(&encode_entry(&key, &inner)), Some(*want), "{name}");
    }
    // The content hash itself, not made right again.
    let mut e = entry.clone();
    e[64 + uo::CONTENT_HASH] ^= 1;
    assert_eq!(read(&e), Some(DropReason::Decode));
    // Every byte of the envelope and the unit header (100%: each ends in a drop).
    let mut reasons = BTreeSet::new();
    for at in 0..64 + ep9_bytecode::HEADER_SIZE {
        let in_hash = (64 + uo::CONTENT_HASH..64 + uo::CONTENT_HASH + 32).contains(&at);
        if in_hash {
            continue;
        }
        for flip in [0x01u8, 0x80, 0xff] {
            let mut e = entry.clone();
            e[at] ^= flip;
            if at >= 64 {
                let h = ep9_bytecode::compute_content_hash(&e[64..]);
                e[64 + uo::CONTENT_HASH..64 + uo::CONTENT_HASH + 32].copy_from_slice(&h);
            }
            let got = read(&e);
            assert!(got.is_some(), "byte {at} ^ {flip:#x}");
            reasons.insert(got.unwrap().name());
        }
    }
    assert!(reasons.len() >= 10, "{reasons:?}");

    // The bytecode unit: each header byte (the content hash made right again).
    let host = test_host();
    let bytes = bytecode_unit(&unit, &text, &host).encode();
    let flags = co::SOURCE_FLAGS..co::SOURCE_FLAGS + 4;
    let mut outcomes = BTreeSet::new();
    for at in 0..ep9_unit::HEADER_SIZE {
        if (co::CONTENT_HASH..co::CONTENT_HASH + 32).contains(&at) {
            continue;
        }
        let mut b = bytes.clone();
        b[at] ^= 0x01;
        rehash(&mut b);
        let want = match check(&b, &host) {
            Outcome::LoadError => "load-error",
            Outcome::Source => "source",
            // The source flags must agree with the CompiledUnit's.
            _ if flags.contains(&at) => "load-error",
            Outcome::Load => "load",
            Outcome::Bytecode => "native-n/a",
        };
        assert_eq!(
            bunit::open(&b, &host).outcome_name(),
            want,
            "header byte {at}"
        );
        outcomes.insert(want);
    }
    assert_eq!(outcomes.len(), 4, "{outcomes:?}");
}

#[test]
fn inv_x4_verifier() {
    let cache = open("x4");
    let text = program(63, 100);
    let req = script(&text);
    let key = cache.key(&req);
    let unit = compile(&req).unwrap();
    let mut bad: CompiledUnit = (*unit).clone();
    bad.functions[0].bytecode.clear();
    assert!(ep9_bytecode::verify_ref(&bad).is_err());
    let path = cache.entry_path(&key);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        encode_entry(&key, &stored_unit_bytes(&bad, cache.build_id())),
    )
    .unwrap();
    assert!(matches!(
        cache.lookup(&key, &text),
        Lookup::Drop(DropReason::Verify)
    ));
    store_new(&cache, &req);
    assert_eq!(cache.stats().store, 1);
    let host = test_host();
    let bytes = bytecode_unit(&bad, &text, &host).encode();
    assert!(matches!(
        bunit::open(&bytes, &host),
        Opened::LoadError(OpenError::Verify(_))
    ));
}

#[test]
fn inv_x5_renamed_entry() {
    let cache = open("x5");
    let (a, b) = (program(64, 100), program(65, 100));
    let (ra, rb) = (script(&a), script(&b));
    let ua = store_new(&cache, &ra);
    let (ka, kb) = (cache.key(&ra), cache.key(&rb));
    let to = cache.entry_path(&kb);
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::copy(cache.entry_path(&ka), &to).unwrap();
    assert!(matches!(
        cache.lookup(&kb, &b),
        Lookup::Drop(DropReason::Key)
    ));
    assert!(!to.exists());
    assert_same_unit(&hit(&cache, &ra), &ua);
    store_new(&cache, &rb);
    assert_eq!(cache.stats().store, 2);
}

#[test]
fn inv_x6_cross_sections() {
    let cache = open("x6");
    let id = *cache.build_id();
    let a = program(66, 100);
    let b = a.replacen("return a *", "return b *", 1);
    assert_eq!(a.len(), b.len());
    let (ra, rb) = (script(&a), script(&b));
    let key = cache.key(&ra);
    let (ua, ub) = (compile(&ra).unwrap(), compile(&rb).unwrap());
    let read =
        |unit_bytes: Vec<u8>| read_entry(&encode_entry(&key, &unit_bytes), &key, &id, &a).err();
    // Check 3: the build id.
    assert_eq!(
        read(stored_unit_bytes(&ua, &[9; 16])),
        Some(DropReason::BuildId)
    );
    // Check 5: the flags (a sloppy unit under the strict key).
    let strict = Request::js(Kind::Script, true, &a).unwrap();
    let skey = cache.key(&strict);
    let e = encode_entry(&skey, &stored_unit_bytes(&ua, &id));
    assert_eq!(
        read_entry(&e, &skey, &id, &a).err(),
        Some(DropReason::Flags)
    );
    // Check 6: the source hash (the unit of b, of the same length).
    assert_eq!(
        read(stored_unit_bytes(&ub, &id)),
        Some(DropReason::SourceHash)
    );
    // Check 5: a second source copy inside the unit.
    let mut with_source: CompiledUnit = (*ua).clone();
    with_source.header.engine_build_id = id;
    assert_eq!(read(with_source.to_bytes()), Some(DropReason::SourceInside));
    // A good entry still hits; then the DROP row's store.
    let path = cache.entry_path(&key);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, encode_entry(&key, &stored_unit_bytes(&ub, &id))).unwrap();
    assert!(matches!(
        cache.lookup(&key, &a),
        Lookup::Drop(DropReason::SourceHash)
    ));
    store_new(&cache, &ra);
    assert_eq!(cache.stats().store, 1);

    // The bytecode unit (a1-adr-fill.md item 8): each disagreement is a load error.
    let host = test_host();
    let disagree = |t: common::TestUnit| match bunit::open(&t.encode(), &host) {
        Opened::LoadError(OpenError::Disagree(what)) => what,
        other => panic!("{other:?}"),
    };
    let mut t = bytecode_unit(&ua, &a, &host);
    t.sections[0].1 = stored_unit_bytes(&ua, b"another-build-id");
    assert_eq!(disagree(t), "build id");
    let mut t = bytecode_unit(&ua, &a, &host);
    t.header.source_flags |= unit_flags::STRICT;
    assert_eq!(disagree(t), "flags");
    let mut t = bytecode_unit(&ua, &a, &host);
    t.sections[1].1 = b.as_bytes().to_vec();
    assert_eq!(disagree(t), "source hash");
    let mut t = bytecode_unit(&ua, &a, &host);
    t.sections[1].1 = format!("{a} ").into_bytes();
    assert_eq!(disagree(t), "source length");
    let mut inner_b: CompiledUnit = (*ub).clone();
    inner_b.header.engine_build_id = host.engine_build_id;
    let mut t = bytecode_unit(&ua, &a, &host);
    t.sections[0].1 = inner_b.to_bytes();
    assert_eq!(disagree(t), "a second source copy");
}

/// 8 threads store and read one key: each read is a hit with an equal unit, or a miss.
#[test]
fn inv_x8_concurrent() {
    let cache = open("x8");
    let text = program(67, 2000);
    let req = script(&text);
    let unit = compile(&req).unwrap();
    std::thread::scope(|s| {
        for t in 0..8 {
            let (cache, req, unit, text) = (&cache, &req, &unit, &text);
            s.spawn(move || {
                let key = cache.key(req);
                for i in 0..40 {
                    if (i + t) % 3 == 0 {
                        assert_eq!(cache.store(&key, unit), Stored::Written);
                    } else {
                        match cache.lookup(&key, text) {
                            Lookup::Hit(u) => assert_same_unit(&u, unit),
                            Lookup::Miss => {}
                            Lookup::Drop(r) => panic!("a drop: {r}"),
                        }
                    }
                }
            });
        }
    });
    assert_same_unit(&hit(&cache, &req), &unit);
    let s = cache.stats();
    assert_eq!(s.drop(), 0);
    assert!(s.store >= 8 && !s.off, "{s}");
    let left: Vec<_> = fs::read_dir(cache.entry_path(&cache.key(&req)).parent().unwrap())
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(left.len(), 1, "no temp file is left");
}

/// The size guard: `unit_size_bound` is an upper bound of the stored bytes on the e2e
/// programs, and a unit above the limit is not stored and does not panic.
#[test]
fn inv_x9_size_guard() {
    let files: Vec<CorpusFile> = corpus_sample().into_iter().step_by(3).take(200).collect();
    let mut seen = 0;
    for (path, test262) in &files {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let module = is_module(path, *test262, &text);
        let req = Request::js(
            if module { Kind::Module } else { Kind::Script },
            false,
            &text,
        )
        .unwrap();
        let Some(unit) = compile(&req) else {
            continue;
        };
        let stored = stored_unit_bytes(&unit, &[0; 16]).len() as u64;
        let bound = unit_size_bound(&unit);
        assert!(bound >= stored, "{}: {bound} < {stored}", path.display());
        seen += 1;
    }
    assert!(seen >= 100, "{seen}");
    // A cache whose unit limit is under this unit.
    let root = fresh_dir("x9");
    let text = program(68, 500);
    let req = script(&text);
    let unit = compile(&req).unwrap();
    let mut c = config(&root);
    c.max_unit_len = unit_size_bound(&unit) - 1;
    let cache = open_with_id_text(c, &default_id_text()).unwrap();
    let key = cache.key(&req);
    assert_eq!(cache.store(&key, &unit), Stored::Skipped(Skip::Size));
    assert!(!cache.entry_path(&key).exists());
    assert_eq!(cache.stats().skips, vec![(Skip::Size, 1)]);
    // The default limit is the u32 limit of to_bytes.
    assert_eq!(
        Config::new(&root, Tree::Unknown).max_unit_len,
        u64::from(u32::MAX)
    );
}
