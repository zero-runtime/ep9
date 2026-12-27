//! The callee of a call or a `new` from the bytes around its position: most failing calls are
//! `f(...)`, `a.b.f(...)` or `new F(...)`, and those need no parse.
//!
//! ```text
//! the position is code, not a comment or a string:
//!   Call       `f` of `f(`, or `f` of `a.b.f(`: back over `word.`, one after another
//!   Construct  `new` of `new F(`, `new a.F(`:   on over `word.`, one after another
//! what is before a call decides if its result is iterated (`[...f()]`, `for (x of f())`, `[a] = f()`):
//!   such a call has another text ──> None
//! ```
//!
//! The answer is that of the syntax tree or none: a name with an escape or with a letter that is not
//! ASCII, a comment in the callee, brackets, `?.`, `super`, `import`, and all that is not in a list
//! below give `None`. Debug builds compare each answer with the one of the syntax tree.

use super::What;

/// The most bytes to read in one direction.
const FAR: usize = 256;

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// The end of the word that starts at `i`.
pub(super) fn word_end(t: &[u8], i: usize) -> usize {
    let word = t[i..].iter().take(FAR).take_while(|&&b| is_word(b));
    i + word.count()
}

/// The start of the word that ends at `i`.
pub(super) fn word_start(t: &[u8], i: usize) -> usize {
    let word = t[..i].iter().rev().take(FAR).take_while(|&&b| is_word(b));
    i - word.count()
}

/// The words that are no name of a variable, but for `this`: V8 shows it as it stands.
pub(super) const RESERVED: [&str; 38] = [
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "await",
    "let",
];

/// The words before an expression whose value goes into no iteration.
const OPERATORS: [&str; 13] = [
    "return",
    "await",
    "typeof",
    "else",
    "case",
    "throw",
    "void",
    "yield",
    "in",
    "instanceof",
    "delete",
    "do",
    "default",
];

/// Whether `word` can be the first word of a callee.
fn is_first(word: &str) -> bool {
    !word.starts_with(|c: char| c.is_ascii_digit()) && !RESERVED.contains(&word)
}

/// The text of the callee of the call or the `new` at the byte `at` of `text`, if it is a name or a
/// chain of names.
pub(super) fn callee(text: &str, what: What, at: usize) -> Option<&str> {
    let t = text.as_bytes();
    if at >= t.len() {
        return None;
    }
    match what {
        What::Call => called(text, t, at),
        What::Construct => constructed(text, t, at),
        What::Iterate | What::Coerce => None,
    }
}

fn called<'t>(text: &'t str, t: &[u8], at: usize) -> Option<&'t str> {
    let end = word_end(t, at);
    if end == at || t.get(end) != Some(&b'(') {
        return None;
    }
    let mut start = at;
    while start > 0 && t[start - 1] == b'.' {
        let word = word_start(t, start - 1);
        if word == start - 1 || at - word > FAR {
            return None; // `).f(`, `?.f(`, `...f(`
        }
        start = word;
    }
    let first = &text[start..word_end(t, start)];
    // (a direct eval has instructions of its own)
    let known = is_first(first) && !(start == at && first == "eval");
    (known && is_plain_place(t, start)).then(|| &text[start..end])
}

fn constructed<'t>(text: &'t str, t: &[u8], at: usize) -> Option<&'t str> {
    let spaces = t.get(at..)?.strip_prefix(b"new")?;
    let start = at + 3 + spaces.iter().take_while(|&&b| b == b' ').count();
    if start == at + 3 || !is_first(text.get(start..word_end(t, start))?) {
        return None;
    }
    let mut end = start;
    loop {
        let word = word_end(t, end);
        if word == end || word - start > FAR {
            return None;
        }
        end = word;
        if t.get(end) != Some(&b'.') {
            break;
        }
        end += 1;
    }
    let next = t[end..].iter().take(FAR).find(|&&b| !is_space(b));
    // (`new F` with no brackets: a member or a template can follow on the next line)
    matches!(next, Some(b'(' | b')' | b';' | b',' | b'}' | b']' | b':')).then(|| &text[start..end])
}

