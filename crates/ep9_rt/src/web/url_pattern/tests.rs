//! Unit tests of `url_pattern.rs` (research 38 phase U6c): the regex provider over ep9's RegExp
//! engine, the slab, and the cases of ada's `tests/wpt_urlpattern_tests.cpp` (v4.1.1) that need
//! real match results (the open list of U6b: `crates/ep9_url` tests them with a provider that
//! runs no regex).
//!
//! - `ada_*`: multiple_capture_groups_correct_mapping, unmatched_optional_group_keeps_alignment,
//!   empty_input_capture_group_reported, the match parts of
//!   grouped_part_keeps_braces_without_prefix_option and
//!   grouped_part_keeps_braces_with_longer_prefix, file_protocol_matches_special_scheme and
//!   string_input_without_base_must_parse_alone (with the base too), on [`Engine`] as ada's run
//!   on its std regex provider; init_search_preserves_leading_question_mark of ada after v4.1.1.
//! - `steps_*`: the components with no RegExp (`pattern/steps.rs` of `ep9_url`) against the same
//!   patterns with one.
//! - `engine_*`: the flags (`vs`, `vis`), the null prototype, a refused regex, the nesting cap
//!   of a regexp group, and the error of the engine that passes out of a match (ada #1309: a
//!   throw of `Cx::regexp_exec`, and a termination in a long match).
//! - `make_*`: the arguments of a constructor that the fast copy of an array does not give.
//! - `slab_*`: the ids, and the entry of a collected instance freed by the registry.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ep9_url::pattern::{
    RegexProvider, UrlPattern, UrlPatternComponentResult, UrlPatternError, UrlPatternInit,
    UrlPatternInput, UrlPatternOptions, UrlPatternResult,
};
use ep9_vm::{Cx, JsObject, JsResult, Local, Throw};

use super::{Engine, Patterns, Stored};
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// Runs `f` with a cx of a new runtime (this thread's only one).
fn with_cx<T>(f: impl for<'s> FnOnce(&mut Cx<'s>) -> JsResult<T>) -> T {
    let opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate()
        .with_cx(f)
        .unwrap_or_else(|e| panic!("uncaught: {}", e.message))
}

/// Runs the eval code `code` on a runtime of a thread with a large stack; the output and the
/// runtime's answer of `after` (run after the program).
fn run_code<T: Send + 'static>(
    code: &str,
    before: impl FnOnce(&mut Runtime, Arc<Mutex<Vec<u8>>>) + Send + 'static,
    after: impl FnOnce(&mut Runtime) -> T + Send + 'static,
) -> (String, Option<(u8, T)>) {
    run_code_with(code, false, before, after)
}

/// [`run_code`], and with `gc_stress` the heap of `ep9rt --gc-stress` (a collection before
/// every allocation, the heap verifier after each one).
fn run_code_with<T: Send + 'static>(
    code: &str,
    gc_stress: bool,
    before: impl FnOnce(&mut Runtime, Arc<Mutex<Vec<u8>>>) + Send + 'static,
    after: impl FnOnce(&mut Runtime) -> T + Send + 'static,
) -> (String, Option<(u8, T)>) {
    let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let mut opts = RuntimeOptions {
        entry: Entry::Eval {
            code: code.to_string(),
            kind: EntryKind::Auto,
        },
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    };
    if gc_stress {
        opts.heap.gc_stress = 1;
        opts.heap.verify_after_gc = true;
    }
    let out = Arc::clone(&buf);
    let joined = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(opts).ok()?;
            before(&mut rt, out);
            let status = rt.run_main();
            Some((status, after(&mut rt)))
        })
        .ok()
        .and_then(|t| t.join().ok())
        .flatten();
    let text =
        String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner)).into_owned();
    (text, joined)
}

fn init(pairs: &[(&str, &str)]) -> UrlPatternInit {
    let mut i = UrlPatternInit::default();
    for &(k, v) in pairs {
        let v = Some(v.as_bytes().to_vec());
        match k {
            "protocol" => i.protocol = v,
            "username" => i.username = v,
            "password" => i.password = v,
            "hostname" => i.hostname = v,
            "port" => i.port = v,
            "pathname" => i.pathname = v,
            "search" => i.search = v,
            "hash" => i.hash = v,
            "baseURL" => i.base_url = v,
            _ => panic!("no init key {k}"),
        }
    }
    i
}

/// A pattern made with the engine (the slab form: `UrlPattern<Stored>`) and its RegExp list.
struct Made<'s> {
    p: UrlPattern<Stored>,
    list: Option<Local<'s, JsObject>>,
}

impl<'s> Made<'s> {
    fn new(
        cx: &mut Cx<'s>,
        input: UrlPatternInput<'_>,
        base: Option<&[u8]>,
        options: Option<&UrlPatternOptions>,
    ) -> Option<Self> {
        let mut engine = Engine::new(cx);
        match UrlPattern::new(&mut engine, input, base, options) {
            Ok(p) => Some(Made {
                p: p.with_provider(),
                list: engine.list,
            }),
            Err(UrlPatternError::Type) => None,
            Err(UrlPatternError::Regex(_)) => panic!("the engine threw"),
        }
    }

