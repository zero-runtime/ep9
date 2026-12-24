//! The message of a SyntaxError as V8 writes it: `Unexpected token ')'`, `Unexpected end of input`,
//! `Identifier 'a' has already been declared`. Programs and test frameworks compare these texts.
//!
//! ```text
//! the parser's message + the place ──> fixed      ("Unterminated string" -> "Invalid or unexpected token")
//!                                  ──> the token  ("Expected `,` or `]` but found ..." -> the token there)
//!                                  ──> the text around the place (an assignment to `1`, a label)
//!                                  ──> no rule: the parser's message stays
//! ```
//!
//! Only the text changes: which programs are errors, and where, is the parser's answer. The rules
//! read a few tokens around the place and know no grammar, so in rare programs V8 names another
//! token.

use oxc_diagnostics::OxcDiagnostic;

/// The parser's messages that have one text in V8.
const FIXED: [(&str, &str); 54] = [
    ("Unexpected end of file", ILLEGAL),
    ("Unterminated multiline comment", ILLEGAL),
    ("Invalid characters after number", ILLEGAL),
    (
        "Unterminated regular expression",
        "Invalid regular expression: missing /",
    ),
    (
        "Missing catch or finally clause",
        "Missing catch or finally after try",
    ),
    (
        "A 'return' statement can only be used within a function body.",
        "Illegal return statement",
    ),
    (
        "A 'return' statement cannot be used inside a class static block.",
        "Illegal return statement",
    ),
    (
        "A 'default' clause cannot appear more than once in a 'switch' statement.",
        "More than one default clause in switch statement",
    ),
    (
        "Expected function name",
        "Function statements require a function name",
    ),
    (
        "A rest parameter must be last in a parameter list",
        "Rest parameter must be last formal parameter",
    ),
    (
        "A rest parameter cannot have an initializer.",
        "Rest parameter may not have a default initializer",
    ),
    (
        "`await` is only allowed within async functions and at the top levels of modules",
        AWAIT,
    ),
    (
        "Cannot use `await` as an identifier in an async context",
        RESERVED,
    ),
    (
        "`for await` loops are only allowed within async functions and at the top levels of modules",
        RESERVED,
    ),
    (
        "Cannot use await in class static initialization block",
        RESERVED,
    ),
    (
        "The identifier `await` is reserved in module code",
        RESERVED,
    ),
    (
        "Multiple constructor implementations are not allowed.",
        "A class may only have one constructor",
    ),
    (
        "Constructor can't have get/set modifier",
        "Class constructor may not be an accessor",
    ),
    (
        "Constructor can't be a generator",
        "Class constructor may not be a generator",
    ),
    (
        "Constructor can't be an async method",
        "Class constructor may not be an async method",
    ),
    (
        "Classes can't have an element named '#constructor'",
        "Classes may not have a field named 'constructor'",
    ),
    (
        "Classes can't have a field named 'constructor'",
        "Classes may not have a field named 'constructor'",
    ),
    (
        "'arguments' is not allowed in class field initializer",
        ARGUMENTS,
    ),
    (
        "'arguments' is not allowed in static initialization block",
        ARGUMENTS,
    ),
    ("'super' can only be referenced in a derived class.", SUPER),
    (
        "'super' can only be referenced in members of derived classes or object literal expressions.",
        SUPER,
    ),
    (
        "Super calls are not permitted outside constructors or in nested functions inside constructors.",
        SUPER,
    ),
    (
        "'super' can only be used with function calls or in property accesses",
        SUPER,
    ),
    (
        "Unexpected new.target expression",
        "new.target expression is not allowed here",
    ),
    (
        "Unexpected import.meta expression",
        "Cannot use 'import.meta' outside a module",
    ),
    (
        "import() requires a specifier.",
        "import() requires a specifier",
    ),
    (
        "Cannot use export statement outside a module",
        "Unexpected token 'export'",
    ),
    (
        "Spread must be last element",
        "Rest element must be last element",
    ),
    (
        "Invalid rest element target in destructuring assignment",
        TARGET,
    ),
    ("Invalid arrow function parameter", TARGET),
    (
        "Invalid assignment in object literal",
        "Invalid shorthand property initializer",
    ),
    (
        "A 'get' accessor must not have any formal parameters.",
        "Getter must not have any formal parameters.",
    ),
    (
        "A 'set' accessor must have exactly one parameter.",
        "Setter must have exactly one formal parameter.",
    ),
    (
        "A 'set' accessor cannot have rest parameter.",
        "Setter function argument must not be a rest parameter",
    ),
    (
        "Identifier `__proto__` has already been declared",
        "Duplicate __proto__ fields are not allowed in object literals",
    ),
    ("Empty parenthesized expression", "Unexpected token ')'"),
    (
        "Parenthesized expressions may not have a trailing comma.",
        "Unexpected token ')'",
    ),
    (
        "Line terminator not permitted before arrow",
        "Unexpected token '=>'",
    ),
    (
        "Invalid optional chain from new expression.",
        "Invalid optional chain from new expression",
    ),
    (
        "Tagged template expressions are not permitted in an optional chain",
        "Invalid tagged template on optional chain",
    ),
    (
        "'with' statements are not allowed",
        "Strict mode code may not include a with statement",
    ),
    (
        "Decimals with leading zeros are not allowed in strict mode",
        "Decimals with leading zeros are not allowed in strict mode.",
    ),
    (
        "The operand of a 'delete' operator cannot be a private identifier.",
        "Private fields can not be deleted",
    ),
    (
        "Only a single declaration is allowed in a `for...of` statement",
        "Invalid left-hand side in for-of loop: Must have a single binding.",
    ),
    (
        "Only a single declaration is allowed in a `for...in` statement",
        "Invalid left-hand side in for-in loop: Must have a single binding.",
    ),
    (
        "for-of loop variable declaration may not have an initializer",
        "for-of loop variable declaration may not have an initializer.",
    ),
    (
        "for-in loop variable declaration may not have an initializer",
        "for-in loop variable declaration may not have an initializer.",
    ),
    (
        "Generators can only be declared at the top level or inside a block",
        "Generators can only be declared at the top level or inside a block.",
    ),
    (
        "Async functions can only be declared at the top level or inside a block",
        "Async functions can only be declared at the top level or inside a block.",
    ),
];