/// Whether the value of the call whose callee starts at `start` is surely not the operand of an
/// iteration: what stands before it says so.
fn is_plain_place(t: &[u8], start: usize) -> bool {
    let back = |to: usize| t[..to].iter().rev().take(FAR).take_while(|&&b| is_space(b));
    let i = start - back(start).count();
    let Some(last) = i.checked_sub(1) else {
        return true; // the start of the text
    };
    if t[i..start].iter().any(|&b| matches!(b, b'\n' | b'\r')) {
        // The end of a line with a comment says nothing about the code before the comment.
        let line = t[..i].iter().rev().take(FAR + 1);
        let line = line.take_while(|&&b| !matches!(b, b'\n' | b'\r')).count();
        let line = &t[i - line..i];
        if line.len() > FAR || line.windows(2).any(|w| matches!(w, b"//" | b"--")) {
            return false;
        }
    }
    let spaces = |to: usize| t[..to].iter().rev().take(FAR).take_while(|&&b| b == b' ');
    match t[last] {
        // `\u{61}b.f()`: the end of an escape in the name.
        b'}' if i == start && ends_with_escape(&t[..last]) => false,
        b';' | b'{' | b'}' | b')' | b'[' | b']' | b',' | b':' | b'?' | b'!' | b'~' | b'&'
        | b'|' | b'^' | b'+' | b'-' | b'*' | b'%' | b'<' | b'>' => true,
        // The arguments of a call, or the brackets of `if`; not `= (f())` and not `of (f())`.
        b'(' => {
            let end = last - spaces(last).count();
            let word = &t[word_start(t, end)..end];
            !word.is_empty() && word != b"of"
        }
        // `x = f()`; not `[x] = f()`. A comparison and `+=` have no pattern on the left.
        b'=' => {
            let before = t[..last - spaces(last).count()].last();
            before.is_some_and(|b| is_word(*b) || b"=!<>+-*%&|^?".contains(b))
        }
        b if is_word(b) => {
            let word = &t[word_start(t, i)..i];
            OPERATORS.iter().any(|o| o.as_bytes() == word)
        }
        _ => false,
    }
}

/// Whether `t` ends with `\u{` and digits.
fn ends_with_escape(t: &[u8]) -> bool {
    let digits = t.iter().rev().take(FAR);
    let digits = digits.take_while(|b| b.is_ascii_hexdigit()).count();
    t[..t.len() - digits].ends_with(b"\\u{")
}

#[cfg(test)]
mod tests {
    use ep9_bytecode::{CompiledUnit, FunctionId, Instructions, SiteText};

    use super::{What, callee};
    use crate::{CompileOptions, SourceOpts, Strictness};

    /// The unit of a script; `None`: an early error.
    fn compile(text: &str) -> Option<CompiledUnit> {
        let options = CompileOptions {
            embed_source: true,
            ..CompileOptions::default()
        };
        let unit = crate::compile(text, SourceOpts::script(Strictness::Sloppy), options).ok()?;
        Some(CompiledUnit::clone(&unit))
    }

    /// The answers for all calls and constructs of `unit`. [`crate::site_text`] compares each answer
    /// from the bytes with the one of the syntax tree (a debug assertion).
    fn answers(unit: &CompiledUnit) -> Vec<Option<SiteText>> {
        let mut out = Vec::new();
        for (i, f) in unit.functions.iter().enumerate() {
            for insn in Instructions::new(&f.bytecode) {
                let insn = insn.expect("valid code");
                if let Some(What::Call | What::Construct) = What::of(insn.opcode) {
                    let id = FunctionId(u32::try_from(i).unwrap());
                    out.push(crate::site_text(unit, id, insn.offset));
                }
            }
        }
        out
    }

    /// The callee from the bytes at the first `@` of `text`, which is no part of the text.
    fn at(what: What, text: &str) -> Option<String> {
        let place = text.find('@').expect("a mark");
        callee(&text.replacen('@', "", 1), what, place).map(str::to_owned)
    }

    #[test]
    fn plain_callees() {
        for (text, name) in [
            ("@f()", "f"),
            ("a.@b(1)", "a.b"),
            ("this.x.@y()", "this.x.y"),
            ("x = a.@b()", "a.b"),
            ("x += @f()", "f"),
            ("x == @f()", "f"),
            ("return @f()", "f"),
            ("if (@f()) {}", "f"),
            ("g(a.@b())", "a.b"),
            ("g(1, @f())", "f"),
            ("y => @f()", "f"),
            ("{}@f()", "f"),
            ("g()\n@f()", "f"),
            ("`${@f()}`", "f"),
            ("$.@delete()", "$.delete"),
        ] {
            assert_eq!(at(What::Call, text).as_deref(), Some(name), "{text}");
        }
        for (text, name) in [
            ("@new F(1)", "F"),
            ("@new a.b.F()", "a.b.F"),
            ("x = @new this.F;", "this.F"),
            ("[@new F, 1]", "F"),
            ("@new F\n(1)", "F"),
        ] {
            assert_eq!(at(What::Construct, text).as_deref(), Some(name), "{text}");
        }
    }