    fn from_init(cx: &mut Cx<'s>, pairs: &[(&str, &str)]) -> Self {
        let i = init(pairs);
        Self::new(cx, UrlPatternInput::Init(&i), None, None).expect("the pattern compiles")
    }

    fn from_string(cx: &mut Cx<'s>, s: &str) -> Self {
        Self::new(cx, UrlPatternInput::String(s.as_bytes()), None, None)
            .expect("the pattern compiles")
    }

    fn exec(
        &self,
        cx: &mut Cx<'s>,
        input: UrlPatternInput<'_>,
        base: Option<&[u8]>,
    ) -> Option<UrlPatternResult> {
        let mut engine = Engine::of(cx, self.list);
        match self.p.exec(&mut engine, input, base) {
            Ok(r) => r,
            Err(_) => panic!("exec failed"),
        }
    }

    fn test(&self, cx: &mut Cx<'s>, input: UrlPatternInput<'_>, base: Option<&[u8]>) -> bool {
        let mut engine = Engine::of(cx, self.list);
        match self.p.test(&mut engine, input, base) {
            Ok(r) => r,
            Err(_) => panic!("test failed"),
        }
    }

    fn test_str(&self, cx: &mut Cx<'s>, url: &str) -> bool {
        self.test(cx, UrlPatternInput::String(url.as_bytes()), None)
    }
}

/// The value of group `name`: `Some(None)` for a group that took no part.
fn group<'a>(c: &'a UrlPatternComponentResult, name: &str) -> Option<Option<&'a [u8]>> {
    c.groups
        .iter()
        .find(|(k, _)| k == name.as_bytes())
        .map(|(_, v)| v.as_deref())
}

// ---- ada's tests (wpt_urlpattern_tests.cpp, v4.1.1) ----------------------------------------

/// ada `multiple_capture_groups_correct_mapping` (`:101-161`).
#[test]
fn ada_multiple_capture_groups_correct_mapping() {
    with_cx(|cx| {
        for (pattern, input, want) in [
            ("/:a/:b", "/foo/bar", &[("a", "foo"), ("b", "bar")][..]),
            (
                "/:a([a-z]+)/:b",
                "/hello/world",
                &[("a", "hello"), ("b", "world")],
            ),
            ("/:a/:b/:c", "/x/y/z", &[("a", "x"), ("b", "y"), ("c", "z")]),
        ] {
            let m = Made::from_init(cx, &[("pathname", pattern)]);
            let i = init(&[("pathname", input)]);
            let r = m
                .exec(cx, UrlPatternInput::Init(&i), None)
                .expect("a match");
            assert_eq!(r.pathname.groups.len(), want.len(), "{pattern}");
            for &(name, value) in want {
                assert_eq!(group(&r.pathname, name), Some(Some(value.as_bytes())));
            }
        }
        Ok(())
    });
}

/// ada `unmatched_optional_group_keeps_alignment` (`:168-186`).
#[test]
fn ada_unmatched_optional_group_keeps_alignment() {
    with_cx(|cx| {
        let m = Made::from_init(cx, &[("pathname", "(a)?(b)")]);
        let i = init(&[("pathname", "b")]);
        let r = m
            .exec(cx, UrlPatternInput::Init(&i), None)
            .expect("a match");
        assert_eq!(r.pathname.groups.len(), 2);
        assert_eq!(group(&r.pathname, "0"), Some(None));
        assert_eq!(group(&r.pathname, "1"), Some(Some(&b"b"[..])));
        Ok(())
    });
}

/// ada `empty_input_capture_group_reported` (`:191-225`).
#[test]
fn ada_empty_input_capture_group_reported() {
    with_cx(|cx| {
        let empty = init(&[("search", "")]);
        let m = Made::from_init(cx, &[("search", "(x*)")]);
        let r = m
            .exec(cx, UrlPatternInput::Init(&empty), None)
            .expect("a match");
        assert_eq!(r.search.groups.len(), 1);
        assert_eq!(group(&r.search, "0"), Some(Some(&b""[..])));
        let m = Made::from_init(cx, &[("search", ":a?")]);
        let r = m
            .exec(cx, UrlPatternInput::Init(&empty), None)
            .expect("a match");
        assert_eq!(r.search.groups.len(), 1);
        assert_eq!(group(&r.search, "a"), Some(None));
        Ok(())
    });
}

/// ada `grouped_part_keeps_braces_without_prefix_option` (`:666-710`): the match part (the
/// pattern strings and their round trip are a unit test of `ep9_url`).
#[test]
fn ada_grouped_part_keeps_braces_without_prefix_option() {
    with_cx(|cx| {
        let m = Made::from_init(cx, &[("hostname", "{-:e}?.example.com")]);
        assert_eq!(m.p.get_hostname(), b"{-:e}?.example.com");
        assert!(!m.test_str(cx, "https://-.example.com/"));
        assert!(m.test_str(cx, "https://.example.com/"));
        Ok(())
    });
}

