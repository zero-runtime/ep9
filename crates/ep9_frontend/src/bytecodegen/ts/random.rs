//! Random programs with random types in them, against the same program without the types.
//!
//! ```text
//! a seed ─► Gen writes one program into two texts of the same length
//!             ts:  let v: Array<T1> = (f<string>(v)! as number)
//!             js:  let v            = (f        (v)            )
//!           the text of the TypeScript unit is `js`, and the unit is the JavaScript unit of `js`
//! ```
//!
//! In half of the programs the names are not ASCII, and other white space or a comment that is not
//! ASCII stands in the gaps between the tokens ([`GAPS`]).

use ep9_bytecode::{CompiledUnit, TsFlags};

use super::text::Cuts;
use super::{check_typescript, compile_typescript};
use crate::{CompileOptions, Goal, SourceOpts, Strictness, compile};

/// The programs of a run. A debug build is about 20 times slower.
const PROGRAMS: u64 = if cfg!(debug_assertions) {
    1_500
} else {
    20_000
};

/// What stands in the place of a space. No line terminator: some gaps cannot have one.
const GAPS: [&str; 8] = [
    " ",
    " ",
    "\u{A0}",
    "\u{3000}",
    "\u{FEFF}",
    "/*\u{E9}*/",
    "/* \u{65E5}\u{672C} \u{1F600} public < ( */",
    " /**/ ",
];

/// The start of each name.
const NAMES: [&str; 5] = ["v", "\u{E9}", "\u{65E5}", "\u{20BB7}", "$\u{E9}"];

struct Gen {
    state: u64,
    /// The gaps are of [`GAPS`].
    gaps: bool,
    prefix: &'static str,
    ts: String,
    js: String,
    /// Deeper than this, only leaves.
    room: u32,
    /// The functions around the place: `yield`, `await`, `return`.
    generator: bool,
    asynchronous: bool,
    function: bool,
    names: u32,
}

impl Gen {
    fn new(seed: u64) -> Self {
        let gaps = seed % 4 > 1;
        let names = if gaps { seed as usize / 4 } else { 0 };
        Self {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            gaps,
            prefix: NAMES[names % NAMES.len()],
            ts: String::new(),
            js: String::new(),
            room: 5,
            generator: false,
            asynchronous: false,
            function: false,
            names: 0,
        }
    }