    /// Each way out: the syntax tree answers.
    #[test]
    fn no_answer_when_in_doubt() {
        for text in [
            "[...@f()]",
            "[...a.@b()]",
            "for (x of @f()) {}",
            "for (x of a.@b()) {}",
            "for (x of (@f())) {}",
            "[a] = @f()",
            "[a]=@f()",
            "[a] = (@f())",
            "[a] = // c;\n@f()",
            "[a] = /* c */ @f()",
            "[a]\n= @f()",
            "[a] =\n--> c;\n@f()",
            "a?.@b()",
            "a?.b.@c()",
            "f().@b()",
            "a[0].@b()",
            "@a.b()()",
            "a.@b`x`",
            "a.@b ()",
            "'a'.@b()",
            "`a`.@b()",
            "/a/.@test()",
            "/a/g.@test()",
            "1..@b()",
            "1.0.@b()",
            "0x1.@b()",
            "super.@b()",
            "import.meta.@b()",
            "new.target.@b()",
            "null.@b()",
            "this.#a.@b()",
            "\\u0061b.@c()",
            "\\u{61}b.@c()",
            "\u{e9}b.@c()",
            "b\u{e9}.@c()",
            "a.@b\u{e9}()",
            "@\u{e9}()",
            "@eval('')",
            "new @f()",
            "@",
        ] {
            assert_eq!(at(What::Call, text), None, "{text}");
        }
        for text in [
            "@new (F)()",
            "@new F[0]()",
            "@new F`x`",
            "@new F\n.a",
            "@new F /* c */ ()",
            "@new class {}()",
            "@new function () {}()",
            "@new new F()()",
            "@new new.target()",
            "@new import.meta.F()",
            "@new super.F()",
            "@new F\\u0061()",
            "@new F\u{e9}()",
            "@new",
            "@newF()",
        ] {
            assert_eq!(at(What::Construct, text), None, "{text}");
        }
        let long = "a".repeat(super::FAR + 1);
        assert_eq!(at(What::Call, &format!("{long}.@b()")), None);
        assert_eq!(at(What::Call, &format!("@{long}()")), None);
    }

    /// The bytes give the same answer as the syntax tree, for each call of these texts.
    #[test]
    fn the_two_ways_agree() {
        let callees = [
            "f", "a.b", "this.x.y", "f()", "a.b()", "f(1)(2)", "(f)", "(a.b)", "a[0]",
        ];
        let places = [
            "@;",
            "x = @;",
            "[x] = @;",
            "var [x] = @;",
            "var {x} = @;",
            "[...@];",
            "g(...@);",
            "g(@);",
            "g(1, @);",
            "for (x of @) {}",
            "for (x of (@)) {}",
            "for (x of g(@)) {}",
            "for (x in @) {}",
            "if (@) {} else @;",
            "x = y ? @ : @;",
            "x = () => @;",
            "x = [@, @];",
            "x = {a: @};",
            "x = `${@}`;",
            "x = !@ && -@;",
            "(@).a();",
            "x = async () => { await @; for await (x of @) {} };",
            "x = function* () { yield @; yield* @; };",
            "x = function ([a] = @, b = @) {};",
            "[[x] = @] = [];",
            "({ a: [x] = @ } = {});",
            "class C { a = @; static { @; } }",
            "try { @ } finally { @ }",
            "new F(@);",
            "do @\nwhile (x);",
            "switch (@) { case @: }",
            "x\n= @;",
            "[x] = // c;\n@;",
        ];
        let mut found = 0;
        for place in places {
            for callee in callees {
                for call in [
                    format!("{callee}()"),
                    format!("{callee}(...x)"),
                    format!("new {callee}(1)"),
                ] {
                    let text = place.replace('@', &call);
                    let unit = compile(&text).unwrap_or_else(|| panic!("{text}"));
                    found += answers(&unit).iter().flatten().count();
                }
            }
        }
        assert!(found > 1000, "{found}");
    }

    /// The same for real programs: all `.js` files below the folder EP9_SITE_TEXTS.
    #[test]
    #[ignore = "needs a folder of programs"]
    fn the_two_ways_agree_in_programs() {
        let root = std::env::var_os("EP9_SITE_TEXTS").expect("EP9_SITE_TEXTS");
        let (mut dirs, mut found, mut files) = (vec![std::path::PathBuf::from(root)], [0; 2], 0);
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|x| x == "js")
                    && let Ok(text) = std::fs::read_to_string(&path)
                    && let Some(unit) = compile(&text)
                {
                    files += 1;
                    for a in answers(&unit) {
                        found[usize::from(a.is_some())] += 1;
                    }
                }
            }
        }
        println!(
            "{files} files, calls with an answer {}, without {}",
            found[1], found[0]
        );
    }
}