/// ada `grouped_part_keeps_braces_with_longer_prefix` (`:712-752`), whole: the 6 cases and
/// the pattern made from each pathname string (K7 #1329: node v24.22.1, with ada 4.0.0, drops
/// the braces).
#[test]
fn ada_grouped_part_keeps_braces_with_longer_prefix() {
    with_cx(|cx| {
        for (pattern, url, matches) in [
            ("{/9*}", "https://example.com/9x", true),
            ("/a{/9*}?", "https://example.com/a", true),
            ("/a{/9*}?", "https://example.com/a/9x", true),
            ("/a{/ab:id}?", "https://example.com/a", true),
            ("/a{/ab:id}?", "https://example.com/a/ab", false),
            ("/a{/ab:id}?", "https://example.com/a/abc", true),
        ] {
            let m = Made::from_init(cx, &[("pathname", pattern)]);
            assert_eq!(m.p.get_pathname(), pattern.as_bytes());
            assert_eq!(m.test_str(cx, url), matches, "{pattern} {url}");
            let round = String::from_utf8(m.p.get_pathname().to_vec()).unwrap();
            let again = Made::from_init(cx, &[("pathname", &round)]);
            assert_eq!(again.p.get_pathname(), m.p.get_pathname());
            assert_eq!(again.test_str(cx, url), matches, "{pattern} {url} (again)");
        }
        Ok(())
    });
}

/// ada `file_protocol_matches_special_scheme` (`:814-834`), whole.
#[test]
fn ada_file_protocol_matches_special_scheme() {
    with_cx(|cx| {
        for input in ["file://host/:x", "{file}://host/:x"] {
            let m = Made::from_string(cx, input);
            assert!(m.test_str(cx, "file://host/a"), "{input}");
            assert!(!m.test_str(cx, "file://host/a/b"), "{input}");
        }
        let m = Made::from_string(cx, "file://host?q");
        assert_eq!(m.p.get_pathname(), b"/");
        Ok(())
    });
}

/// ada `string_input_without_base_must_parse_alone` (`:1716-1756`), whole (K7 #1312: node
/// v24.22.1 matches the inputs with no base). `user` for ada's plural: the repo text avoids the
/// form of a local home path (as the U6a goldens).
#[test]
fn ada_string_input_without_base_must_parse_alone() {
    with_cx(|cx| {
        for (pathname, input) in [("/user/:id", "/user/1"), ("/admin/*", "/admin/x")] {
            let m = Made::from_init(cx, &[("pathname", pathname)]);
            let s = UrlPatternInput::String(input.as_bytes());
            assert!(!m.test(cx, s, None), "{input}");
            assert!(m.exec(cx, s, None).is_none(), "{input}");
        }
        let star = Made::from_string(cx, "*://*");
        let s = UrlPatternInput::String(b"not a url");
        assert!(!star.test(cx, s, None));
        assert!(star.exec(cx, s, None).is_none());
        let m = Made::from_init(cx, &[("pathname", "/user/:id")]);
        let base: &[u8] = b"https://example.com";
        let s = UrlPatternInput::String(b"/user/1");
        assert!(m.test(cx, s, Some(base)));
        let r = m.exec(cx, s, Some(base)).expect("a match with the base");
        assert_eq!(group(&r.pathname, "id"), Some(Some(&b"1"[..])));
        Ok(())
    });
}

/// ada `init_search_preserves_leading_question_mark` (after v4.1.1, #1376; the K7 line of
/// `crates/ep9_url/PORT.md`), whole: one `?` is cut from the search of an init.
#[test]
fn ada_init_search_preserves_leading_question_mark() {
    with_cx(|cx| {
        let m = Made::from_init(cx, &[("search", "\\?")]);
        for input in [
            init(&[("search", "??")]),
            init(&[("baseURL", "https://example.com/path??")]),
        ] {
            let input = UrlPatternInput::Init(&input);
            let r = m.exec(cx, input, None).expect("a match");
            assert_eq!(r.search.input, b"?");
            assert!(m.test(cx, input, None));
        }
        Ok(())
    });
}

// ---- the steps against the engine --------------------------------------------------------------

/// The engine with ada's form of a pattern: a RegExp for each component that is not empty, one
/// fixed text or one `*`.
struct RegExpOnly<'a, 's>(Engine<'a, 's>);

impl RegexProvider for RegExpOnly<'_, '_> {
    type Regex = u32;
    type Error = Throw;
    const STEPS: bool = false;

    fn create(&mut self, pattern: &str, ignore_case: bool) -> Result<Option<u32>, Throw> {
        self.0.create(pattern, ignore_case)
    }

    fn search(&mut self, input: &str, re: &u32) -> Result<Option<Vec<Option<String>>>, Throw> {
        self.0.search(input, re)
    }

    fn is_match(&mut self, input: &str, re: &u32) -> Result<bool, Throw> {
        self.0.is_match(input, re)
    }
}

/// A small generator of numbers (the same ones in each run).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn one<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