const ILLEGAL: &str = "Invalid or unexpected token";
const END: &str = "Unexpected end of input";
const RESERVED: &str = "Unexpected reserved word";
const AWAIT: &str = "await is only valid in async functions and the top level bodies of modules";
const SUPER: &str = "'super' keyword unexpected here";
const TARGET: &str = "Invalid destructuring assignment target";
const ARGUMENTS: &str =
    "'arguments' is not allowed in class field initializer or static initialization block";

/// The parser's messages about a token that cannot be there.
const TOKEN: [&str; 6] = [
    "Unexpected token",
    "Expected a semicolon or an implicit semicolon after a statement, but found none",
    "Expected switch clause",
    "Invalid class declaration",
    "A class name is required.",
    "A 'yield' expression is only allowed in a generator body.",
];

/// The reserved words that V8 calls tokens.
const KEYWORDS: [&str; 35] = [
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
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
];

/// The punctuators of more than one character, the longest first.
const PUNCTUATORS: [&str; 33] = [
    ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=",
    "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
    "<<", ">>", "**",
];

/// V8's text for `diagnostic` of the program `source`, whose place starts at the byte `at` and ends
/// at `end`. `None`: no rule.
pub(crate) fn text(
    source: &str,
    diagnostic: &OxcDiagnostic,
    at: usize,
    end: usize,
) -> Option<String> {
    let message: &str = &diagnostic.message;
    if let Some((_, text)) = FIXED.iter().find(|(ours, _)| *ours == message) {
        return Some((*text).into());
    }
    let around = Around {
        source,
        at: floor(source, at),
        end: floor(source, end.max(at)),
    };
    if TOKEN.contains(&message) {
        return Some(around.unexpected());
    }
    if message.starts_with("Expected `") && message.contains(" but found ") {
        let list =
            message.starts_with("Expected `,` or `)`") || message.starts_with("Expected `)`");
        return Some(match list && around.is_after_an_argument(diagnostic) {
            true => "missing ) after argument list".into(),
            false if around.is_in_a_template(diagnostic) => {
                "Missing } in template expression".into()
            }
            false => around.unexpected(),
        });
    }
    if let Some(name) = between(message, "Identifier `", "` has already been declared") {
        let other = around.other(diagnostic).unwrap_or(around.at);
        return Some(redeclared(source, name, (around.at, other)));
    }
    if let Some(name) = between(message, "Label `", "` has already been declared") {
        return Some(format!("Label '{name}' has already been declared"));
    }
    if let Some(name) = between(
        message,
        "Private identifier '",
        "' is not allowed outside class bodies",
    ) {
        return Some(format!(
            "Private field '{name}' must be declared in an enclosing class"
        ));
    }
    if let Some(name) = between(message, "Identifier expected. '", "' is a reserved word") {
        return Some(match name {
            "enum" => RESERVED.into(),
            _ => format!("Unexpected token '{name}'"),
        });
    }
    if message.starts_with("The keyword '") {
        return Some("Unexpected strict mode reserved word".into());
    }
    if message.starts_with("Cannot assign to '") {
        return Some("Unexpected eval or arguments in strict mode".into());
    }
    if message.starts_with("Unexpected flag ") || message.contains(" is mentioned twice in regular")
    {
        return Some("Invalid regular expression flags".into());
    }
    if message.starts_with("Invalid Character `") {
        return Some(ILLEGAL.into());
    }
    if message.starts_with("A unary expression with the ") {
        return Some(
            "Unary operator used immediately before exponentiation expression. Parenthesis must be \
             used to disambiguate operator precedence"
                .into(),
        );
    }
    if message.starts_with("`let` cannot be declared as a variable name") {
        return Some("let is disallowed as a lexically bound name".into());
    }
    match message {
        "Unterminated string" => Some(match around.first() {
            Some('`' | '}') => END.into(),
            _ => ILLEGAL.into(),
        }),
        "Cannot assign to this expression" => Some(around.bad_target().into()),
        // (the parser has V8's text as the help)
        "Invalid function declaration" => diagnostic.help.as_ref().map(|h| format!("{h}.")),
        "A `continue` statement can only jump to a label of an enclosing `for`, `while` or `do while` statement." => {
            Some(format!(
                "Illegal continue statement: '{}' does not denote an iteration statement",
                around.last_word()
            ))
        }
        "Use of undefined label" | "Jump target cannot cross function boundary." => {
            Some(format!("Undefined label '{}'", around.last_word()))
        }
        "Invalid escape sequence" | "Bad escape sequence in untagged template literal" => {
            around.bad_escape().map(Into::into)
        }
        "'0'-prefixed octal literals and octal escape sequences are deprecated" => {
            Some(match around.first() {
                Some('0'..='9') => "Octal literals are not allowed in strict mode.".into(),
                _ => "Octal escape sequences are not allowed in strict mode.".into(),
            })
        }
        _ => None,
    }
}