    /// A number below `n` (xorshift64*).
    fn below(&mut self, n: u64) -> u64 {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        (self.state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    /// `text` with other gaps: in the place of each space, and sometimes in front.
    fn with_gaps(&mut self, text: &str) -> String {
        let mut out = String::new();
        if self.gaps && self.chance(15) {
            out.push_str(GAPS[self.below(GAPS.len() as u64) as usize]);
        }
        let mut quoted = false;
        for c in text.chars() {
            quoted ^= c == '"';
            if self.gaps && c == ' ' && !quoted {
                out.push_str(GAPS[self.below(GAPS.len() as u64) as usize]);
            } else {
                out.push(c);
            }
        }
        out
    }

    /// Text of both programs.
    fn both(&mut self, text: &str) {
        let text = self.with_gaps(text);
        self.ts.push_str(&text);
        self.js.push_str(&text);
    }

    /// Text that only TypeScript has.
    fn only(&mut self, text: &str) {
        let text = self.with_gaps(text);
        self.ts.push_str(&text);
        for c in text.chars() {
            self.js.push_str(match (c, c.len_utf8()) {
                ('\n', _) => "\n",
                (_, 1) => " ",
                (_, 2) => "\u{A0}",
                (_, 3) => "\u{2002}",
                _ => " \u{FEFF}",
            });
        }
    }

    fn name(&mut self) -> String {
        let i = self.below(u64::from(self.names.max(1)) + 2);
        format!("{}{i}", self.prefix)
    }

    fn new_name(&mut self) -> String {
        self.names += 1;
        format!("{}{}", self.prefix, self.names + 1)
    }

    // ---- Types ----

    fn type_text(&mut self, depth: u32) -> String {
        let leaf = depth == 0;
        match self.below(if leaf { 9 } else { 22 }) {
            0 => "number".into(),
            1 => "string".into(),
            2 => "any".into(),
            3 => "\"a:b{\"".into(),
            4 => "typeof v1".into(),
            5 => "a.b.C".into(),
            6 => "-1".into(),
            7 => "`x${string}`".into(),
            8 => "\u{E9}t\u{E9}".into(),
            9 => format!("{}[]", self.type_text(depth - 1)),
            10 => format!(
                "({} | {})",
                self.type_text(depth - 1),
                self.type_text(depth - 1)
            ),
            11 => format!(
                "Map<{}, {}>",
                self.type_text(depth - 1),
                self.type_text(depth - 1)
            ),
            12 => format!(
                "{{ a: {}; b?: {} }}",
                self.type_text(depth - 1),
                self.type_text(0)
            ),
            13 => format!(
                "((x: {}) => {})",
                self.type_text(depth - 1),
                self.type_text(0)
            ),
            14 => format!(
                "[{}, ...{}[]]",
                self.type_text(depth - 1),
                self.type_text(0)
            ),
            15 => format!("({} extends infer U ? U : never)", self.type_text(0)),
            16 => "{ readonly [K in keyof T1]?: T1[K] }".into(),
            17 => format!("{{\n  m<U>(u: U): {};\n}}", self.type_text(depth - 1)),
            18 => "keyof T1".into(),
            19 => format!("import(\"m\").Q<{}>", self.type_text(depth - 1)),
            20 => format!("(new (...a: any[]) => {})", self.type_text(depth - 1)),
            _ => format!("({} & {})", self.type_text(depth - 1), self.type_text(0)),
        }
    }

    fn a_type(&mut self) -> String {
        self.type_text(2)
    }

    /// `: T`, sometimes.
    fn annotation(&mut self) {
        if self.chance(60) {
            let t = self.a_type();
            let space = if self.chance(50) { " " } else { "" };
            self.only(&format!("{space}:{space}{t}"));
        }
    }

    /// `<T, U>`, sometimes.
    fn type_parameters(&mut self) {
        if self.chance(25) {
            // JavaScript has no line break after `async`; the lowering moves the `(`.
            let bound = self.type_text(1).replace('\n', " ");
            self.only(&format!("<T extends {bound}, U = {bound}>"));
        }
    }

    fn type_arguments(&mut self) {
        if self.chance(20) {
            let t = self.type_text(1);
            self.only(&format!("<{t}>"));
        }
    }

    /// A statement of types.
    fn type_statement(&mut self) {
        let t = self.a_type();
        let text = match self.below(8) {
            0 => format!("type T1<Q = 1> = {t};"),
            1 => format!("interface I1 extends A.B<{t}>, C {{ a: {t}; m(): void }}"),
            2 => format!("declare const zz: {t};"),
            3 => format!("declare function ff(a: {t}): {t};"),
            4 => format!("declare class CC<T> {{ a: {t}; constructor(a?: {t}); }}"),
            5 => "declare namespace NN { const a: number; }".into(),
            6 => "declare enum EE { A, B }".into(),
            _ => format!("function v1(a: {t}): void;\n"),
        };
        if text.starts_with("function") {
            // An overload needs its function.
            self.only(&text);
            self.both("function v1(a) { return a }\n");
        } else {
            self.only(&text);
            self.both("\n");
        }
    }

    // ---- Expressions ----

    fn expression(&mut self) {
        if self.room == 0 {
            return self.leaf();
        }
        self.room -= 1;
        match self.below(28) {
            0..=3 => self.leaf(),
            4 => {
                self.both("(");
                self.expression();
                let op = ["+", "-", "*", "<", "===", "|", "&&", "??"][self.below(8) as usize];
                self.both(&format!(" {op} "));
                self.unary();
                self.both(")");
            }
            5..=7 => self.assertion(),
            8 => {
                self.both("(");
                self.unary();
                self.both(")!".trim_end_matches('!'));
                self.only("!");
                self.both(".a");
            }
            9 => {
                let name = self.name();
                self.both(&name);
                self.type_arguments();
                self.arguments();
            }
            10 => {
                self.both("new (");
                self.unary();
                self.both(")");
                self.type_arguments();
                self.arguments();
            }
            11 => self.arrow(),
            12 => self.function_expression(),
            13 => {
                self.both("[");
                self.expression();
                self.both(", ...[");
                self.unary();
                self.both("]]");
            }
            14 => {
                self.both("({ a: ");
                self.expression();
                self.both(", [");
                self.unary();
                self.both("]: 1, m");
                self.type_parameters();
                self.parameters();
                self.annotation();
                self.body(false, false);
                self.both(" })");
            }
            15 => {
                self.both("(");
                self.unary();
                self.both(" ? ");
                self.unary();
                self.both(" : ");
                self.unary();
                self.both(")");
            }
            16 => {
                self.both("`a${");
                self.expression();
                self.both("}b`");
            }
            17 => {
                let name = self.name();
                self.both(&format!("{name}?.a"));
                if self.chance(50) {
                    self.only("!");
                }
                self.both("?.[");
                self.expression();
                self.both("]");
            }
            18 => {
                let name = self.name();
                self.both("(");
                self.both(&name);
                self.both(" = ");
                self.expression();
                self.both(")");
            }
            19 => {
                self.both("(");
                if self.chance(50) {
                    let t = self.type_text(1);
                    let name = self.name();
                    self.both(&format!("{name}.p"));
                    self.only(&format!(" as {t}"));
                } else {
                    let name = self.name();
                    self.both(&name);
                    self.only("!");
                    self.both(".p");
                }
                self.both(")");
                self.both(" ??= ");
                self.leaf();
            }
            24 => {
                self.both("(");
                self.target();
                let operator = [" = ", " += ", " &&= "][self.below(3) as usize];
                self.both(operator);
                self.expression();
                self.both(")");
            }
            25 => {
                self.both("([");
                self.target();
                self.both(", { a: ");
                self.target();
                self.both(" }] = ");
                self.leaf();
                self.both(")");
            }
            26 => {
                let operator = ["delete ", "typeof ", "void "][self.below(3) as usize];
                self.both(operator);
                self.target();
            }
            27 => {
                self.target();
                self.type_arguments();
                if self.chance(50) {
                    self.both("`x`");
                } else {
                    self.arguments();
                }
            }
            20 => self.class("(", ")"),
            21 => {
                self.both("(");
                self.expression();
                self.both(", ");
                self.expression();
                self.both(")");
            }
            22 if self.asynchronous => {
                self.both("(await ");
                self.unary();
                self.both(")");
            }
            22 if self.generator => {
                self.both("(yield ");
                self.unary();
                self.both(")");
            }
            _ => {
                self.both("typeof (");
                self.expression();
                self.both(")");
            }
        }
        self.room += 1;
    }

    /// The left side of an assignment, with a type around or behind it.
    fn target(&mut self) {
        let name = self.name();
        self.both("(");
        match self.below(3) {
            0 => {
                self.only("<any>");
                self.both(&name);
            }
            1 => {
                self.both(&name);
                let t = self.a_type();
                self.only(&format!(" as {t}"));
            }
            _ => {
                self.both(&name);
                self.both(".p");
                self.only("!");
            }
        }
        self.both(")");
    }

    /// An operand: never a name in front of a type that could be read as a comparison.
    fn unary(&mut self) {
        self.both("(");
        self.expression();
        self.both(")");
    }

    /// `x as T`, `x satisfies T` or `<T>x`, in parentheses.
    fn assertion(&mut self) {
        self.both("(");
        match self.below(4) {
            0 => {
                let t = self.a_type();
                self.only(&format!("<{t}>"));
                self.unary();
            }
            1 => {
                self.unary();
                let t = self.a_type();
                self.only(&format!(" satisfies {t}"));
            }
            _ => {
                self.unary();
                let t = self.a_type();
                self.only(&format!(" as {t}"));
                if self.chance(20) {
                    self.only(" as any");
                }
            }
        }
        self.both(")");
    }

    fn leaf(&mut self) {
        match self.below(8) {
            0 => self.both("1"),
            1 => self.both("\"s: number\""),
            2 => self.both("/a:b/g"),
            3 => self.both("null"),
            4 if self.function => self.both("this"),
            5 => self.both("0.5"),
            _ => {
                let name = self.name();
                self.both(&name);
            }
        }
    }

    fn arguments(&mut self) {
        self.both("(");
        for i in 0..self.below(3) {
            if i > 0 {
                self.both(", ");
            }
            self.expression();
        }
        self.both(")");
    }

    fn arrow(&mut self) {
        let asynchronous = self.chance(25);
        let outer = (self.asynchronous, self.generator);
        // A parameter with `await` in it is an error.
        self.asynchronous = false;
        self.generator = false;
        self.both(if asynchronous { "(async " } else { "(" });
        self.type_parameters();
        self.parameters();
        if self.chance(40) {
            // JavaScript has no line break in front of `=>`; the lowering moves the `)`.
            let t = self.type_text(1).replace('\n', " ");
            self.only(&format!(": Q<{t}>"));
        }
        self.both(" => ");
        self.asynchronous = asynchronous;
        if self.chance(50) {
            self.unary();
        } else {
            self.body(asynchronous, false);
        }
        self.both(")");
        (self.asynchronous, self.generator) = outer;
    }

    fn function_expression(&mut self) {
        let (asynchronous, generator) = (self.chance(20), self.chance(20));
        self.both(match (asynchronous, generator) {
            (true, true) => "(async function* ",
            (true, false) => "(async function ",
            (false, true) => "(function* ",
            (false, false) => "(function ",
        });
        self.type_parameters();
        self.parameters();
        self.annotation();
        self.body(asynchronous, generator);
        self.both(")");
    }

    fn parameters(&mut self) {
        let outer = (self.asynchronous, self.generator);
        self.asynchronous = false;
        self.generator = false;
        self.both("(");
        let n = self.below(4);
        for i in 0..n {
            if i > 0 {
                self.both(", ");
            }
            let name = self.new_name();
            match self.below(4) {
                0 => {
                    self.both(&format!("{{ a: {name}, b = 1 }}"));
                    self.annotation();
                }
                1 => {
                    self.both(&name);
                    self.annotation();
                    self.both(" = ");
                    self.leaf();
                }
                _ => {
                    self.both(&name);
                    // A parameter with no `?` after one with it is an error.
                    if i + 1 == n && self.chance(50) {
                        self.only("?");
                    }
                    self.annotation();
                }
            }
        }
        self.both(")");
        (self.asynchronous, self.generator) = outer;
    }

    fn body(&mut self, asynchronous: bool, generator: bool) {
        let outer = (self.asynchronous, self.generator, self.function);
        (self.asynchronous, self.generator, self.function) = (asynchronous, generator, true);
        self.both(" { ");
        self.directive();
        let n = self.below(3);
        for _ in 0..n {
            self.statement();
        }
        self.both("return ");
        self.unary();
        self.both(" }");
        (self.asynchronous, self.generator, self.function) = outer;
    }

    /// `"use strict"` with a type at it, sometimes.
    fn directive(&mut self) {
        if !self.chance(10) {
            return;
        }
        match self.below(4) {
            0 => self.only("<string>"),
            1 => self.only("type T1 = 1; "),
            _ => {}
        }
        self.both("\"use strict\"");
        if self.chance(70) {
            let t = self.a_type();
            self.only(&format!(" as {t}"));
        }
        self.both(";\n");
    }

    fn class(&mut self, open: &str, close: &str) {
        let outer = (self.asynchronous, self.generator, self.function);
        self.both(open);
        if self.chance(20) && open.is_empty() {
            self.only("abstract ");
        }
        self.both("class ");
        let name = self.new_name();
        self.both(&name);
        self.type_parameters();
        if self.chance(30) {
            self.both(" extends Array");
            self.type_arguments();
        }
        if self.chance(30) {
            let t = self.type_text(0);
            self.only(&format!(" implements A.B<{t}>, C"));
        }
        self.both(" { ");
        (self.asynchronous, self.generator, self.function) = (false, false, true);
        for i in 0..self.below(5) {
            let modifier = ["", "public ", "private ", "protected ", "readonly "];
            let modifier = modifier[self.below(5) as usize];
            let p = self.prefix;
            match self.below(6) {
                0 => {
                    let t = self.a_type();
                    self.only(&format!("declare {p}d{i}: {t};"));
                }
                1 => {
                    let t = self.a_type();
                    self.only(&format!("[k: string]: {t};"));
                }
                2 => {
                    let readonly = modifier == "readonly ";
                    if !readonly {
                        self.only(modifier);
                    }
                    if self.chance(30) {
                        self.both("static ");
                    }
                    if readonly {
                        self.only(modifier);
                    }
                    self.both(&format!("{p}f{i}"));
                    if self.chance(20) {
                        self.only("?");
                    }
                    self.annotation();
                    self.both(" = ");
                    self.unary();
                    self.both(";");
                }
                3 => {
                    self.both(&format!("#{p}{i}"));
                    self.annotation();
                    self.both(";");
                }
                4 => {
                    let t = self.a_type();
                    self.only(&format!("{p}m{i}(a: {t}): void; "));
                    self.both(&format!("{p}m{i}"));
                    self.parameters();
                    self.body(false, false);
                }
                _ => {
                    if modifier != "readonly " {
                        self.only(modifier);
                    }
                    self.both(&format!("{p}g{i}"));
                    self.type_parameters();
                    self.parameters();
                    self.annotation();
                    self.body(false, false);
                }
            }
            self.both("\n");
        }
        self.both(" }");
        self.both(close);
        (self.asynchronous, self.generator, self.function) = outer;
    }

    // ---- Statements ----

    fn statement(&mut self) {
        if self.room == 0 {
            self.leaf();
            return self.both(";\n");
        }
        self.room -= 1;
        match self.below(12) {
            0 | 1 => self.type_statement(),
            2..=4 => {
                let kind = ["let ", "const ", "var "][self.below(3) as usize];
                self.both(kind);
                let name = self.new_name();
                self.both(&name);
                self.annotation();
                self.both(" = ");
                self.expression();
                self.both(";\n");
            }
            5 => {
                self.both("if (");
                self.expression();
                self.both(") { ");
                self.statement();
                self.both("}\n");
            }
            6 => {
                let name = self.new_name();
                self.both(&format!("for (const {name} of "));
                self.unary();
                self.both(") { ");
                self.statement();
                self.both("}\n");
            }
            7 => {
                self.both("try { ");
                self.statement();
                self.both("} catch (e");
                if self.chance(50) {
                    let any = self.chance(50);
                    self.only(if any { ": any" } else { ": unknown" });
                }
                self.both(") { }\n");
            }
            8 => {
                self.class("", "\n");
            }
            9 => {
                self.both("function ");
                let name = self.new_name();
                self.both(&name);
                self.type_parameters();
                self.parameters();
                self.annotation();
                self.body(false, false);
                self.both("\n");
            }
            _ => {
                self.unary();
                self.both(";\n");
            }
        }
        self.room += 1;
    }

    fn program(&mut self) {
        self.directive();
        for _ in 0..=self.below(4) {
            self.statement();
        }
    }
}

/// Texts that are broken at some place, most of them no programs: an answer, never a panic. The walks
/// over the bytes of the text (`text.rs`) must not stop inside of a character.
#[test]
fn a_broken_text_has_an_answer() {
    const PARTS: &[&str] = &[
        "@\u{E9} ",
        "@\u{65E5}.\u{672C}(1) ",
        "\u{E9}",
        "\u{1F600}",
        "\u{3000}",
        "\u{2028}",
        "\u{FEFF}",
        "/*\u{E9}*/",
        "// \u{65E5}\n",
        "abstract ",
        "public ",
        "readonly ",
        "declare ",
        "static ",
        "class ",
        " implements \u{E9}",
        "enum \u{E9} { \u{E9} }",
        "namespace \u{E9}.\u{65E5} { ",
        "<\u{E9}>",
        " as \u{E9}",
        " satisfies \u{65E5}",
        "!",
        "?",
        ": \u{E9}",
        "(",
        ")",
        "{",
        "}",
        "[",
        "]",
        ";",
        ",",
        "`",
        "'",
        "/",
        "\\u{e9}",
        "\n",
        " constructor(public \u{E9}?: 1) {} ",
        " a; super(); ",
    ];
    let forms = [
        "abstract class \u{E9}<T> extends \u{65E5}<T> implements I { public static a?: 1 = 1; \
         private async *m<T>(this: 1, b?: 2): void {} constructor(public a: 1, b = 2) { super(b) } }",
        "export abstract class A { readonly ['\u{E9}']!: 1; declare b: 1; protected get c(): 1 { return 1 } }",
        "export default abstract class implements \u{E9} { override accessor a: 1 = 1 }",
        "namespace \u{E9}.b { export enum E { a, \u{65E5} = 'x' } export const { a, b: [c] } = E.a }",
        "import \u{E9} = a.b; import { type a, \u{65E5} } from 'm'; export type { a }; export = \u{E9}",
        "const f = async <T,>(a: T): Promise<T> => <T>a!; return <T>\n a as \u{E9}",
        "type A = 1\n(b as \u{E9})\n(c); function f(): void; function f(this: \u{E9}, a) {}",
        "class A extends B { x = 1; #y = 2; [k()] = 3; constructor() { super() } m() {} }",
    ];
    for seed in 1..=PROGRAMS * 2 {
        let mut g = Gen::new(seed);
        let form = g.below(forms.len() as u64 + 1) as usize;
        if form == forms.len() {
            g.program();
        }
        let mut text = forms
            .get(form)
            .map_or(g.ts.clone(), |form| form.to_string());
        for _ in 0..=g.below(3) {
            let mut places: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
            places.push(text.len());
            let from = g.below(places.len() as u64) as usize;
            if g.chance(25) {
                let to = (from + g.below(8) as usize).min(places.len() - 1);
                text.replace_range(places[from]..places[to], "");
            } else {
                let part = PARTS[g.below(PARTS.len() as u64) as usize];
                text.insert_str(places[from], part);
            }
        }
        let define = seed % 2 == 0;
        let flags = TsFlags {
            use_define_for_class_fields: define,
            ..TsFlags::DEFAULT
        };
        for goal in [Goal::Script, Goal::Module] {
            let _ = compile_typescript(&text, goal, flags, CompileOptions::default());
        }
    }
}

/// The first difference of two units.
pub(super) fn difference(a: &CompiledUnit, b: &CompiledUnit) -> Option<String> {
    if a == b {
        return None;
    }
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let same = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let part = |lines: &[&str]| {
        let around = same.saturating_sub(25)..(same + 6).min(lines.len());
        lines.get(around).unwrap_or_default().join("\n")
    };
    Some(format!(
        "the units differ\n{}\n--- and\n{}",
        part(&a),
        part(&b)
    ))
}

/// `text` with spaces in the place of its comments, of each `;` and of all other white space but the
/// lines. The gaps at the edges of a type are text of the file.
fn tokens(text: &str) -> String {
    let mut cuts = Cuts::default();
    let mut from = 0;
    while let Some(at) = text[from..].find("/*") {
        let start = from + at;
        from = start + text[start..].find("*/").expect("the end of the comment") + 2;
        cuts.cut(start as u32, from as u32);
    }
    let mut out = String::new();
    for c in cuts.text(text).chars() {
        match c {
            '\n' => out.push(c),
            c if c.is_whitespace() || matches!(c, ';' | '\u{FEFF}') => {
                out.push_str(&"   "[..c.len_utf8()]);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The unit without the flags of its header.
fn plain(mut unit: CompiledUnit) -> CompiledUnit {
    unit.header.typescript = None;
    unit
}

#[test]
fn random_types_change_nothing() {
    let (mut compiled, mut errors) = (0, 0);
    for seed in 1..=PROGRAMS {
        let mut g = Gen::new(seed);
        g.program();
        let (ts, js) = (g.ts, g.js);
        assert_eq!(ts.len(), js.len(), "seed {seed}");
        let goal = if seed % 2 == 0 {
            Goal::Module
        } else {
            Goal::Script
        };
        let opts = match goal {
            Goal::Module => SourceOpts::module(),
            Goal::Script => SourceOpts::script(Strictness::Sloppy),
        };
        let options = CompileOptions::default();
        let flags = TsFlags::DEFAULT;
        match compile(&js, opts, options) {
            Ok(unit) => {
                compiled += 1;
                let text = check_typescript(&ts, goal)
                    .unwrap_or_else(|e| panic!("seed {seed}: {e}\n{ts}"));
                assert_eq!(tokens(&text), tokens(&js), "seed {seed}\n{ts}");
                let typed = compile_typescript(&ts, goal, flags, options)
                    .unwrap_or_else(|e| panic!("seed {seed}: {e}\n{ts}"));
                assert_eq!(typed.unit().header.typescript, Some(flags));
                let (mut typed, mut plain_js) =
                    (plain(typed.unit().clone()), plain(unit.unit().clone()));
                if text.as_ref() != js {
                    // A `;` of the lowering, or a gap at the edge of a type.
                    typed.source = None;
                    plain_js.source = None;
                    typed.header.source_hash = plain_js.header.source_hash.clone();
                }
                if let Some(what) = difference(&typed, &plain_js) {
                    panic!("seed {seed}: {what}\n{ts}\n--- js\n{js}");
                }
            }
            Err(_) => {
                errors += 1;
                let typed = compile_typescript(&ts, goal, flags, options);
                assert!(
                    typed.is_err(),
                    "seed {seed}: only JavaScript has an error\n{ts}"
                );
            }
        }
    }
    assert!(compiled > errors, "{compiled} programs, {errors} errors");
}