/// A random pattern of a pathname, hostname or search, near the ones that have steps.
fn random_pattern(r: &mut Numbers, key: &str) -> String {
    let texts: &[&str] = match key {
        "pathname" => &[
            "/", "/", "/a", "/b", "/users", "/A", "/é", "/%2f", ".json", "-", "x", "//", "/.",
        ],
        "hostname" => &["a", "example", ".com", ".", "b", "-", "é"],
        _ => &["a", "=", "&", "q=", "A", "é", "%20", "'", "/"],
    };
    let mut out = String::new();
    let n = 1 + r.below(4);
    for i in 0..n {
        let end = if i + 1 == n {
            r.one(&["", "", "?", "*", "+"])
        } else {
            r.one(&["", "", "", "", "", "", "", "?"])
        };
        let text = r.one(texts);
        match r.below(8) {
            0..=2 => out.push_str(text),
            3 | 4 => {
                let slash = if key == "pathname" { "/" } else { "" };
                out.push_str(&format!("{slash}:n{i}{end}"));
            }
            5 => out.push_str(&format!("{{{text}:n{i}}}{end}")),
            6 => out.push_str(&format!("{{{text}*}}{end}")),
            _ => out.push_str(&format!("{{{text}}}{end}")),
        }
    }
    out
}

/// A random value for a pattern: the texts of the pattern with values for its groups, or random
/// text; sometimes in other case.
fn random_value(r: &mut Numbers, pattern: &str) -> String {
    const VALUES: &[&str] = &[
        "1",
        "42",
        "é",
        "%2f",
        "%2F",
        "a.b",
        "",
        "x/y",
        "//",
        "/",
        "€",
        "a b",
        "A",
        ".json",
        ".",
        "\u{1F600}",
    ];
    let mut out = String::new();
    if r.below(5) == 0 {
        for _ in 0..r.below(6) {
            out.push_str(r.one(&[
                "/", "a", "/b", ".com", "=", "/users", "-", "é", "?", "example.",
            ]));
        }
        return out;
    }
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ':' => {
                while chars.next_if(|c| c.is_alphanumeric()).is_some() {}
                out.push_str(r.one(VALUES));
            }
            '*' => out.push_str(r.one(VALUES)),
            '{' | '}' | '?' | '+' => {}
            c => out.push(c),
        }
    }
    match r.below(10) {
        0 => out.push('/'),
        1 => out = out.to_uppercase(),
        2 => out = out.replace("/a", ""),
        _ => {}
    }
    out
}

/// Lever PU3: `test` and `exec` with steps give what they give with a RegExp for each component
/// (ep9's engine), on random pairs of a pattern and an input: the answer, the inputs, the groups,
/// their order and the ones that are undefined. 24,000 pairs in a debug build, 160,000 in a
/// release build.
#[test]
fn steps_give_what_the_regexp_engine_gives() {
    let pairs = if cfg!(debug_assertions) {
        24_000
    } else {
        160_000
    };
    with_cx(|cx| {
        let mut r = Numbers(0x2545_F491_4F6C_DD1D);
        let (mut seen, mut matched, mut undefined, mut without) = (0, 0, 0, 0);
        while seen < pairs {
            let key = r.one(&["pathname", "pathname", "pathname", "hostname", "search"]);
            let text = random_pattern(&mut r, key);
            let mut fields = vec![(key, text.as_str())];
            if r.below(4) == 0 {
                fields.push((
                    "protocol",
                    r.one(&["http{s}?", "https", ":p", "data", "h*"]),
                ));
            }
            let options = UrlPatternOptions {
                ignore_case: r.below(3) == 0,
            };
            let pattern = init(&fields);
            let pattern = UrlPatternInput::Init(&pattern);
            let steps = Made::new(cx, pattern, None, Some(&options));
            let mut engine = RegExpOnly(Engine::new(&mut *cx));
            let regexp = match UrlPattern::new(&mut engine, pattern, None, Some(&options)) {
                Ok(p) => Some((p.with_provider::<Stored>(), engine.0.list)),
                Err(UrlPatternError::Type) => None,
                Err(UrlPatternError::Regex(t)) => return Err(t),
            };
            let (Some(steps), Some((regexp, list))) = (&steps, &regexp) else {
                assert_eq!(steps.is_some(), regexp.is_some(), "{fields:?}");
                continue;
            };
            assert_eq!(steps.p.get_pathname(), regexp.get_pathname());
            assert_eq!(steps.p.get_hostname(), regexp.get_hostname());
            assert_eq!(steps.p.get_search(), regexp.get_search());
            assert_eq!(steps.p.has_regexp_groups(), regexp.has_regexp_groups());
            // The pairs of a pattern with no RegExp count.
            if steps.list.is_some() || list.is_none() {
                continue;
            }
            without += 1;
            for _ in 0..8 {
                let value = random_value(&mut r, &text);
                let protocol = r.one(&["https", "http", "data", "h"]);
                let as_init = init(&[(key, value.as_str()), ("protocol", protocol)]);
                let as_url = match key {
                    "pathname" => format!("{protocol}://example.com{value}"),
                    "hostname" => format!("{protocol}://{value}/p"),
                    _ => format!("{protocol}://example.com/p?{value}"),
                };
                let input = if r.below(2) == 0 {
                    UrlPatternInput::Init(&as_init)
                } else {
                    UrlPatternInput::String(as_url.as_bytes())
                };
                let mut engine = RegExpOnly(Engine::of(&mut *cx, *list));
                let want_test = match regexp.test(&mut engine, input, None) {
                    Ok(answer) => answer,
                    Err(_) => panic!("{fields:?} on {input:?}: test failed"),
                };
                let want_exec = match regexp.exec(&mut engine, input, None) {
                    Ok(result) => result,
                    Err(_) => panic!("{fields:?} on {input:?}: exec failed"),
                };
                assert_eq!(
                    steps.test(cx, input, None),
                    want_test,
                    "{fields:?} on {input:?}"
                );
                let got = steps.exec(cx, input, None);
                assert_eq!(got, want_exec, "{fields:?} on {input:?}");
                assert_eq!(got.is_some(), want_test, "{fields:?} on {input:?}");
                seen += 1;
                if let Some(result) = got {
                    matched += 1;
                    let groups = [&result.pathname, &result.hostname, &result.search];
                    undefined += groups
                        .iter()
                        .flat_map(|c| &c.groups)
                        .filter(|(_, v)| v.is_none())
                        .count();
                }
            }
        }
        // Many answers of each kind, on many patterns.
        assert!(matched > seen / 5 && matched < seen, "{matched} of {seen}");
        assert!(undefined > seen / 200, "{undefined} undefined groups");
        assert!(without > seen / 10, "{without} patterns");
        println!("{seen} pairs, {matched} match, {undefined} undefined groups, {without} patterns");
        Ok(())
    });
}

