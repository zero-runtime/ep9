//! The names that a CommonJS file exports, read from its text: no code runs. `import { a } from
//! "./x.cjs"` needs them at Link, before the file runs.
//!
//! ```text
//!  exports.a = ..   exports['a'] = ..   module.exports.a = ..        the name a
//!  module.exports = { a, b: c, 'd': e, ...require('x') }             a, b, d, and the names of x
//!  Object.defineProperty(exports, 'a', { enumerable: true, get .. }) a
//!  module.exports = require('x')   __export(require('x'))
//!  var m = require('x'); Object.keys(m).forEach(function (k) { .. exports[k] = m[k] })
//!                                                                    the names of x
//!  import / export / import.meta at the top level, a text that does not end: no names
//! ```
//!
//! The rules are those of node 24, which scans with merve 1.2.2 (a C++ form of
//! cjs-module-lexer): the forms that tsc, Babel, esbuild and Rollup write. The answer must be the
//! same for each file, also where the rules are odd: `{ a: b }` gives the name a, `{ a: b }` with a
//! blank behind b ends the list there, and a value that is no name ends it too. So the marks "odd"
//! below are not faults of this file. A name with `\xNN` is the one difference: node reads the byte
//! and gets another name than the file defines.
//!
//! The scan is no parser. It finds the end of strings, comments, templates and regular expressions
//! (a `/` is a division or a RegExp by the token before it) and knows the depth of the brackets.
//! A form that does not match gives the place back where it started, and each form is short but for
//! its comments, so the time is linear in the text.

use std::collections::HashSet;

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;

/// What the text of a CommonJS file tells of its exports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Names {
    /// The names, in the order of the text, each one once.
    pub(crate) exports: Vec<String>,
    /// The specifiers whose names the file exports too.
    pub(crate) reexports: Vec<String>,
}

/// The names of `source`; none for a text that the scan refuses (see the module text).
pub(crate) fn scan(source: &str) -> Names {
    let mut s = Scan::new(source);
    match s.run() {
        Ok(()) => Names {
            exports: s.exports,
            reexports: s.reexports,
        },
        Err(Refused) => Names::default(),
    }
}

/// The text has no names: it is an ES module, or a string, template, RegExp or bracket does not end.
struct Refused;

/// The most brackets inside each other. No front end takes such a text either.
const MAX_DEPTH: usize = 1 << 16;

/// The most `var x = require('y')` that the scan keeps for the `Object.keys(x)` form.
const MAX_BINDINGS: usize = 255;

/// Where a bracket was opened.
#[derive(Clone, Copy, Default)]
struct Open {
    /// The end of the token before the bracket, plus 1; 0: there is none.
    before: usize,
    /// It is the body of a class.
    class: bool,
}

/// What a `require('x')` means where it stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Require {
    /// Its names are exported.
    Export,
    /// It can be the value of a variable.
    Bound,
}

struct Scan<'a> {
    text: &'a str,
    s: &'a [u8],
    /// The byte that is read now.
    at: usize,
    /// The end of the last token, plus 1; 0 before the first one.
    last: usize,
    /// The brackets by depth. An entry above the depth stays: the last bracket that closed there.
    open: Vec<Open>,
    depth: usize,
    /// The depths of the `${` that are open.
    templates: Vec<usize>,
    /// The last `/` was a division.
    divided: bool,
    /// `class` was read, and its body did not start.
    class: bool,
    /// The specifier of the last [`Require::Bound`].
    specifier: &'a str,
    /// `var id = require(specifier)`.
    bindings: Vec<(&'a str, &'a str)>,
    exports: Vec<String>,
    seen: HashSet<String>,
    reexports: Vec<String>,
}

fn is_blank(b: u8) -> bool {
    matches!(b, 9..=13 | b' ')
}

fn is_punctuator(b: u8) -> bool {
    matches!(b, b'!' | b'%' | b'&' | b'('..=b'/' | b':'..=b'?' | b'[' | b']' | b'^' | b'{'..=b'~')
}

fn starts_name(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b >= 0x80
}

fn in_name(b: u8) -> bool {
    starts_name(b) || b.is_ascii_digit()
}

/// The keywords that an expression follows: a `/` behind one starts a RegExp.
const BEFORE_EXPRESSION: [&str; 14] = [
    "void",
    "yield",
    "else",
    "case",
    "delete",
    "instanceof",
    "typeof",
    "in",
    "return",
    "do",
    "debugger",
    "await",
    "new",
    "throw",
];

