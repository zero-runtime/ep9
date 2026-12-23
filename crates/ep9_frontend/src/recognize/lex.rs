//! The lexer of the recognizer: bytes to one token at a time, no tree and no text copy.
//!
//! ```text
//! next()          white space and comments, then one token -> kind, start, end, nl
//! next_name()     the same after a `.`: every word is a plain name (no keyword test)
//! regex(start)    the parser wants an operand and the token is `/` or `/=`: read it again as a
//!                 regex literal. The parser asks, so `/` is never a guess
//! template_part() the characters of a template after "`" or after the `}` of a hole
//! ```
//!
//! - One token of lookahead, and nothing after it is read, so `regex` and `template_part` can go
//!   on from the end of the token.
//! - It refuses more than the grammar does ([`Reason`]): a refused text takes the full path. It
//!   never accepts a token that oxc rejects in the same place.
//! - A first error stays ([`Lexer::bad`]), and the token is then [`T::Bad`], which no rule of the
//!   parser takes.

use super::Reason;

/// A token kind. From [`T::Ident`] on: words, which are names after `.` and as property keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum T {
    /// The end of the text.
    End,
    /// An error of the lexer.
    Bad,
    Number,
    Str,
    /// "`": the parser reads the parts.
    Template,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Semi,
    Comma,
    Dot,
    Ellipsis,
    Question,
    Colon,
    /// `=>`.
    Arrow,
    Assign,
    /// Every compound assignment but `/=` and the logical ones (refused).
    OpAssign,
    /// `/=`, or the start of a regex literal.
    SlashAssign,
    Not,
    Tilde,
    PlusPlus,
    MinusMinus,
    // Binary operators ([`PREC`]).
    OrOr,
    AndAnd,
    BitOr,
    BitXor,
    BitAnd,
    /// `==`, `!=`, `===`, `!==`.
    Equality,
    /// `<`, `>`, `<=`, `>=`.
    Relational,
    /// `<<`, `>>`, `>>>`.
    Shift,
    Plus,
    Minus,
    Star,
    /// `/`, or the start of a regex literal.
    Slash,
    Percent,
    Power,
    /// A name that is no keyword (also `eval`, `arguments`, `of`, `get`, `set`, `target`).
    Ident,
    Break,
    Case,
    Catch,
    Class,
    Const,
    Continue,
    Debugger,
    Default,
    Delete,
    Do,
    Else,
    Export,
    Extends,
    False,
    Finally,
    For,
    Function,
    If,
    Import,
    In,
    Instanceof,
    New,
    Null,
    Return,
    Super,
    Switch,
    This,
    Throw,
    True,
    Try,
    Typeof,
    Var,
    Void,
    While,
    With,
    // Words that are names in some sloppy code. The recognizer refuses them as names.
    Async,
    Await,
    Let,
    Static,
    Yield,
    /// `enum`, `implements`, `interface`, `package`, `private`, `protected`, `public`.
    Reserved,
}

impl T {
    /// A name after `.` or as a property key.
    pub(super) fn is_word(self) -> bool {
        self as u8 >= T::Ident as u8
    }
}

/// The binary precedence of each token kind; 0: not a binary operator.
pub(super) static PREC: [u8; 256] = {
    let mut p = [0; 256];
    p[T::OrOr as usize] = 1;
    p[T::AndAnd as usize] = 2;
    p[T::BitOr as usize] = 3;
    p[T::BitXor as usize] = 4;
    p[T::BitAnd as usize] = 5;
    p[T::Equality as usize] = 6;
    p[T::Relational as usize] = 7;
    p[T::In as usize] = 7;
    p[T::Instanceof as usize] = 7;
    p[T::Shift as usize] = 8;
    p[T::Plus as usize] = 9;
    p[T::Minus as usize] = 9;
    p[T::Star as usize] = 10;
    p[T::Slash as usize] = 10;
    p[T::Percent as usize] = 10;
    p[T::Power as usize] = 11;
    p
};