// ---- the engine ------------------------------------------------------------------------------

/// Decision 3: the flags `vs`, or `vis` with `ignoreCase`; a null prototype. A regex that the
/// engine refuses is `None` with no pending exception.
#[test]
fn engine_flags_prototype_and_a_refused_regex() {
    with_cx(|cx| {
        let mut engine = Engine::new(&mut *cx);
        assert_eq!(engine.create("^a$", false).ok(), Some(Some(1)));
        assert_eq!(engine.create("^A$", true).ok(), Some(Some(2)));
        assert_eq!(engine.create("[z-a]", false).ok(), Some(None));
        assert_eq!(engine.create("\\p{Foo}", false).ok(), Some(None));
        // `v` mode: a class with a reserved double punctuator is a syntax error there.
        assert_eq!(engine.create("[a&&&b]", false).ok(), Some(None));
        assert_eq!(engine.create("^.$", false).ok(), Some(Some(3)));
        assert_eq!(
            engine.search("\n", &3).ok(),
            Some(Some(vec![])),
            "s: . matches \\n"
        );
        assert_eq!(engine.is_match("a", &2).ok(), Some(true), "i");
        assert_eq!(engine.is_match("a", &1).ok(), Some(true));
        assert_eq!(engine.is_match("A", &1).ok(), Some(false));
        let list = engine.list.expect("the list of the RegExp objects");
        // Index 0 is the place of the slab id.
        assert!(cx.get_index(list, 0)?.is_undefined());
        let check = cx.evaluate_script(
            "globalThis.__flags = (a) => a.slice(1).map((r) => Object.getPrototypeOf(r) === null && \
             ['global', 'ignoreCase', 'multiline', 'dotAll', 'unicode', 'unicodeSets', 'sticky'] \
             .filter((k) => Object.getOwnPropertyDescriptor(RegExp.prototype, k).get.call(r)) \
             .join(' ')).join();",
            "flags",
        );
        check?;
        let g = cx.global();
        let f = cx.get(g, "__flags")?;
        let r = cx.call(f, Local::undefined(), &[list.into()])?;
        assert_eq!(
            cx.to_rust_string(r)?,
            "dotAll unicodeSets,ignoreCase dotAll unicodeSets,dotAll unicodeSets"
        );
        Ok(())
    });
}

/// The captures are spans of UTF-16 code units: a non-ASCII input gives its text (ada's
/// canonicalized inputs are ASCII, so only the provider meets one).
#[test]
fn engine_captures_of_a_non_ascii_input() {
    with_cx(|cx| {
        let mut engine = Engine::new(&mut *cx);
        assert_eq!(engine.create("^(.)(.)(x)?(.)$", false).ok(), Some(Some(1)));
        let got = engine.search("é𝒳z", &1).ok().flatten();
        let want = [Some("é"), Some("𝒳"), None, Some("z")];
        assert_eq!(
            got,
            Some(want.iter().map(|g| g.map(str::to_owned)).collect())
        );
        assert_eq!(engine.search("ab", &1).ok(), Some(None));
        // The same pattern made through ep9_url: its pathname is percent-encoded first.
        let m = Made::from_init(cx, &[("pathname", "/:a/(.*)")]);
        let i = init(&[("pathname", "/é𝒳/z€")]);
        let r = m
            .exec(cx, UrlPatternInput::Init(&i), None)
            .expect("a match");
        assert_eq!(
            group(&r.pathname, "a"),
            Some(Some(&b"%C3%A9%F0%9D%92%B3"[..]))
        );
        assert_eq!(group(&r.pathname, "0"), Some(Some(&b"z%E2%82%AC"[..])));
        Ok(())
    });
}