/// The text for the two declarations of `name` at the bytes `places`: V8 has another one for two
/// parameters.
pub(crate) fn redeclared(source: &str, name: &str, places: (usize, usize)) -> String {
    match are_parameters(source, floor(source, places.0), floor(source, places.1)) {
        true => "Duplicate parameter name not allowed in this context".into(),
        false => format!("Identifier '{name}' has already been declared"),
    }
}

/// How many bytes [`are_parameters`] looks at on each side of the first name. A program can have one
/// such error for each of its names, so the search must not read the whole text for each.
const LOOK: usize = 1024;

/// Whether the names at `a` and `b` are in one parameter list.
fn are_parameters(source: &str, a: usize, b: usize) -> bool {
    let (first, second) = (a.min(b), a.max(b));
    if second - first > LOOK {
        return false;
    }
    let mut open = 0_i32;
    for c in source[first..second].chars() {
        open += i32::from(c == '(') - i32::from(c == ')');
        if c == ';' || open < 0 {
            return false;
        }
    }
    // Back to the bracket around the first one.
    let mut depth = 0_u32;
    let head = &source[floor(source, first.saturating_sub(LOOK))..first];
    for (i, c) in head.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' if depth == 0 => {
                let before = head[..i].trim_end();
                return !matches!(word_before(before), "for" | "catch");
            }
            '(' => depth -= 1,
            ';' => return false,
            c if c.is_whitespace()
                && matches!(
                    word_before(&head[..i]),
                    "let" | "const" | "var" | "class" | "function"
                ) =>
            {
                return false;
            }
            _ => {}
        }
    }
    false
}