macro_rules! keywords {
    ($($($word:literal)|+ => $kind:ident,)*) => {
        const KEYWORDS: &[&[u8]] = &[$($($word),+),*];

        fn keyword_of(word: &[u8]) -> T {
            match word {
                $($($word)|+ => T::$kind,)*
                _ => T::Ident,
            }
        }
    };
}

keywords! {
    b"break" => Break,
    b"case" => Case,
    b"catch" => Catch,
    b"class" => Class,
    b"const" => Const,
    b"continue" => Continue,
    b"debugger" => Debugger,
    b"default" => Default,
    b"delete" => Delete,
    b"do" => Do,
    b"else" => Else,
    b"export" => Export,
    b"extends" => Extends,
    b"false" => False,
    b"finally" => Finally,
    b"for" => For,
    b"function" => Function,
    b"if" => If,
    b"import" => Import,
    b"in" => In,
    b"instanceof" => Instanceof,
    b"new" => New,
    b"null" => Null,
    b"return" => Return,
    b"super" => Super,
    b"switch" => Switch,
    b"this" => This,
    b"throw" => Throw,
    b"true" => True,
    b"try" => Try,
    b"typeof" => Typeof,
    b"var" => Var,
    b"void" => Void,
    b"while" => While,
    b"with" => With,
    b"async" => Async,
    b"await" => Await,
    b"let" => Let,
    b"static" => Static,
    b"yield" => Yield,
    b"enum" | b"implements" | b"interface" | b"package" | b"private" | b"protected"
        | b"public" => Reserved,
}

/// Bit `n` of entry `b`: a keyword of `n` bytes starts with the byte `b`.
static KEYWORD_LENGTHS: [u16; 256] = {
    let mut lengths = [0; 256];
    let mut i = 0;
    while i < KEYWORDS.len() {
        let word = KEYWORDS[i];
        lengths[word[0] as usize] |= 1 << word.len();
        i += 1;
    }
    lengths
};

/// Classes of a byte ([`CLASS`]).
const ID_START: u8 = 1 << 0;
const ID_PART: u8 = 1 << 1;
const DIGIT: u8 = 1 << 2;
const HEX: u8 = 1 << 3;
/// The end of a run of plain characters in a string and in a template.
const STRING_STOP: u8 = 1 << 4;
const TEMPLATE_STOP: u8 = 1 << 5;
/// The same in a comment: a line end, `*` and the first byte of U+2028 and U+2029.
const COMMENT_STOP: u8 = 1 << 6;

static CLASS: [u8; 256] = {
    let mut class = [0; 256];
    let mut i = 0;
    while i < 256 {
        let b = i as u8;
        let mut c = 0;
        if b.is_ascii_alphabetic() || matches!(b, b'$' | b'_') {
            c |= ID_START | ID_PART;
        }
        if b.is_ascii_digit() {
            c |= DIGIT | ID_PART;
        }
        if b.is_ascii_hexdigit() {
            c |= HEX;
        }
        if matches!(b, b'\\' | b'\n' | b'\r' | b'\'' | b'"') {
            c |= STRING_STOP;
        }
        if matches!(b, b'\\' | b'$' | b'`') {
            c |= TEMPLATE_STOP;
        }
        if matches!(b, b'\n' | b'\r' | b'*' | 0xE2) {
            c |= COMMENT_STOP;
        }
        class[i] = c;
        i += 1;
    }
    class
};

#[inline(always)]
fn is(byte: u8, class: u8) -> bool {
    CLASS[usize::from(byte)] & class != 0
}

/// What ended a template part.
pub(super) enum TemplatePart {
    /// The closing "`".
    Tail,
    /// `${`: an expression comes, then `}`.
    Hole,
    /// An error ([`Lexer::bad`]).
    Bad,
}