/// ada #1309 (the K7 line of `crates/ep9_url/PORT.md`): a throw of the engine in a match passes
/// out of test and exec as it is. Here `Cx::regexp_exec` throws its TypeError (the handle names
/// an object that is not a RegExp).
#[test]
fn engine_a_throw_of_the_engine_passes_out() {
    with_cx(|cx| {
        let m = Made::from_init(cx, &[("pathname", "/foo/(bar)")]);
        let not_regexp = cx.new_object();
        let list = m.list.expect("the list of the RegExp objects");
        cx.create_data_property_index_or_throw(list, 1, not_regexp)?;
        let i = init(&[("pathname", "/foo/bar")]);
        for exec in [false, true] {
            let mut engine = Engine::of(&mut *cx, m.list);
            let t = if exec {
                m.p.exec(&mut engine, UrlPatternInput::Init(&i), None).err()
            } else {
                m.p.test(&mut engine, UrlPatternInput::Init(&i), None).err()
            };
            let Some(UrlPatternError::Regex(t)) = t else {
                panic!("no throw of the engine");
            };
            let e = cx.catch_exception(t)?;
            let s = cx.to_rust_string(e)?;
            assert!(s.starts_with("TypeError:"), "{s}");
        }
        Ok(())
    });
}

/// ada #1309 with ep9's engine running: a termination in a long match ends the script; the
/// match gives no answer and no catch runs. (The probe of the K7 line, which RX0 runs with no
/// backtrack limit: the next test.)
#[test]
fn engine_a_termination_in_a_match_passes_out() {
    let code = "const p = new URLPattern({ pathname: '/(a*a*a*a*a*a*a*a*c)' });\n\
        print('made');\n\
        try { print('answer', p.test({ pathname: '/' + 'a'.repeat(64) })); }\n\
        catch (e) { print('caught', e); }\n\
        print('after');\n";
    let (out, joined) = run_code(
        code,
        |rt, out| {
            let handle = rt.isolate().terminate_handle();
            std::thread::spawn(move || {
                // Wait for 'made' (the match starts right after it), then stop the match.
                for _ in 0..3000 {
                    let seen = out
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .starts_with(b"made");
                    if seen {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                std::thread::sleep(Duration::from_millis(100));
                handle.terminate();
            });
        },
        |_| (),
    );
    assert!(joined.is_some(), "{out}");
    // No answer, no catch, no 'after': the run ends with the report of the termination.
    assert_eq!(out, "made\nUncaught execution terminated\n");
}

/// The probe of the K7 line #1309 (`crates/ep9_url/PORT.md`): `{pathname: "/((?:a|ab)*)"}`,
/// test and exec on `/` + 10,000,000 `a` + `X`. node v24.22.1 throws a RangeError ("Maximum
/// call stack size exceeded", V8's backtrack stack). The answer is the RegExp backend's:
/// - RX1 (`ep9_vm` with `rx1` and without `rx0`: `build_info` lists `rx1`) has V8's backtrack
///   stack cap (`ep9_rx1::interpreter::MAX_ENTRIES`), so test and exec throw node's RangeError;
/// - RX0 (without `rx1`, or with `rx0`) has no backtrack limit (the table of
///   `crates/ep9_regexp/src/lib.rs`: it never answers BudgetExceeded), so the match ends with
///   no match: false and null, and no throw passes out.
///
/// The time guard: RX0 has no time limit here, so a watcher thread ends the run with a
/// termination after `LIMIT`, and the test fails. RX0 took 15.19 s in a debug build on
/// ep9-arm64.
#[test]
fn engine_the_k7_probe_of_1309_gives_the_answer_of_the_backend() {
    const LIMIT: Duration = Duration::from_secs(120);
    let code = "const p = new URLPattern({ pathname: '/((?:a|ab)*)' });\n\
        const input = { pathname: '/' + 'a'.repeat(10000000) + 'X' };\n\
        for (const m of ['test', 'exec']) {\n\
          try { print(m, p[m](input)); } catch (e) { print(m, e.name, e.message); }\n\
        }\n";
    let (done, wait) = mpsc::channel::<()>();
    let fired = Arc::new(AtomicBool::new(false));
    let fired_in_watcher = Arc::clone(&fired);
    let (out, joined) = run_code(
        code,
        move |rt, _| {
            let handle = rt.isolate().terminate_handle();
            std::thread::spawn(move || {
                // `done` drops when the run ends (or the runtime does): no termination then.
                if wait.recv_timeout(LIMIT) == Err(RecvTimeoutError::Timeout) {
                    fired_in_watcher.store(true, Ordering::SeqCst);
                    handle.terminate();
                }
            });
        },
        move |_| drop(done),
    );
    assert!(
        !fired.load(Ordering::SeqCst),
        "the K7 probe ran past {LIMIT:?}: {out}"
    );
    assert_eq!(joined.map(|(s, ())| s), Some(0), "{out}");
    let want = if ep9_vm::build_info().features.contains(&"rx1") {
        "test RangeError Maximum call stack size exceeded\n\
         exec RangeError Maximum call stack size exceeded\n"
    } else {
        "test false\nexec null\n"
    };
    assert_eq!(out, want);
}

/// The nesting cap of a regexp group (`crates/ep9_rt/README.md`, "Differences from node"): the
/// deepest `(` + n x `(?:` + `a` + n x `)` + `)` that `search` and `pathname` take; one level
/// more is `ERR_INVALID_URL_PATTERN`. The cap is the RegExp backend's (RX1 takes 256 nested
/// groups, `ep9_rx1::MAX_NESTING`; RX0 255), less the levels of the source that ada makes (one
/// more in `pathname`, for its `/` prefix). node takes far deeper. The loop has 31 steps at most.
#[test]
fn engine_the_deepest_regexp_group_is_the_cap_of_the_backend() {
    let code = "const deepest = (key) => {\n\
          let ok = 0;\n\
          for (let n = 240; n <= 270; n++) {\n\
            const open = key === 'pathname' ? '/(' : '(';\n\
            const v = open + '(?:'.repeat(n) + 'a' + ')'.repeat(n) + ')';\n\
            try { new URLPattern({ [key]: v }); ok = n; }\n\
            catch (e) { print(key, e.code); break; }\n\
          }\n\
          return ok;\n\
        };\n\
        print(deepest('search'), deepest('pathname'));\n";
    let (out, joined) = run_code(code, |_, _| (), |_| ());
    assert_eq!(joined.map(|(s, ())| s), Some(0), "{out}");
    let deepest = if ep9_vm::build_info().features.contains(&"rx1") {
        "255 254"
    } else {
        "254 253"
    };
    let want =
        format!("search ERR_INVALID_URL_PATTERN\npathname ERR_INVALID_URL_PATTERN\n{deepest}\n");
    assert_eq!(out, want);
}

/// Decision 3: the RegExp objects have a null prototype, so a patch of `RegExp.prototype`
/// takes no part (node's V8 `RegExp::Exec` calls the `exec` property: the same program throws
/// "patched" there).
#[test]
fn engine_a_patch_of_regexp_prototype_takes_no_part() {
    let code = "RegExp.prototype.exec = () => { throw new Error('patched'); };\n\
        Object.defineProperty(RegExp.prototype, 'flags', { get() { throw new Error('flags'); } });\n\
        const p = new URLPattern({ pathname: '/(\\\\d+)/:x' }, { ignoreCase: true });\n\
        print(p.test({ pathname: '/12/a' }), p.exec({ pathname: '/1/B' }).pathname.groups.x);\n";
    let (out, joined) = run_code(code, |_, _| (), |_| ());
    assert_eq!(joined.map(|(s, ())| s), Some(0), "{out}");
    assert_eq!(out, "true B\n");
}

// ---- the arguments of the constructor ----------------------------------------------------------

/// `n.make` reads each argument that `Cx::dense_items` does not copy: it copies none of an array of
/// doubles, and none at all with the human fast paths off.
#[test]
fn make_reads_the_arguments_that_the_copy_leaves_out() {
    let code = "const t = (...a) => {\n\
          try { const p = new URLPattern(...a); return p.hostname + p.pathname; } catch (e) { return e.code; }\n\
        };\n\
        print(t(), t('/x', 'https://a/'), t({ pathname: '/y' }, {}), t('/z', 'https://a/', {}, 4));\n\
        print(t(1.5), t(1, 2.5), t(1.5, 2.5, 3.5), t({}, 0.5), t('https://a/', undefined, 0.5));\n";
    let want = format!(
        "** a/x */y a/z\n{}\n",
        ["ERR_INVALID_ARG_TYPE"; 5].join(" ")
    );
    for on in [true, false] {
        let set = move |rt: &mut Runtime, on: bool| {
            let done = rt.isolate().with_cx(|cx| {
                cx.set_human_fast_paths(on);
                Ok(())
            });
            assert!(done.is_ok());
        };
        let (out, joined) = run_code(code, move |rt, _| set(rt, on), move |rt| set(rt, true));
        assert_eq!(joined.map(|(s, ())| s), Some(0), "{on}: {out}");
        assert_eq!(out, want, "{on}");
    }
}

// ---- the slab --------------------------------------------------------------------------------

#[test]
fn slab_ids_are_reused_after_a_free() {
    with_cx(|cx| {
        let mut s = Patterns::default();
        let a = Made::from_init(cx, &[("pathname", "/a")]).p;
        let b = Made::from_init(cx, &[("pathname", "/b")]).p;
        let c = Made::from_init(cx, &[("pathname", "/c")]).p;
        assert_eq!((s.add(a), s.add(b)), (Some(0), Some(1)));
        s.remove(0);
        s.remove(0);
        assert_eq!(s.live(), 1);
        assert!(s.get(0).is_none());
        assert_eq!(s.add(c), Some(0));
        assert_eq!(s.get(0).map(|p| p.get_pathname()), Some(&b"/c"[..]));
        assert!(s.get(7).is_none());
        s.remove(7);
        assert_eq!(s.live(), 2);
        Ok(())
    });
}

/// Decision 4: the registry frees the slab entry of a collected instance. The count is checked
/// in release builds only: a debug build keeps objects that its larger native frames still
/// name (the conservative scan; the test of `node/vm.rs` has the same rule).
#[test]
fn slab_entries_of_collected_instances_are_freed() {
    let code = "let kept = new URLPattern({ pathname: '/kept/:id' });\n\
        (function () { for (let i = 0; i < 200; i++) new URLPattern({ pathname: '/p' + i + '/:x' }); })();\n\
        setTimeout(() => { gc(); setTimeout(() => { gc(); setTimeout(() => {\n\
          print(kept.test({ pathname: '/kept/1' }), kept.exec({ pathname: '/kept/2' }).pathname.groups.id);\n\
        }, 1); }, 1); }, 1);\n";
    let (out, joined) = run_code(code, |_, _| (), |rt| rt.shared().patterns.borrow().live());
    let Some((status, live)) = joined else {
        panic!("no run: {out}");
    };
    assert_eq!((status, out.as_str()), (0, "true 2\n"));
    assert!(live >= 1, "the kept pattern");
    if !cfg!(debug_assertions) {
        assert!(live < 20, "{live} of 201 entries live");
    }
}

/// Review round 1 (C-F1): a constructor that throws after `n.make` returned (a RangeError at the
/// stack edge, in `State` or in the register call) frees the slab entry that it made. The
/// program keeps every instance that it made, so no GC frees an entry, and the slab must hold
/// exactly those (as built, each descent left one entry that no registry cell named, never
/// freed). The second number proves that a throw came after `n.make`: the init getter ran, and
/// no later step of `n.make` throws a RangeError (a refused regex is `ERR_INVALID_URL_PATTERN`).
#[test]
fn slab_a_throw_after_make_frees_the_entry() {
    let code = "'use strict';\n\
        let ran = false, budget = 0, n = 0, m = 0;\n\
        const kept = [], errs = [];\n\
        const init = { get pathname() { ran = true; return '/a/:x'; } };\n\
        function attempt() {\n\
          ran = false;\n\
          try { const p = new URLPattern(init); kept[n++] = p; } catch (e) { if (ran) errs[m++] = e; }\n\
        }\n\
        function down() { try { down(); } catch (e) {} if (budget > 0) { budget--; attempt(); } }\n\
        for (let i = 0; i < 4; i++) { budget = 16; down(); }\n\
        print(n, errs.filter((e) => e instanceof RangeError).length);\n";
    let (out, joined) = run_code(code, |_, _| (), |rt| rt.shared().patterns.borrow().live());
    let Some((status, live)) = joined else {
        panic!("no run: {out}");
    };
    assert_eq!(status, 0, "{out}");
    let mut words = out.split_whitespace().map(str::parse::<usize>);
    let (Some(Ok(kept)), Some(Ok(late))) = (words.next(), words.next()) else {
        panic!("output: {out}");
    };
    assert!(kept > 0 && late > 0, "no throw after n.make: {out}");
    assert_eq!(
        live,
        kept,
        "{} slab entries with no instance",
        live.saturating_sub(kept)
    );
}

/// Review round 1 (R2-3b): the registry lives as long as the runtime. Held by the class closure
/// only, it died together with the last instances once user code had dropped every holder of
/// the class (the global and the 2 entries of the record `K.mods["ep9:url"]`; `node:url` is not
/// loaded), and a dead registry runs no callback: every entry stayed. The global is set to
/// undefined before its delete: a delete alone of a global property still keeps its old value
/// alive in this engine (seen here: the registry then lived on). The `n` instances must die in
/// the GC that finds the class dead:
///
/// - plain: they are dropped at once, and no GC runs before the class goes;
/// - gc-stress (a GC before every allocation): an array keeps them until the class goes. A
///   debug build keeps that array (the objects that its larger native frames still name: the
///   conservative scan, the rule of `slab_entries_of_collected_instances_are_freed`), so the
///   count is checked in release builds only there.
///
/// As built, the release build fails both (all entries live); a debug build can keep the class
/// itself through the same scan, so the plain case passes there either way.
fn entries_freed_with_no_holder_of_the_class(n: usize, gc_stress: bool) {
    let make = if gc_stress {
        format!(
            "let all = [];\n\
            for (let i = 0; i < {n}; i++) all[i] = new P({{ pathname: '/p' + i + '/:x' }});\n\
            all = undefined;\n"
        )
    } else {
        format!("for (let i = 0; i < {n}; i++) new P({{ pathname: '/p' + i + '/:x' }});\n")
    };
    let code = format!(
        "'use strict';\n\
        const K = globalThis[Symbol.for('ep9.rt')];\n\
        const rec = K.mods['ep9:url'];\n\
        let P = URLPattern;\n\
        globalThis.URLPattern = undefined;\n\
        print(delete globalThis.URLPattern, delete rec.URLPattern, delete rec.isURLPattern, 'node:url' in K.mods);\n\
        {make}\
        P = undefined;\n\
        setTimeout(() => {{ gc(); setTimeout(() => {{ gc(); setTimeout(() => print('done'), 1); }}, 1); }}, 1);\n"
    );
    let (out, joined) = run_code_with(
        &code,
        gc_stress,
        |_, _| (),
        |rt| rt.shared().patterns.borrow().live(),
    );
    let Some((status, live)) = joined else {
        panic!("no run: {out}");
    };
    assert_eq!((status, out.as_str()), (0, "true true true false\ndone\n"));
    if !gc_stress || !cfg!(debug_assertions) {
        assert!(live * 10 <= n, "{live} of {n} entries live");
    }
}

#[test]
fn slab_entries_freed_with_no_holder_of_the_class() {
    entries_freed_with_no_holder_of_the_class(100, false);
}

#[test]
fn slab_entries_freed_with_no_holder_of_the_class_gc_stress() {
    entries_freed_with_no_holder_of_the_class(10, true);
}