/// One step of a form. Blanks and comments can stand before each one.
#[derive(Clone, Copy)]
enum Step<'p> {
    /// This text.
    Is(&'p str),
    /// This text, or nothing.
    May(&'p str),
    /// This text in quotes.
    Quoted(&'p str),
    /// `exports` or `module.exports`.
    Exports,
    /// A name.
    Name,
}
use Step::{Exports, Is, May, Name, Quoted};

impl<'a> Scan<'a> {
    fn new(text: &'a str) -> Scan<'a> {
        Scan {
            text,
            s: text.as_bytes(),
            at: 0,
            last: 0,
            open: Vec::new(),
            depth: 0,
            templates: Vec::new(),
            divided: false,
            class: false,
            specifier: "",
            bindings: Vec::new(),
            exports: Vec::new(),
            seen: HashSet::new(),
            reexports: Vec::new(),
        }
    }

    /// The byte at `i`; 0 behind the end.
    fn byte(&self, i: usize) -> u8 {
        self.s.get(i).copied().unwrap_or(0)
    }

    fn now(&self) -> u8 {
        self.byte(self.at)
    }

    fn has(&self, i: usize, text: &str) -> bool {
        self.s
            .get(i..)
            .is_some_and(|rest| rest.starts_with(text.as_bytes()))
    }

    fn slice(&self, from: usize, to: usize) -> &'a str {
        self.text.get(from..to).unwrap_or("")
    }

    /// Is `i` the start of a word? A name behind a dot is a property.
    fn starts_word(&self, i: usize) -> bool {
        i == 0 || {
            let before = self.byte(i - 1);
            is_blank(before) || (is_punctuator(before) && before != b'.')
        }
    }

    /// Does the word `word` end before `end`?
    fn ends_with(&self, end: usize, word: &str) -> bool {
        end.checked_sub(word.len())
            .is_some_and(|start| self.has(start, word) && self.starts_word(start))
    }

    // ---- the tokens. Each function starts at the first byte of the token ---------------------------

    /// Goes to the end of the line.
    fn line_comment(&mut self) {
        let rest = self.s.get(self.at..).unwrap_or(&[]);
        let end = rest.iter().position(|b| matches!(b, b'\n' | b'\r'));
        self.at = end.map_or(self.s.len(), |n| self.at + n);
    }

    /// Goes behind the comment.
    fn block_comment(&mut self) {
        self.at += 2;
        while self.at < self.s.len() {
            if self.now() == b'*' && self.byte(self.at + 1) == b'/' {
                self.at += 2;
                return;
            }
            self.at += 1;
        }
    }

    /// Goes to the next byte that is no blank and in no comment, and gives it.
    fn skip(&mut self) -> u8 {
        loop {
            match self.now() {
                b if is_blank(b) => self.at += 1,
                b'/' if self.byte(self.at + 1) == b'/' => self.line_comment(),
                b'/' if self.byte(self.at + 1) == b'*' => self.block_comment(),
                b => return b,
            }
        }
    }

    /// Goes behind the string.
    fn string(&mut self) -> Result<&'a str, Refused> {
        let (from, quote) = (self.at, self.now());
        self.at += 1;
        while self.at < self.s.len() {
            match self.now() {
                b if b == quote => {
                    self.at += 1;
                    return Ok(self.slice(from, self.at));
                }
                b'\\' if self.byte(self.at + 1) == b'\r' && self.byte(self.at + 2) == b'\n' => {
                    self.at += 3;
                }
                b'\\' => self.at += 2,
                b'\n' | b'\r' => break,
                _ => self.at += 1,
            }
        }
        Err(Refused)
    }

    /// Goes to the last byte of the RegExp (its flags are a name).
    fn regexp(&mut self) -> Result<(), Refused> {
        let mut class = false;
        self.at += 1;
        while self.at < self.s.len() {
            match self.now() {
                b'/' if !class => return Ok(()),
                b'[' => class = true,
                b']' => class = false,
                b'\\' => self.at += 1,
                b'\n' | b'\r' => break,
                _ => {}
            }
            self.at += 1;
        }
        Err(Refused)
    }

    /// From a "`" or from the `}` of a `${ }`: goes to the end of the template, or to the `{` of its
    /// next `${`.
    fn template(&mut self) -> Result<(), Refused> {
        self.at += 1;
        while self.at < self.s.len() {
            match self.now() {
                b'`' => return Ok(()),
                b'$' if self.byte(self.at + 1) == b'{' => {
                    if self.depth == MAX_DEPTH {
                        break;
                    }
                    self.at += 1;
                    self.depth += 1;
                    self.templates.push(self.depth);
                    return Ok(());
                }
                b'\\' => self.at += 2,
                _ => self.at += 1,
            }
        }
        Err(Refused)
    }

    /// Goes behind the name; `None`: there is none here.
    fn name(&mut self) -> Option<&'a str> {
        let from = self.at;
        if !starts_name(self.now()) {
            return None;
        }
        while in_name(self.now()) {
            self.at += 1;
        }
        Some(self.slice(from, self.at))
    }

    // ---- the forms ---------------------------------------------------------------------------------

    /// Goes behind the step.
    fn step(&mut self, step: Step<'_>) -> bool {
        self.skip();
        let is = |s: &Self, text: &str| s.has(s.at, text);
        match step {
            Is(text) | May(text) if is(self, text) => {
                self.at += text.len();
                true
            }
            Is(_) => false,
            May(_) => true,
            Name => self.name().is_some(),
            Quoted(text) => {
                let quote = self.now();
                if !matches!(quote, b'\'' | b'"') || !self.has(self.at + 1, text) {
                    return false;
                }
                self.at += 1 + text.len();
                // Odd: blanks behind the text are fine.
                let end = self.skip() == quote;
                self.at += usize::from(end);
                end
            }
            Exports => {
                let from = self.at;
                if is(self, "module") {
                    self.at += 6;
                    if self.skip() != b'.' {
                        self.at = from;
                        return false;
                    }
                    self.at += 1;
                    self.skip();
                }
                if is(self, "exports") {
                    self.at += 7;
                    return true;
                }
                self.at = from;
                false
            }
        }
    }

    /// Goes behind the steps. A step that does not match leaves the place where it was found.
    fn steps(&mut self, steps: &[Step<'_>]) -> bool {
        steps.iter().all(|s| self.step(*s))
    }

    /// From the `r` of `require('x')`: goes behind it. No match goes back.
    fn require(&mut self, what: Require) -> Result<bool, Refused> {
        let from = self.at;
        // Odd: the first letter is not asked for.
        if !self.has(from + 1, "equire") {
            return Ok(false);
        }
        self.at += 7;
        if self.steps(&[Is("(")]) && matches!(self.skip(), b'\'' | b'"') {
            let specifier = self.string()?;
            if self.steps(&[Is(")")]) {
                match what {
                    Require::Export => self.reexport(specifier),
                    Require::Bound => self.specifier = specifier,
                }
                return Ok(true);
            }
        }
        self.at = from;
        Ok(false)
    }

    /// The value of a property in `{ a: value }`; false: it is no name and no `require('x')`.
    fn value(&mut self) -> Result<bool, Refused> {
        Ok((self.now() == b'r' && self.require(Require::Export)?) || self.name().is_some())
    }

    /// From the `{` of `module.exports = { .. }`: its names. It goes to the `}`; from a property that
    /// is no name (a method, `a: 1`) it goes back to before the `{`, and the names before it stay.
    fn literal(&mut self) -> Result<(), Refused> {
        let from = self.at - 1;
        loop {
            // Behind the `{` or the comma.
            self.at += 1;
            let first = self.skip();
            let mut next;
            if let Some(name) = self.name() {
                next = self.skip();
                if next != b':' && name == "get" && self.name().is_some() {
                    next = self.skip();
                    if next == b'(' {
                        break;
                    }
                }
                if next == b':' {
                    self.at += 1;
                    self.skip();
                    if !self.value()? {
                        break;
                    }
                    // Odd: no blank can stand between the value and the comma. A `require('x')` ends
                    // the list too, and its names are exported.
                    next = self.after_value();
                }
                self.export(name);
            } else if matches!(first, b'\'' | b'"') {
                let name = self.string()?;
                next = self.skip();
                if next == b':' {
                    self.at += 1;
                    self.skip();
                    if !self.value()? {
                        break;
                    }
                    next = self.after_value();
                    self.export(name);
                }
            } else if self.has(self.at, "...") {
                self.at += 3;
                let spread = self.now() == b'r' && self.require(Require::Export)?;
                if !spread && self.at < self.s.len() && self.name().is_none() {
                    break;
                }
                next = self.skip();
            } else {
                break;
            }
            match next {
                b'}' => return Ok(()),
                b',' => {}
                _ => break,
            }
        }
        self.at = from;
        Ok(())
    }

    /// The byte behind a value: the `)` of a `require('x')` counts.
    fn after_value(&self) -> u8 {
        match self.byte(self.at - 1) {
            b')' => b')',
            _ => self.now(),
        }
    }

    /// From `exports`: `exports.a =`, `exports['a'] =`; with `module` (behind `module.`) also
    /// `module.exports = ..`. It ends at the last byte that it read.
    fn exports_dot(&mut self, module: bool) -> Result<(), Refused> {
        self.at += 7;
        let end = self.at - 1;
        match self.skip() {
            b'.' => {
                self.at += 1;
                self.skip();
                if let Some(name) = self.name()
                    && self.skip() == b'='
                {
                    self.export(name);
                    return Ok(());
                }
            }
            b'[' => {
                self.at += 1;
                if matches!(self.skip(), b'\'' | b'"') {
                    let name = self.string()?;
                    if self.steps(&[Is("]"), Is("=")]) {
                        self.export(name);
                    }
                }
            }
            b'=' if module => {
                self.reexports.clear();
                self.at += 1;
                match self.skip() {
                    b'{' => return self.literal(),
                    b'r' => {
                        self.require(Require::Export)?;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        self.at = end;
        Ok(())
    }

    /// From `module`.
    fn module_dot(&mut self) -> Result<(), Refused> {
        self.at += 6;
        let end = self.at - 1;
        if self.skip() == b'.' {
            self.at += 1;
            self.skip();
            if self.has(self.at, "exports") {
                return self.exports_dot(true);
            }
        }
        self.at = end;
        Ok(())
    }

    /// From `Object`: `Object.defineProperty(exports, 'a', ..)`, and at the top level the
    /// `Object.keys(m).forEach(..)` that copies the names of `m`. It ends at the last byte that it
    /// read, or at the last one of `Object`, `defineProperty` or `keys`.
    fn object_dot(&mut self) -> Result<(), Refused> {
        self.at += 6;
        let mut end = self.at - 1;
        if self.skip() == b'.' {
            self.at += 1;
            self.skip();
            if self.has(self.at, "defineProperty") {
                self.at += 14;
                end = self.at - 1;
                if self.define_property()? {
                    // At the `)`: the bracket never opened here.
                    return Ok(());
                }
            } else if self.depth == 0 && self.has(self.at, "keys") {
                self.at += 4;
                end = self.at - 1;
                if self.copy_keys(&mut end)? {
                    return Ok(());
                }
            }
        }
        self.at = end;
        Ok(())
    }

    /// The form behind `Object.defineProperty`:
    /// `(exports, 'a', { enumerable: true, get: function () { return m.a; } })`, or `value:` in the
    /// place of `get`. True: a getter that matches to its end, and this is at the last `)`.
    fn define_property(&mut self) -> Result<bool, Refused> {
        if !self.steps(&[Is("("), Exports, Is(",")]) || !matches!(self.skip(), b'\'' | b'"') {
            return Ok(false);
        }
        let name = self.string()?;
        if !self.steps(&[Is(","), Is("{")]) {
            return Ok(false);
        }
        if self.skip() == b'e' && !self.steps(&[Is("enumerable"), Is(":"), Is("true"), Is(",")]) {
            return Ok(false);
        }
        if self.skip() == b'v' {
            if self.steps(&[Is("value"), Is(":")]) {
                self.export(name);
            }
            return Ok(false);
        }
        if !self.getter() || !self.steps(&[Is("return"), Name]) {
            return Ok(false);
        }
        match self.skip() {
            b'.' => {
                if !self.steps(&[Is("."), Name]) {
                    return Ok(false);
                }
            }
            b'[' => {
                self.at += 1;
                if !matches!(self.skip(), b'\'' | b'"') {
                    return Ok(false);
                }
                self.string()?;
                if !self.steps(&[Is("]")]) {
                    return Ok(false);
                }
            }
            _ => {}
        }
        if !self.steps(&[May(";"), Is("}"), May(","), Is("}")]) || self.skip() != b')' {
            return Ok(false);
        }
        self.export(name);
        Ok(true)
    }

    /// `get() {`, `get: function () {` or `get: function name() {`.
    fn getter(&mut self) -> bool {
        if !self.steps(&[Is("get")]) {
            return false;
        }
        if self.skip() == b':' {
            if !self.steps(&[Is(":"), Is("function")]) {
                return false;
            }
            let end = self.at;
            if self.skip() != b'(' && (self.at == end || self.name().is_none()) {
                return false;
            }
        }
        self.steps(&[Is("("), Is(")"), Is("{")])
    }

    /// The form behind `Object.keys`: the loops of Babel and TypeScript that export each name of a
    /// module but `default`:
    ///
    /// ```text
    ///  (m).forEach(function (k) {
    ///    if (k === "default" || k === "__esModule") return;
    ///    if (Object.prototype.hasOwnProperty.call(names, k)) return;      Babel, or not there
    ///    if (k in exports && exports[k] === m[k]) return;                 or not there
    ///    exports[k] = m[k];     or  Object.defineProperty(exports, k, { enumerable: true, get .. });
    ///  })
    ///  (m).forEach(function (k) { if (k !== 'default' && !exports.hasOwnProperty(k)) exports[k] = m[k]; })
    /// ```
    ///
    /// True: it matched, and `m` is no `var m = require('x')`. `end`: where the scan goes on else.
    fn copy_keys(&mut self, end: &mut usize) -> Result<bool, Refused> {
        if !self.steps(&[Is("(")]) {
            return Ok(false);
        }
        self.skip();
        let Some(m) = self.name() else {
            return Ok(false);
        };
        if self.skip() != b')' {
            return Ok(false);
        }
        *end = self.at;
        self.at += 1;
        if !self.steps(&[Is("."), Is("forEach")]) {
            return Ok(false);
        }
        self.skip();
        *end = self.at - 1;
        if !self.steps(&[Is("("), Is("function"), Is("(")]) {
            return Ok(false);
        }
        self.skip();
        let Some(k) = self.name() else {
            return Ok(false);
        };
        if !self.steps(&[Is(")"), Is("{"), Is("if"), Is("("), Is(k)])
            || !(if self.skip() == b'=' {
                self.skip_rest(m, k)
            } else {
                self.skip_default(k)
            })
            || !self.copy(m, k)
            || !self.steps(&[Is("}")])
            || self.skip() != b')'
        {
            return Ok(false);
        }
        if let Some(i) = self.bindings.iter().position(|(id, _)| *id == m) {
            let specifier = self.bindings.get(i).map_or("", |b| b.1);
            self.reexport(specifier);
            return Ok(false);
        }
        Ok(true)
    }

    /// `=== "default" || k === "__esModule") return;`, then the 2 other tests of Babel.
    fn skip_rest(&mut self, m: &str, k: &str) -> bool {
        let first = [
            Is("==="),
            Quoted("default"),
            Is("||"),
            Is(k),
            Is("==="),
            Quoted("__esModule"),
            Is(")"),
            Is("return"),
            May(";"),
        ];
        if !self.steps(&first) {
            return false;
        }
        self.skip();
        if !self.has(self.at, "if") {
            return true;
        }
        if !self.steps(&[Is("if"), Is("(")]) {
            return false;
        }
        let inner = self.at;
        if self.has_own_call(k) {
            if !self.steps(&[Is(")"), Is("return"), May(";")]) {
                return false;
            }
            self.skip();
            if !self.has(self.at, "if") {
                return true;
            }
            if !self.steps(&[Is("if"), Is("(")]) {
                return false;
            }
            // Odd: no blank can stand here.
            if !self.has(self.at, k) {
                return false;
            }
        } else {
            self.at = inner;
            if !self.has(self.at, k) {
                return false;
            }
        }
        self.steps(&[
            Is(k),
            Is("in "),
            Exports,
            Is("&&"),
            Exports,
            Is("["),
            Is(k),
            Is("]"),
            Is("==="),
            Is(m),
            Is("["),
            Is(k),
            Is("]"),
            Is(")"),
            Is("return"),
            May(";"),
        ])
    }

    /// `!== "default")`, or `!== "default" && !names.hasOwnProperty(k))`.
    fn skip_default(&mut self, k: &str) -> bool {
        if !self.steps(&[Is("!=="), Quoted("default")]) {
            return false;
        }
        if self.skip() == b'&' {
            if !self.steps(&[Is("&&"), Is("!")]) {
                return false;
            }
            self.skip();
            if self.has(self.at, "Object.") {
                if !self.has_own_call(k) {
                    return false;
                }
            } else if self.name().is_some()
                && !self.steps(&[Is("."), Is("hasOwnProperty"), Is("("), Is(k), Is(")")])
            {
                return false;
            }
        }
        self.steps(&[Is(")")])
    }

    /// `Object.hasOwnProperty.call(names, k)`, also with `prototype`.
    fn has_own_call(&mut self, k: &str) -> bool {
        if !self.steps(&[Is("Object"), Is(".")]) {
            return false;
        }
        if self.skip() == b'p' && !self.steps(&[Is("prototype"), Is(".")]) {
            return false;
        }
        self.steps(&[
            Is("hasOwnProperty"),
            Is("."),
            Is("call"),
            Is("("),
            Name,
            Is(","),
            Is(k),
            Is(")"),
        ])
    }

    /// `exports[k] = m[k];` or `Object.defineProperty(exports, k, { enumerable: true, get: function ()
    /// { return m[k]; } });`.
    fn copy(&mut self, m: &str, k: &str) -> bool {
        let read = [Is(m), Is("["), Is(k), Is("]"), May(";")];
        if self.steps(&[Exports]) {
            return self.steps(&[Is("["), Is(k), Is("]"), Is("=")]) && self.steps(&read);
        }
        let head = [
            Is("Object"),
            Is("."),
            Is("defineProperty"),
            Is("("),
            Exports,
            Is(","),
            Is(k),
            Is(","),
            Is("{"),
            Is("enumerable"),
            Is(":"),
            Is("true"),
            Is(","),
        ];
        self.steps(&head)
            && self.getter()
            && self.steps(&[Is("return")])
            && self.steps(&read)
            && self.steps(&[Is("}"), May(","), Is("}"), Is(")"), May(";")])
    }

    /// `var id =` before the `require` at `from`: notes it.
    fn bind(&mut self, from: usize) {
        let blanks = |s: &Self, mut i: usize| {
            while i > 0 && s.byte(i) == b' ' {
                i -= 1;
            }
            i
        };
        let Some(i) = from.checked_sub(1) else { return };
        let i = blanks(self, i);
        if self.byte(i) != b'=' || i == 0 {
            return;
        }
        let end = blanks(self, i - 1);
        let mut i = end;
        while i > 0 && in_name(self.byte(i)) {
            i -= 1;
        }
        if i == end || !starts_name(self.byte(i + 1)) || self.byte(i) != b' ' {
            return;
        }
        let id = self.slice(i + 1, end + 1);
        let end = blanks(self, i) + 1;
        let declared = ["var", "let", "const"];
        if declared.iter().any(|word| self.ends_with(end, word))
            && self.bindings.len() < MAX_BINDINGS
        {
            self.bindings.push((id, self.specifier));
        }
    }

    // ---- the names ---------------------------------------------------------------------------------

    fn export(&mut self, name: &str) {
        if let Some(name) = text_of(name)
            && !self.seen.contains(&name)
        {
            self.seen.insert(name.clone());
            self.exports.push(name);
        }
    }

    fn reexport(&mut self, specifier: &str) {
        self.reexports.extend(text_of(specifier));
    }

    // ---- the text ----------------------------------------------------------------------------------

    /// Opens a bracket behind the token that ends before `before`.
    fn push(&mut self, before: usize, class: Option<bool>) -> Result<(), Refused> {
        if self.depth == MAX_DEPTH {
            return Err(Refused);
        }
        if self.open.len() <= self.depth {
            self.open.resize(self.depth + 1, Open::default());
        }
        if let Some(open) = self.open.get_mut(self.depth) {
            open.before = before;
            open.class = class.unwrap_or(open.class);
        }
        self.depth += 1;
        Ok(())
    }

    /// A `/` that starts no comment: does it start a RegExp? By the token before it, and for a bracket
    /// by the token before its other end.
    fn starts_regexp(&self) -> bool {
        let Some(last) = self.last.checked_sub(1) else {
            return true;
        };
        let twice = |b: u8| last > 0 && self.byte(last - 1) == b;
        let open = self.open.get(self.depth).copied().unwrap_or_default();
        let after = |words: &[&str]| words.iter().any(|w| self.ends_with(open.before, w));
        match self.byte(last) {
            0 => true,
            b'.' => last == 0 || !self.byte(last - 1).is_ascii_digit(),
            b'+' => !twice(b'+'),
            b'-' => !twice(b'-'),
            b')' => after(&["while", "for", "if"]),
            b'}' => {
                open.class
                    || after(&["catch", "finally", "else"])
                    || match open.before.checked_sub(1) {
                        None => true,
                        Some(i) => match self.byte(i) {
                            b';' | b')' => true,
                            b'>' => i > 0 && self.byte(i - 1) == b'=',
                            _ => false,
                        },
                    }
            }
            b'/' => self.divided,
            b']' => false,
            b if is_punctuator(b) => true,
            b if b.is_ascii_lowercase() => BEFORE_EXPRESSION
                .iter()
                .any(|word| self.ends_with(last + 1, word)),
            _ => false,
        }
    }

    /// `import` at the top level: `import(..)` and `import.x` are fine in CommonJS.
    fn import(&mut self) -> Result<(), Refused> {
        let from = self.at;
        self.at += 6;
        match self.skip() {
            b'(' => self.push(from + 1, None),
            b'.' => {
                self.at += 1;
                self.skip();
                let meta = self.has(self.at, "meta") && !in_name(self.byte(self.at + 4));
                if meta { Err(Refused) } else { Ok(()) }
            }
            b'"' | b'\'' | b'{' | b'*' => Err(Refused),
            // `imports` and the like.
            _ if self.at == from + 6 => Ok(()),
            _ => Err(Refused),
        }
    }

    /// `export` at the top level.
    fn export_statement(&mut self) -> Result<(), Refused> {
        let end = self.at + 6;
        self.at = end;
        let next = self.skip();
        if self.at == end && !is_punctuator(next) {
            return Ok(());
        }
        Err(Refused)
    }

    /// `_interopRequireWildcard(require('x'))`, `__export(require('x'))` and `__exportStar(..)` at the
    /// top level, also behind a dot (`tslib.__exportStar`).
    fn helper(&mut self) -> Result<(), Refused> {
        let from = self.at;
        if !self.starts_word(from) && self.byte(from - 1) != b'.' {
            return Ok(());
        }
        if self.has(from, "_interopRequireWildcard") && from + 23 < self.s.len() {
            self.at += 23;
            if self.now() == b'(' {
                self.at += 1;
                self.push(self.last, None)?;
                if self.require(Require::Bound)? {
                    self.at -= 1;
                    if self.starts_word(from) {
                        self.bind(from);
                    }
                }
            }
        } else if self.has(from, "__export") && from + 8 < self.s.len() {
            self.at += 8;
            if self.has(self.at, "Star") && self.at + 4 < self.s.len() {
                self.at += 4;
            }
            if self.now() == b'(' {
                self.push(self.last, None)?;
                if self.byte(self.at + 1) == b'r' {
                    self.at += 1;
                    if self.require(Require::Export)? {
                        self.at -= 1;
                    }
                }
            }
        }
        Ok(())
    }

    /// One token at the byte `b`; it ends at the last byte of the token (or of the form).
    fn token(&mut self, b: u8) -> Result<(), Refused> {
        let from = self.at;
        let end = self.s.len();
        if self.depth == 0 {
            match b {
                b'i' => {
                    if self.has(from, "import") && from + 6 < end && self.starts_word(from) {
                        self.import()?;
                    }
                    return Ok(());
                }
                b'r' => {
                    if self.require(Require::Bound)? {
                        self.at -= 1;
                        if self.starts_word(from) {
                            self.bind(from);
                        }
                    }
                    return Ok(());
                }
                b'_' => return self.helper(),
                _ => {}
            }
        }
        match b {
            b'e' if self.has(from, "export") && from + 6 < end && self.starts_word(from) => {
                if self.byte(from + 6) == b's' && from + 7 < end {
                    self.exports_dot(false)?;
                } else if self.depth == 0 {
                    self.export_statement()?;
                }
            }
            b'c' if self.has(from, "class")
                && is_blank(self.byte(from + 5))
                && self.starts_word(from) =>
            {
                self.class = true;
            }
            b'm' if self.has(from, "module") && from + 6 < end && self.starts_word(from) => {
                self.module_dot()?;
            }
            b'O' if self.has(from, "Object") && from + 6 < end && self.starts_word(from) => {
                self.object_dot()?;
            }
            b'(' => self.push(self.last, None)?,
            b')' => self.depth = self.depth.checked_sub(1).ok_or(Refused)?,
            b'{' => {
                let class = std::mem::take(&mut self.class);
                self.push(self.last, Some(class))?;
            }
            b'}' => {
                if self.depth == 0 {
                    return Err(Refused);
                }
                if self.templates.last() == Some(&self.depth) {
                    self.templates.pop();
                    self.depth -= 1;
                    return self.template();
                }
                self.depth -= 1;
                if self.templates.last().is_some_and(|d| self.depth < *d) {
                    return Err(Refused);
                }
            }
            b'\'' | b'"' => {
                self.string()?;
                self.at -= 1;
            }
            b'/' => {
                self.divided = !self.starts_regexp();
                if !self.divided {
                    self.regexp()?;
                }
            }
            b'`' => self.template()?,
            _ => {}
        }
        Ok(())
    }

    fn run(&mut self) -> Result<(), Refused> {
        if self.has(0, "#!") {
            self.at = 2;
            self.line_comment();
            self.last = self.at + 1;
        }
        while self.at < self.s.len() {
            match self.now() {
                b if is_blank(b) => self.at += 1,
                b'/' if self.byte(self.at + 1) == b'/' => self.line_comment(),
                b'/' if self.byte(self.at + 1) == b'*' => self.block_comment(),
                b => {
                    let from = self.at;
                    self.token(b)?;
                    if self.at == from && in_name(b) {
                        // The rest of the word starts no form. Odd: at the top level the end of a
                        // name can be a `require`.
                        while in_name(self.byte(self.at + 1))
                            && (self.depth > 0 || self.byte(self.at + 1) != b'r')
                        {
                            self.at += 1;
                        }
                    }
                    self.at += 1;
                    self.last = self.at;
                }
            }
        }
        if self.depth == 0 && self.templates.is_empty() {
            Ok(())
        } else {
            Err(Refused)
        }
    }
}

/// The value of the name or string `raw`, as the text has it; `None`: a bad escape, or a half of a
/// surrogate pair alone (such a name cannot be imported).
pub(super) fn text_of(raw: &str) -> Option<String> {
    let raw = match raw.as_bytes() {
        [b'\'' | b'"', .., _] => raw.get(1..raw.len() - 1)?,
        _ => raw,
    };
    if !raw.contains('\\') {
        return Some(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find('\\') {
        out.push_str(rest.get(..i)?);
        let escape = rest.get(i + 1..)?;
        let c = escape.chars().next()?;
        rest = escape.get(c.len_utf8()..)?;
        out.push(match c {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'v' => '\u{b}',
            '0' => '\0',
            'x' => {
                let n = hex(rest.get(..2)?)?;
                rest = rest.get(2..)?;
                char::from_u32(n)?
            }
            'u' => {
                let braces = rest.starts_with('{');
                let (high, after) = code_unit(rest)?;
                rest = after;
                if (0xD800..0xDC00).contains(&high) {
                    let second = after.strip_prefix("\\u")?;
                    let (low, after) = code_unit(second)?;
                    // Odd: both halves have the same form.
                    if !(0xDC00..0xE000).contains(&low) || second.starts_with('{') != braces {
                        return None;
                    }
                    rest = after;
                    char::from_u32(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00))?
                } else {
                    char::from_u32(high)?
                }
            }
            c => c,
        });
    }
    out.push_str(rest);
    Some(out)
}

/// The number of `XXXX` or `{X..}` (behind `\u`), and the text after it.
fn code_unit(s: &str) -> Option<(u32, &str)> {
    if let Some(s) = s.strip_prefix('{') {
        let (digits, rest) = s.split_once('}')?;
        return Some((hex(digits)?, rest));
    }
    Some((hex(s.get(..4)?)?, s.get(4..)?))
}

/// The number of hex digits; `None` above the last code point.
fn hex(digits: &str) -> Option<u32> {
    let mut n = 0u32;
    for c in digits.chars() {
        n = n * 16 + c.to_digit(16)?;
        if n > 0x10_FFFF {
            return None;
        }
    }
    (!digits.is_empty()).then_some(n)
}