pub(super) struct Lexer<'s> {
    src: &'s [u8],
    /// The end of the current token: nothing after it is read.
    pos: usize,
    /// The current token.
    pub(super) kind: T,
    pub(super) start: u32,
    /// A line end stands between the last token and this one.
    pub(super) nl: bool,
    /// The end of the token before the current one.
    pub(super) prev_end: u32,
    /// The first error.
    pub(super) bad: Option<(Reason, u32)>,
}

impl<'s> Lexer<'s> {
    /// The lexer at the start of `text` (shorter than 2^31 bytes): call [`Lexer::next`] first.
    pub(super) fn new(text: &'s str) -> Self {
        Self {
            src: text.as_bytes(),
            pos: 0,
            kind: T::Bad,
            start: 0,
            nl: false,
            prev_end: 0,
            bad: None,
        }
    }

    /// The byte at `i`; 0 after the end (a NUL in the text is an error in every place that asks).
    #[inline(always)]
    fn at(&self, i: usize) -> u8 {
        self.src.get(i).copied().unwrap_or(0)
    }

    /// The end of the current token.
    #[inline(always)]
    pub(super) fn end(&self) -> u32 {
        self.pos as u32
    }

    /// The text of the current token.
    #[inline(always)]
    pub(super) fn text(&self) -> &'s [u8] {
        &self.src[self.start as usize..self.pos]
    }

    #[cold]
    #[inline(never)]
    fn fail(&mut self, why: Reason, at: usize) {
        if self.bad.is_none() {
            self.bad = Some((why, at as u32));
        }
        self.kind = T::Bad;
    }

    /// Reads the next token.
    pub(super) fn next(&mut self) {
        self.prev_end = self.pos as u32;
        self.nl = false;
        let mut p = self.pos;
        loop {
            let b = self.at(p);
            let (kind, len) = match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'$' | b'_' => return self.word(p),
                b' ' | b'\t' | 0x0B | 0x0C => {
                    p += 1;
                    continue;
                }
                b'\n' | b'\r' => {
                    self.nl = true;
                    p += 1;
                    continue;
                }
                b'.' => match self.at(p + 1) {
                    b'0'..=b'9' => return self.number(p),
                    b'.' if self.at(p + 2) == b'.' => (T::Ellipsis, 3),
                    _ => (T::Dot, 1),
                },
                b'(' => (T::LParen, 1),
                b')' => (T::RParen, 1),
                b'{' => (T::LBrace, 1),
                b'}' => (T::RBrace, 1),
                b'[' => (T::LBracket, 1),
                b']' => (T::RBracket, 1),
                b';' => (T::Semi, 1),
                b',' => (T::Comma, 1),
                b':' => (T::Colon, 1),
                b'~' => (T::Tilde, 1),
                b'`' => (T::Template, 1),
                b'"' | b'\'' => return self.string(p, b),
                b'0'..=b'9' => return self.number(p),
                b'=' => match (self.at(p + 1), self.at(p + 2)) {
                    (b'=', b'=') => (T::Equality, 3),
                    (b'=', _) => (T::Equality, 2),
                    (b'>', _) => (T::Arrow, 2),
                    _ => (T::Assign, 1),
                },
                b'!' => match (self.at(p + 1), self.at(p + 2)) {
                    (b'=', b'=') => (T::Equality, 3),
                    (b'=', _) => (T::Equality, 2),
                    _ => (T::Not, 1),
                },
                b'+' => match self.at(p + 1) {
                    b'+' => (T::PlusPlus, 2),
                    b'=' => (T::OpAssign, 2),
                    _ => (T::Plus, 1),
                },
                b'-' => match self.at(p + 1) {
                    // `-->` is a comment at the start of a line only; in `i-->0` it is 2 tokens.
                    b'-' if self.at(p + 2) == b'>' && (self.nl || self.prev_end == 0) => {
                        return self.fail(Reason::HtmlComment, p);
                    }
                    b'-' => (T::MinusMinus, 2),
                    b'=' => (T::OpAssign, 2),
                    _ => (T::Minus, 1),
                },
                b'*' => match (self.at(p + 1), self.at(p + 2)) {
                    (b'*', b'=') => (T::OpAssign, 3),
                    (b'*', _) => (T::Power, 2),
                    (b'=', _) => (T::OpAssign, 2),
                    _ => (T::Star, 1),
                },
                b'%' => self.or_assign(p + 1, T::Percent, 1),
                b'^' => self.or_assign(p + 1, T::BitXor, 1),
                b'&' => match (self.at(p + 1), self.at(p + 2)) {
                    (b'&', b'=') => return self.fail(Reason::LogicalAssign, p),
                    (b'&', _) => (T::AndAnd, 2),
                    (b'=', _) => (T::OpAssign, 2),
                    _ => (T::BitAnd, 1),
                },
                b'|' => match (self.at(p + 1), self.at(p + 2)) {
                    (b'|', b'=') => return self.fail(Reason::LogicalAssign, p),
                    (b'|', _) => (T::OrOr, 2),
                    (b'=', _) => (T::OpAssign, 2),
                    _ => (T::BitOr, 1),
                },
                b'<' => match (self.at(p + 1), self.at(p + 2)) {
                    (b'!', b'-') if self.at(p + 3) == b'-' => {
                        return self.fail(Reason::HtmlComment, p);
                    }
                    (b'<', _) => self.or_assign(p + 2, T::Shift, 2),
                    (b'=', _) => (T::Relational, 2),
                    _ => (T::Relational, 1),
                },
                b'>' => match (self.at(p + 1), self.at(p + 2)) {
                    (b'>', b'>') => self.or_assign(p + 3, T::Shift, 3),
                    (b'>', _) => self.or_assign(p + 2, T::Shift, 2),
                    (b'=', _) => (T::Relational, 2),
                    _ => (T::Relational, 1),
                },
                b'?' => match self.at(p + 1) {
                    b'.' if !is(self.at(p + 2), DIGIT) => {
                        return self.fail(Reason::OptionalChain, p);
                    }
                    b'?' if self.at(p + 2) == b'=' => return self.fail(Reason::LogicalAssign, p),
                    b'?' => return self.fail(Reason::Nullish, p),
                    _ => (T::Question, 1),
                },
                b'/' => match self.at(p + 1) {
                    b'/' | b'*' => match self.comment(p) {
                        Some(end) => {
                            p = end;
                            continue;
                        }
                        None => return,
                    },
                    b'=' => (T::SlashAssign, 2),
                    _ => (T::Slash, 1),
                },
                0 if p >= self.src.len() => {
                    // The end stays the end: `p` can be after trailing white space only.
                    p = self.src.len();
                    (T::End, 0)
                }
                b'#' if p == 0 => return self.fail(Reason::Hashbang, p),
                b'#' => return self.fail(Reason::PrivateName, p),
                b'\\' => return self.fail(Reason::IdentifierEscape, p),
                0x80.. => return self.fail(Reason::NonAscii, p),
                _ => return self.fail(Reason::Lex, p),
            };
            self.kind = kind;
            self.start = p as u32;
            self.pos = p + len;
            return;
        }
    }

    /// `kind` of `len` bytes, or its compound assignment when a `=` stands at `i`.
    #[inline(always)]
    fn or_assign(&self, i: usize, kind: T, len: usize) -> (T, usize) {
        if self.at(i) == b'=' {
            (T::OpAssign, len + 1)
        } else {
            (kind, len)
        }
    }

    /// The end of the word at `p`, or `None` with an error: the word goes on with a byte that
    /// this lexer refuses.
    #[inline(always)]
    fn word_end(&mut self, p: usize) -> Option<usize> {
        let mut e = p + 1;
        while is(self.at(e), ID_PART) {
            e += 1;
        }
        let after = self.at(e);
        if after == b'\\' || after >= 0x80 {
            let why = if after == b'\\' {
                Reason::IdentifierEscape
            } else {
                Reason::NonAscii
            };
            self.fail(why, e);
            return None;
        }
        Some(e)
    }

    #[inline(always)]
    fn word(&mut self, p: usize) {
        let Some(e) = self.word_end(p) else {
            return;
        };
        self.start = p as u32;
        self.pos = e;
        let word = &self.src[p..e];
        let lengths = KEYWORD_LENGTHS[usize::from(word[0])];
        self.kind = if word.len() < 16 && lengths >> word.len() & 1 != 0 {
            keyword_of(word)
        } else {
            T::Ident
        };
    }

    /// The token after a `.`: a word is [`T::Ident`], keyword or not. Anything else is an error
    /// for the parser.
    pub(super) fn next_name(&mut self) {
        let p = self.pos;
        if is(self.at(p), ID_START) {
            if let Some(e) = self.word_end(p) {
                self.prev_end = p as u32;
                self.nl = false;
                self.start = p as u32;
                self.pos = e;
                self.kind = T::Ident;
            }
            return;
        }
        self.next();
        if self.kind.is_word() {
            self.kind = T::Ident;
        }
    }

    /// The end of the comment at `p`; `None` with an error.
    fn comment(&mut self, p: usize) -> Option<usize> {
        let block = self.at(p + 1) == b'*';
        let mut i = p + 2;
        loop {
            let Some(&b) = self.src.get(i) else {
                if block {
                    self.fail(Reason::Lex, p);
                    return None;
                }
                return Some(i);
            };
            if !is(b, COMMENT_STOP) {
                i += 1;
                continue;
            }
            match b {
                b'\n' | b'\r' if block => self.nl = true,
                b'\n' | b'\r' => return Some(i),
                b'*' if block && self.at(i + 1) == b'/' => return Some(i + 2),
                0xE2 if self.line_separator(i) => {
                    self.fail(Reason::NonAscii, i);
                    return None;
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// U+2028 or U+2029 stands at `i`.
    fn line_separator(&self, i: usize) -> bool {
        self.at(i) == 0xE2 && self.at(i + 1) == 0x80 && matches!(self.at(i + 2), 0xA8 | 0xA9)
    }

    fn string(&mut self, p: usize, quote: u8) {
        let mut i = p + 1;
        loop {
            while self.src.get(i).is_some_and(|&b| !is(b, STRING_STOP)) {
                i += 1;
            }
            match self.src.get(i) {
                Some(b'\\') => match self.escape(i, Reason::Lex) {
                    Some(next) => i = next,
                    None => return,
                },
                Some(&b) if b == quote => break,
                Some(b'\'' | b'"') => i += 1,
                _ => return self.fail(Reason::Lex, i),
            }
        }
        self.kind = T::Str;
        self.start = p as u32;
        self.pos = i + 1;
    }

    /// The end of the escape sequence at `i` (a `\` of a string or a template), or `None` with
    /// the error `why`: a bad escape. A legacy octal escape is always an error.
    fn escape(&mut self, i: usize, why: Reason) -> Option<usize> {
        let hex = |l: &Self, from: usize, n: usize| (from..from + n).all(|k| is(l.at(k), HEX));
        let end = match self.src.get(i + 1) {
            None => None,
            Some(b'0'..=b'9') if self.at(i + 1) != b'0' || is(self.at(i + 2), DIGIT) => {
                self.fail(Reason::LegacyOctal, i);
                return None;
            }
            // A line continuation: `\` CR LF is one.
            Some(b'\r') if self.at(i + 2) == b'\n' => Some(i + 3),
            Some(b'x') => hex(self, i + 2, 2).then_some(i + 4),
            Some(b'u') if self.at(i + 2) == b'{' => self.code_point(i + 3),
            Some(b'u') => hex(self, i + 2, 4).then_some(i + 6),
            // The first byte of any other character; the bytes after it are plain ones.
            Some(_) => Some(i + 2),
        };
        if end.is_none() {
            self.fail(why, i);
        }
        end
    }

    /// The end of `<hex digits>}` at `i`, when the value is a code point.
    fn code_point(&self, i: usize) -> Option<usize> {
        let mut value = 0u32;
        let mut k = i;
        while is(self.at(k), HEX) {
            let digit = char::from(self.at(k)).to_digit(16)?;
            value = (value << 4 | digit).min(0x11_0000);
            k += 1;
        }
        (k > i && value <= 0x10_FFFF && self.at(k) == b'}').then_some(k + 1)
    }

    /// The characters of a template from the end of the current token on ("`" or the `}` of a
    /// hole). After [`TemplatePart::Tail`] and [`TemplatePart::Hole`] call [`Lexer::next`].
    pub(super) fn template_part(&mut self) -> TemplatePart {
        let mut i = self.pos;
        loop {
            while self.src.get(i).is_some_and(|&b| !is(b, TEMPLATE_STOP)) {
                i += 1;
            }
            match self.src.get(i) {
                Some(b'`') => {
                    self.pos = i + 1;
                    return TemplatePart::Tail;
                }
                Some(b'$') if self.at(i + 1) == b'{' => {
                    self.pos = i + 2;
                    return TemplatePart::Hole;
                }
                Some(b'$') => i += 1,
                Some(b'\\') => match self.escape(i, Reason::TemplateEscape) {
                    Some(next) => i = next,
                    None => return TemplatePart::Bad,
                },
                _ => {
                    self.fail(Reason::Lex, i);
                    return TemplatePart::Bad;
                }
            }
        }
    }

    /// Reads the current token (`/` or `/=`) again as a regex literal, body and flags. False: an
    /// error. The caller checks the pattern and the flags.
    pub(super) fn regex(&mut self) -> bool {
        let start = self.start as usize;
        let mut i = start + 1;
        let mut class = false;
        loop {
            match self.src.get(i) {
                Some(b'/') if !class => break,
                Some(b'[') => class = true,
                Some(b']') => class = false,
                Some(b'\\') => i += 1,
                Some(_) => {}
                None => {
                    self.fail(Reason::Lex, start);
                    return false;
                }
            }
            // The byte itself, or the byte after the `\`.
            if matches!(self.at(i), b'\n' | b'\r') || self.line_separator(i) {
                self.fail(Reason::Lex, i);
                return false;
            }
            i += 1;
        }
        i += 1;
        while is(self.at(i), ID_PART) {
            i += 1;
        }
        if self.at(i) == b'\\' || self.at(i) >= 0x80 {
            self.fail(Reason::Lex, i);
            return false;
        }
        self.pos = i;
        true
    }

    fn number(&mut self, p: usize) {
        let digits = |l: &Self, mut i: usize, class: u8| {
            while is(l.at(i), class) {
                i += 1;
            }
            i
        };
        let mut i = p;
        let radix = match self.at(p + 1) {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 10,
        };
        if self.at(p) == b'0' && radix != 10 {
            i += 2;
            while char::from(self.at(i)).is_digit(radix) {
                i += 1;
            }
            if i == p + 2 {
                return self.fail(Reason::Lex, p);
            }
        } else {
            if self.at(p) == b'0' && is(self.at(p + 1), DIGIT) {
                return self.fail(Reason::LegacyOctal, p);
            }
            i = digits(self, i, DIGIT);
            if self.at(i) == b'.' {
                i = digits(self, i + 1, DIGIT);
            }
            if matches!(self.at(i), b'e' | b'E') {
                let sign = usize::from(matches!(self.at(i + 1), b'+' | b'-'));
                let from = i + 1 + sign;
                i = digits(self, from, DIGIT);
                if i == from {
                    return self.fail(Reason::Lex, p);
                }
            }
        }
        let after = self.at(i);
        if is(after, ID_PART) || after == b'\\' || after >= 0x80 {
            let why = match after {
                b'n' => Reason::BigInt,
                b'_' => Reason::Separator,
                0x80.. => Reason::NonAscii,
                _ => Reason::Lex,
            };
            return self.fail(why, i);
        }
        self.kind = T::Number;
        self.start = p as u32;
        self.pos = i;
    }

    /// The byte offset of the first byte from `i` on that is no space, tab or line end.
    fn skip_blank(&self, mut i: usize) -> usize {
        while matches!(self.at(i), b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        i
    }

    /// `=>` follows the current token in the same line. False also with a comment before it: then
    /// the parser finds the `=>` where no rule takes it.
    #[inline(always)]
    pub(super) fn arrow_follows(&self) -> bool {
        let mut i = self.pos;
        while self.at(i) == b' ' {
            i += 1;
        }
        self.at(i) == b'=' && self.at(i + 1) == b'>'
    }

    /// `:` follows the current token (false with a comment before it, as above).
    #[inline(always)]
    pub(super) fn colon_follows(&self) -> bool {
        self.at(self.skip_blank(self.pos)) == b':'
    }
}

/// Finds the arrow functions with a parameter list before the parser reads the `(`: the parser
/// then knows that names in it are parameters.
///
/// It reads bytes, not tokens, and it guesses if a `/` starts a regex. A wrong answer never
/// accepts a text: the parser reads the list by the grammar of the answer, and then finds a `=>`
/// that no rule takes, or none where one must be.
#[derive(Default)]
pub(super) struct ArrowScan {
    /// The `(` of every arrow parameter list before `to`, in order.
    heads: Vec<u32>,
    /// Every `(` before this offset (inside a scanned list) has its answer in `heads`. So each
    /// byte is read once in all.
    to: usize,
    open: Vec<(u8, u32)>,
}

impl ArrowScan {
    /// No `(` before the offset `to` starts arrow parameters.
    pub(super) fn after(to: u32) -> Self {
        Self {
            to: to as usize,
            ..Self::default()
        }
    }

    /// The current token of `l`, a `(`, starts arrow parameters (a guess, see above).
    pub(super) fn is_head(&mut self, l: &Lexer<'_>) -> bool {
        let open = l.start as usize;
        if open < self.to {
            return self.heads.binary_search(&l.start).is_ok();
        }
        // The common lists that are no parameters: `(` and then an operator, a call, a member...
        let i = l.skip_blank(open + 1);
        let b = l.at(i);
        let maybe = match b {
            b')' | b'{' | b'[' | b'.' | b'/' => true,
            _ if is(b, ID_START) => {
                let mut e = i;
                while is(l.at(e), ID_PART) {
                    e += 1;
                }
                let e = l.skip_blank(e);
                match l.at(e) {
                    b',' | b')' | b'/' => true,
                    b'=' => l.at(e + 1) != b'=',
                    _ => false,
                }
            }
            _ => false,
        };
        if !maybe {
            return false;
        }
        self.scan(l, open);
        self.heads.binary_search(&l.start).is_ok()
    }

    /// Reads from the `(` at `from` to its `)`.
    fn scan(&mut self, l: &Lexer<'_>, from: usize) {
        let first = self.heads.len();
        self.open.clear();
        let mut i = from;
        // The last byte that is no white space or comment, and its offset: decides what a `/` is.
        let (mut last, mut last_at) = (b'(', from);
        while i < l.src.len() {
            let b = l.src[i];
            match b {
                b'(' | b'{' | b'[' => self.open.push((b, i as u32)),
                b')' | b']' | b'}' => {
                    let Some((_, at)) = self.open.pop() else {
                        break;
                    };
                    if b == b')' && follows_arrow(l, i + 1) {
                        self.heads.push(at);
                    }
                    if self.open.is_empty() {
                        i += 1;
                        break;
                    }
                    // The `}` of a template hole: the template goes on.
                    if b == b'}' && self.open.last().is_some_and(|&(k, _)| k == b'`') {
                        (i, last) = self.template(l, i + 1);
                        continue;
                    }
                }
                b'"' | b'\'' => {
                    i += 1;
                    while i < l.src.len() && l.src[i] != b && l.src[i] != b'\n' {
                        i += 1 + usize::from(l.src[i] == b'\\');
                    }
                }
                b'`' => {
                    self.open.push((b'`', i as u32));
                    (i, last) = self.template(l, i + 1);
                    continue;
                }
                b'/' => match l.at(i + 1) {
                    b'/' => {
                        while i < l.src.len() && !matches!(l.src[i], b'\n' | b'\r') {
                            i += 1;
                        }
                        continue;
                    }
                    b'*' => {
                        i += 2;
                        while i < l.src.len() && !(l.src[i] == b'*' && l.at(i + 1) == b'/') {
                            i += 1;
                        }
                        i += 2;
                        continue;
                    }
                    _ if starts_regex(l, last, last_at) => {
                        let mut class = false;
                        i += 1;
                        while i < l.src.len() && l.src[i] != b'\n' && (class || l.src[i] != b'/') {
                            match l.src[i] {
                                b'[' => class = true,
                                b']' => class = false,
                                b'\\' => i += 1,
                                _ => {}
                            }
                            i += 1;
                        }
                        last = b')';
                        i += 1;
                        continue;
                    }
                    _ => {}
                },
                b' ' | b'\t' | b'\n' | b'\r' => {
                    i += 1;
                    continue;
                }
                _ => {}
            }
            (last, last_at) = (b, i);
            i += 1;
        }
        self.to = i.min(l.src.len());
        self.heads[first..].sort_unstable();
    }

    /// Reads the characters of a template from `i` on, to after its "`" (then its entry leaves
    /// `open`) or to after a `${` (then a `{` entry is on top). With what a `/` there comes
    /// after: an operand or an open bracket.
    fn template(&mut self, l: &Lexer<'_>, mut i: usize) -> (usize, u8) {
        while i < l.src.len() {
            match l.src[i] {
                b'\\' => i += 1,
                b'`' => {
                    self.open.pop();
                    return (i + 1, b')');
                }
                b'$' if l.at(i + 1) == b'{' => {
                    self.open.push((b'{', i as u32));
                    return (i + 2, b'(');
                }
                _ => {}
            }
            i += 1;
        }
        (i, b')')
    }
}

/// A `/` after the byte `last` at `at` starts a regex literal (a guess: [`ArrowScan`]).
fn starts_regex(l: &Lexer<'_>, last: u8, at: usize) -> bool {
    if is(last, ID_PART) {
        const BEFORE: [&[u8]; 8] = [
            b"return", b"typeof", b"case", b"in", b"of", b"void", b"delete", b"else",
        ];
        let text = &l.src[..=at];
        let word = text.iter().rev().take_while(|&&b| is(b, ID_PART)).take(8);
        let word = &text[text.len() - word.count()..];
        return BEFORE.contains(&word);
    }
    !matches!(last, b')' | b']' | b'}' | b'"' | b'\'')
}

/// `=>` comes at `i`, after white space and comments.
fn follows_arrow(l: &Lexer<'_>, mut i: usize) -> bool {
    loop {
        i = l.skip_blank(i);
        if l.at(i) == b'/' && l.at(i + 1) == b'*' {
            i += 2;
            while i < l.src.len() && !(l.src[i] == b'*' && l.at(i + 1) == b'/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        return l.at(i) == b'=' && l.at(i + 1) == b'>';
    }
}