/// The part of `message` between `head` and `tail`.
fn between<'m>(message: &'m str, head: &str, tail: &str) -> Option<&'m str> {
    let rest = message.strip_prefix(head)?;
    rest.find(tail).map(|i| &rest[..i])
}

/// The largest character boundary of `source` that is not past `at`.
fn floor(source: &str, at: usize) -> usize {
    (0..=at.min(source.len()))
        .rev()
        .find(|&i| source.is_char_boundary(i))
        .unwrap_or(0)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '\u{200c}' | '\u{200d}')
}

/// The word that `text` starts with.
fn word(text: &str) -> &str {
    &text[..text.find(|c| !is_word(c)).unwrap_or(text.len())]
}

/// The word that `text` ends with.
fn word_before(text: &str) -> &str {
    let start = text
        .char_indices()
        .rev()
        .find(|&(_, c)| !is_word(c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    &text[start..]
}

/// `text` after white space and comments.
fn skip_space(mut text: &str) -> &str {
    loop {
        text = text.trim_start();
        text = if let Some(rest) = text.strip_prefix("/*") {
            rest.find("*/").map_or("", |i| &rest[i + 2..])
        } else if let Some(rest) = text.strip_prefix("//") {
            rest.find(['\n', '\r', '\u{2028}', '\u{2029}'])
                .map_or("", |i| &rest[i..])
        } else {
            return text;
        };
    }
}

/// The place of an error in the text of the program.
struct Around<'s> {
    source: &'s str,
    at: usize,
    end: usize,
}

impl Around<'_> {
    fn first(&self) -> Option<char> {
        self.source[self.at..].chars().next()
    }

    /// `Unexpected ...` for the token at the place, or after the space there.
    fn unexpected(&self) -> String {
        let rest = skip_space(&self.source[self.at..]);
        let Some(first) = rest.chars().next() else {
            return END.into();
        };
        match first {
            '"' | '\'' => return "Unexpected string".into(),
            '`' => return "Unexpected template string".into(),
            '0'..='9' => return "Unexpected number".into(),
            '.' if rest[1..].starts_with(|c: char| c.is_ascii_digit()) => {
                return "Unexpected number".into();
            }
            '@' | '\\' => return ILLEGAL.into(),
            '#' => return format!("Unexpected identifier '#{}'", word(&rest[1..])),
            _ => {}
        }
        if is_word(first) {
            return match word(rest) {
                "enum" | "await" => RESERVED.into(),
                w if KEYWORDS.contains(&w) => format!("Unexpected token '{w}'"),
                w => format!("Unexpected identifier '{w}'"),
            };
        }
        let token = PUNCTUATORS.iter().find(|p| rest.starts_with(**p));
        match token {
            Some(p) => format!("Unexpected token '{p}'"),
            None if first.is_ascii() => format!("Unexpected token '{first}'"),
            None => ILLEGAL.into(),
        }
    }

    /// The start of the second label of `diagnostic`: the bracket that is not closed, or the other
    /// declaration of the name.
    fn other(&self, diagnostic: &OxcDiagnostic) -> Option<usize> {
        let labels = diagnostic
            .labels
            .iter()
            .map(|l| floor(self.source, l.offset() as usize));
        labels.filter(|&o| o != self.at).min()
    }

    /// The last `(` before the place that is not closed.
    fn open_bracket(&self) -> Option<usize> {
        let mut depth = 0_u32;
        for (i, c) in self.source[..self.at].char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' if depth == 0 => return Some(i),
                '(' => depth -= 1,
                _ => {}
            }
        }
        None
    }

    /// Whether the place is after an argument of a call.
    fn is_after_an_argument(&self, diagnostic: &OxcDiagnostic) -> bool {
        let label = self.other(diagnostic).filter(|&o| o < self.at);
        let Some(open) = label.or_else(|| self.open_bracket()) else {
            return false;
        };
        let last = self.source[open..self.at].trim_end();
        if !self.source[open..].starts_with('(') || last.len() < 2 || last.ends_with(',') {
            return false;
        }
        let before = self.source[..open].trim_end();
        let name = word_before(before);
        if name.is_empty() {
            return before.ends_with([')', ']']);
        }
        let keyword = word_before(before[..before.len() - name.len()].trim_end_matches([' ', '*']));
        !matches!(
            name,
            "if" | "while" | "for" | "switch" | "with" | "catch" | "function" | "return" | "typeof"
        ) && !matches!(keyword, "function" | "get" | "set" | "static")
    }

    /// Whether the bracket that is not closed is the `${` of a template.
    fn is_in_a_template(&self, diagnostic: &OxcDiagnostic) -> bool {
        let message: &str = &diagnostic.message;
        message.starts_with("Expected `}` but found")
            && self.source[..self.at].rfind("${").is_some_and(|i| {
                let inner = &self.source[i + 2..self.at];
                !inner.trim().is_empty() && !inner.contains(['{', '}', '`'])
            })
    }

    /// The text for a value that cannot be assigned to.
    fn bad_target(&self) -> &'static str {
        let after = skip_space(self.source[self.end..].trim_start_matches(')'));
        let before = self.source[..self.at].trim_end();
        if after.starts_with("++") || after.starts_with("--") {
            return "Invalid left-hand side expression in postfix operation";
        }
        if before.ends_with("++") || before.ends_with("--") {
            return "Invalid left-hand side expression in prefix operation";
        }
        if matches!(word(after), "of" | "in") {
            return "Invalid left-hand side in for-loop";
        }
        let operator = after.find('=').map(|i| &after[..=i]);
        match operator {
            Some(op) if op.len() <= 4 && op.chars().all(|c| c.is_ascii_punctuation()) => {
                match before.ends_with(['[', ':', ',']) && op.len() == 1 {
                    true => TARGET,
                    false => "Invalid left-hand side in assignment",
                }
            }
            _ => TARGET,
        }
    }

    /// The last word of the place: a label.
    fn last_word(&self) -> &str {
        let text = self.source[self.at..self.end].trim_end_matches(|c| !is_word(c));
        word_before(text)
    }

    /// The text for the first wrong escape at or after the place.
    fn bad_escape(&self) -> Option<&'static str> {
        let rest = &self.source[self.at..];
        let rest = rest.strip_prefix('\\').or_else(|| {
            let i = rest.find('\\')?;
            Some(&rest[i + 1..])
        })?;
        Some(match rest.chars().next()? {
            'x' => "Invalid hexadecimal escape sequence",
            'u' => {
                let digits = rest[1..].strip_prefix('{').and_then(|r| r.split_once('}'));
                match digits {
                    Some((d, _)) if !d.is_empty() && d.chars().all(|c| c.is_ascii_hexdigit()) => {
                        "Undefined Unicode code-point"
                    }
                    _ => "Invalid Unicode escape sequence",
                }
            }
            '8' | '9' => "\\8 and \\9 are not allowed in strict mode.",
            '0'..='7' => "Octal escape sequences are not allowed in template strings.",
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{SourceOpts, Strictness, check_early_errors};

    /// (program, the message of node 24).
    const NODE: [(&str, &str); 40] = [
        ("a b", "Unexpected identifier 'b'"),
        ("a 'b'", "Unexpected string"),
        ("a 1", "Unexpected number"),
        ("var 1", "Unexpected number"),
        ("var a = ;", "Unexpected token ';'"),
        ("a /* c */ )", "Unexpected token ')'"),
        ("if (a", "Unexpected end of input"),
        ("({a: 1", "Unexpected end of input"),
        ("x = [1 2]", "Unexpected number"),
        ("x = {a: 1 b: 2}", "Unexpected identifier 'b'"),
        ("f(1 2)", "missing ) after argument list"),
        ("f(a", "missing ) after argument list"),
        ("f(a,", "Unexpected end of input"),
        ("function f(a b) {}", "Unexpected identifier 'b'"),
        ("`${a b}`", "Missing } in template expression"),
        ("`a", "Unexpected end of input"),
        ("'abc", "Invalid or unexpected token"),
        ("/a", "Invalid regular expression: missing /"),
        ("let a; let a", "Identifier 'a' has already been declared"),
        (
            "function f(a) { let a }",
            "Identifier 'a' has already been declared",
        ),
        (
            "(a, a) => 1",
            "Duplicate parameter name not allowed in this context",
        ),
        (
            "function f({ a }, a) {}",
            "Duplicate parameter name not allowed in this context",
        ),
        ("return 1", "Illegal return statement"),
        ("break a", "Undefined label 'a'"),
        (
            "a: { continue a }",
            "Illegal continue statement: 'a' does not denote an iteration statement",
        ),
        ("1 = 2", "Invalid left-hand side in assignment"),
        ("a + b += 1", "Invalid left-hand side in assignment"),
        (
            "1++",
            "Invalid left-hand side expression in postfix operation",
        ),
        (
            "--1",
            "Invalid left-hand side expression in prefix operation",
        ),
        ("[1] = a", "Invalid destructuring assignment target"),
        ("({ a: 1 } = b)", "Invalid destructuring assignment target"),
        ("for (1 of a);", "Invalid left-hand side in for-loop"),
        ("super.x", "'super' keyword unexpected here"),
        ("var enum", "Unexpected reserved word"),
        ("var if", "Unexpected token 'if'"),
        (
            "'use strict'; var let",
            "Unexpected strict mode reserved word",
        ),
        (
            "'use strict'; 010",
            "Octal literals are not allowed in strict mode.",
        ),
        ("'\\u{110000}'", "Undefined Unicode code-point"),
        ("'\\xg'", "Invalid hexadecimal escape sequence"),
        ("a é b", "Unexpected identifier 'é'"),
    ];

    #[test]
    fn the_messages_are_those_of_node() {
        for (program, message) in NODE {
            let error = check_early_errors(program, SourceOpts::script(Strictness::Sloppy));
            let error = error.expect_err(program);
            let error = error.as_syntax().expect("a syntax error").first();
            assert_eq!(error.message, message, "{program:?}");
        }
    }

    /// A text with an error at each name: the time is linear in its size.
    #[test]
    fn many_errors_do_not_read_the_text_again() {
        let time = |n: usize| {
            let text = format!("let a{}", ", a".repeat(n));
            let start = std::time::Instant::now();
            assert!(check_early_errors(&text, SourceOpts::script(Strictness::Sloppy)).is_err());
            start.elapsed()
        };
        let small = time(10_000).max(std::time::Duration::from_millis(20));
        assert!(time(80_000) < small * 80, "not linear");
    }

    /// No place and no text makes the rules panic: each head and each tail of a text with
    /// characters of 2 to 4 bytes.
    #[test]
    fn no_text_panics() {
        let text = "class Ä { #é = `😀${[1, (2)]}`; get ß() { return f(a, 'x\\u{1F600}') /* é */ } } \
                    for (let ü of [😀]) { ü: { break é } } é = (é, é) => é ??= 1; 😀";
        for (i, _) in text.char_indices() {
            for program in [&text[..i], &text[i..]] {
                let _ = check_early_errors(program, SourceOpts::script(Strictness::Sloppy));
            }
        }
    }
}
