//! Random JS functions. The same seed gives the same program.

use super::check::{A, A::*};
use ep9_facts::ElementsKind;

const LIST: A = L(&[1.0, 2.0, 3.0, 4.0]);
const HALVES: A = L(&[0.5, 1.5, 2.5, 3.5]);
const H: A = K(ElementsKind::HoleyElements, &[N(1.0), Hole, S("h"), N(2.0)]);
const E: A = O(&[("x", N(5.0)), ("y", N(6.0)), ("z", N(0.5))]);

/// The function in the program, and its arguments: those of the training, and others.
pub const FUNCTION: u32 = 2;
pub const TRAIN: &[&[A]] = &[&[N(3.0), N(5.0), LIST, HALVES, E, H]];
pub const MORE: &[&[A]] = &[
    &[N(0.5), N(-2.0), LIST, HALVES, E, H],
    &[N(3.0), N(5.0), HALVES, LIST, E, LIST],
    &[N(2_147_483_647.0), S("w"), LIST, LIST, U, Null],
];

const CHILD: A = P(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0))]);
const OTHER: A = O(&[("y", N(2.5)), ("x", N(4.0)), ("k", N(8.0))]);
const TEXTS: A = P(&[("x", S("s")), ("y", N(0.5)), ("z", Null)]);
const SMALL: A = P(&[("x", N(6.0))]);

/// The training of a program with objects: `o` and `u` have one shape, two, or three.
pub fn train_objects(seed: u64) -> &'static [&'static [A]] {
    const ONE: &[A] = &[N(3.0), N(5.0), LIST, HALVES, CHILD, H, CHILD];
    const TWO: &[A] = &[N(4.0), N(1.0), LIST, HALVES, OTHER, H, CHILD];
    const THREE: &[A] = &[N(4.0), N(0.5), LIST, HALVES, TEXTS, H, SMALL];
    match seed % 8 {
        0..=3 => &[ONE],
        4 | 5 => &[ONE, TWO],
        _ => &[ONE, THREE, TWO],
    }
}

/// Other arguments for them.
pub const MORE_OBJECTS: &[&[A]] = &[
    &[N(0.5), N(-2.0), LIST, HALVES, CHILD, H, OTHER],
    &[N(3.0), N(5.0), HALVES, LIST, TEXTS, LIST, CHILD],
    &[N(2_147_483_647.0), S("w"), LIST, LIST, U, Null, S("text")],
    &[N(1.0), N(1.0), LIST, HALVES, SMALL, H, LIST],
    &[N(2.0), N(7.0), LIST, HALVES, CHILD, H, Same(4)],
];

/// The program of `seed` with named properties and globals.
pub fn objects(seed: u64) -> String {
    let mut random = Random::new(seed ^ 0x0B1E);
    random.objects = true;
    let depth = 1 + random.below(3);
    let body = random.body(depth, 0);
    format!(
        "function g() {{ var c = 1; let d = 2; function f(a, b, p, q, o, h, u) {{ var x = 0, y = 1, s = false, t = true, i = 0, j = 0, k = 0; {body}return x + y * 3 + o.x - b + (s ? 1 : 0) + (t ? 2 : 0) + gx; }} return f; }}"
    )
}

/// The program of `seed` that also calls `Math` and small functions, with a getter `v`, a getter `r` and a
/// setter `v` on the first prototype. Its arguments are those of a program with objects.
pub fn leaves(seed: u64) -> String {
    let mut random = Random::new(seed ^ 0x1EAF);
    (random.objects, random.leaves) = (true, true);
    let depth = 1 + random.below(3);
    let body = random.body(depth, 0);
    let mut text = format!(
        "function g() {{ var c = 1; let d = 2; function f(a, b, p, q, o, h, u) {{ var x = 0, y = 1, s = false, t = true, i = 0, j = 0, k = 0; {body}return x + y * 3 + o.x - b + (s ? 1 : 0) + (t ? 2 : 0) + h0(o, a, b) + o.v; }} return f; }}"
    );
    for (name, params) in [
        ("h0", "p, q, r"),
        ("h1", "p, q, r"),
        ("h2", "p, q"),
        ("get_v", ""),
        ("set_v", "q"),
        ("get_r", ""),
    ] {
        let body = random.small(name);
        text += &format!(" function {name}({params}) {{ {body}}}");
    }
    text
}

const FAR: A = Q(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0))]);
const LINKED: A = P(&[("x", N(7.0)), ("y", N(0.5)), ("next", CHILD)]);

/// The training of a program with methods: the objects have one prototype, or two.
pub fn train_methods(seed: u64) -> &'static [&'static [A]] {
    const ONE: &[A] = &[N(3.0), N(5.0), LIST, HALVES, CHILD, H, CHILD];
    const LINK: &[A] = &[N(4.0), N(1.0), LIST, HALVES, LINKED, H, CHILD];
    const TWO: &[A] = &[N(4.0), N(1.0), LIST, HALVES, FAR, H, CHILD];
    const THREE: &[A] = &[N(4.0), N(0.5), LIST, HALVES, CHILD, H, FAR];
    match seed % 8 {
        0 | 1 => &[ONE],
        2 | 3 => &[ONE, LINK],
        4 | 5 => &[ONE, TWO],
        _ => &[ONE, THREE, TWO],
    }
}

/// Other arguments for them.
pub const MORE_METHODS: &[&[A]] = &[
    &[N(0.5), N(-2.0), LIST, HALVES, FAR, H, LINKED],
    &[N(3.0), N(5.0), HALVES, LIST, TEXTS, LIST, FAR],
    &[
        N(2_147_483_647.0),
        S("w"),
        LIST,
        LIST,
        N(5.0),
        Null,
        S("text"),
    ],
    &[N(1.0), N(1.0), LIST, HALVES, SMALL, H, LIST],
    &[N(2.0), N(7.0), LIST, HALVES, CHILD, H, Same(4)],
    &[N(2.0), B(true), LIST, HALVES, B(false), H, U],
];

/// The program of `seed` with calls of methods that read `this` and call each other: `a` and `b` of the
/// first prototype, `a` and `c` of the second one, and `h2`, a function in the context of another one. Its
/// arguments are those of [`train_methods`].
pub fn methods(seed: u64) -> String {
    let mut random = Random::new(seed ^ 0x7415);
    (random.objects, random.leaves, random.methods) = (true, true, true);
    let depth = 1 + random.below(3);
    let body = random.body(depth, 0);
    let mut text = format!(
        "function g() {{ var c = 1; let d = 2; function f(a, b, p, q, o, h, u) {{ var x = 0, y = 1, s = false, t = true, i = 0, j = 0, k = 0; {body}return x + y * 3 + o.x - b + (s ? 1 : 0) + (t ? 2 : 0) + o.a(b, a) + u.c(x); }} return f; }}"
    );
    for name in ["any_a", "any_b", "far_a", "far_c", "get_v", "set_v"] {
        let body = random.method(name);
        let strict = random.pick(&["", "", "'use strict'; "]);
        text += &format!(" function {name}(q, r) {{ {strict}{body}}}");
    }
    let body = random.small("h2");
    text + &format!(
        " function m() {{ var c = 1; let d = 2; function in_h(p, q) {{ {body}}} return in_h; }} function h0(p, q, r) {{ return in_h(p, c0(q, r)) }} function c0(q, r) {{ return q < r ? q : r; }}"
    )
}

/// The program of `seed` with `new` of classes and functions in loops, objects that come back out of methods,
/// functions of numbers by a call, and strings in each form. Its arguments are those of a program with objects. Only a
/// whole engine runs it.
pub fn news(seed: u64) -> String {
    let mut random = Random::new(seed ^ 0x2E25);
    (random.objects, random.leaves, random.news) = (true, true, true);
    let depth = 1 + random.below(3);
    let body = random.body(depth, 0);
    let mut text = format!(
        "function g() {{ var c = 1; let d = 2; function f(a, b, p, q, o, h, u) {{ var x = 0, y = 1, s = false, t = true, i = 0, j = 0, k = 0, w0 = 'word', v = new V(a, 2), w = new F(1); {body}return x + y * 3 + o.x - b + (s ? 1 : 0) + (t ? 2 : 0) + v.sum(w) + w0 + w0.length + w.x; }} return f; }}"
    );
    let base = random.construct(6);
    let more = random.construct(3);
    let result = random.part("this", 2);
    let (x, y) = (random.part("p", 1), random.part("this", 1));
    text += &format!(
        " class V {{ constructor(q, r) {{ {base}}} sum(p) {{ return this.x + p.y; }} plus(p, q) {{ return new V({x}, {y}); }} set z(q) {{ id(q); }} }} "
    );
    let field = random.pick(&["y = 2.5; ", "x = 1; ", "k = this; ", "z = 'z'; ", ""]);
    text +=
        &format!("class Sub extends V {{ {field}constructor(q, r) {{ super(r, q); {more}}} }} ");
    let plain = random.construct(5);
    let strict = random.pick(&["", "'use strict'; "]);
    text += &format!(
        "function F(q, r) {{ {strict}{plain}}} F.prototype = {{ __proto__: V.prototype, n: 3 }}; var prototype = F.prototype; function h1(p, q) {{ return {result}; }}"
    );
    text
}

/// The program of `seed`. `c` and `d` are in the contexts of the small T0.
pub fn source(seed: u64) -> String {
    let mut random = Random::new(seed);
    let depth = 1 + random.below(3);
    let body = random.body(depth, 0);
    format!(
        "function g() {{ var c = 1; let d = 2; function f(a, b, p, q, o, h) {{ var x = 0, y = 1, s = false, t = true, i = 0, j = 0, k = 0; {body}return x + y * 3 + a - b + (s ? 1 : 0) + (t ? 2 : 0); }} return f; }}"
    )
}

/// A generator of numbers with a state of 64 bits (xorshift).
struct Random {
    state: u64,
    /// Objects with prototypes, and globals. Without them a seed gives the programs that it gave before.
    objects: bool,
    /// Calls of `Math` and of the functions of the script.
    leaves: bool,
    /// Calls of methods.
    methods: bool,
    /// New objects, strings, and each function of numbers.
    news: bool,
}

impl Random {
    fn new(seed: u64) -> Random {
        let mut random = Random {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            objects: false,
            leaves: false,
            methods: false,
            news: false,
        };
        random.below(1);
        random
    }

    /// A number below `n`.
    fn below(&mut self, n: u32) -> u32 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (((self.state >> 32) * u64::from(n)) >> 32) as u32
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len() as u32) as usize]
    }

    /// A number, most of the time.
    fn leaf(&mut self) -> String {
        const VALUES: [&str; 24] = [
            "a",
            "b",
            "x",
            "y",
            "i",
            "0",
            "1",
            "3",
            "-1",
            "0.5",
            "7",
            "32",
            "p[0]",
            "p[1]",
            "q[0]",
            "p[i & 3]",
            "p[x & 3]",
            "o.x",
            "o.z",
            "p.length",
            "2147483647",
            "c",
            "d",
            "h[2]",
        ];
        const OTHERS: [&str; 8] = [
            "s",
            "t",
            "null",
            "undefined",
            "true",
            "'k'",
            "o.m",
            "h[i & 3]",
        ];
        const FIELDS: [&str; 18] = [
            "o.x",
            "o.y",
            "o.z",
            "u.x",
            "u.y",
            "u.z",
            "o.k",
            "u.k",
            "o.n",
            "o.far",
            "o.none",
            "u.w",
            "u.v",
            "gx",
            "gy",
            "lx",
            "'text'.length",
            "p.length",
        ];
        if self.objects && self.below(5) < 2 {
            return self.pick(&FIELDS).to_string();
        }
        let from: &[&str] = if self.below(16) == 0 {
            &OTHERS
        } else {
            &VALUES
        };
        self.pick(from).to_string()
    }

    fn value(&mut self, depth: u32) -> String {
        if depth == 0 || self.below(6) == 0 {
            return self.leaf();
        }
        let (l, r) = (self.value(depth - 1), self.value(depth - 1));
        if self.news && self.below(3) == 0 {
            return self.new_value(&l, &r);
        }
        if self.leaves && self.below(3) == 0 {
            return self.call(&l, &r);
        }
        match self.below(24) {
            0..=12 => {
                let op = self.pick(&[
                    "+", "-", "*", "/", "%", "|", "&", "^", "<<", ">>", ">>>", "+", "-", "*",
                ]);
                format!("({l} {op} {r})")
            }
            13 => format!("({} ? {l} : {r})", self.test(depth - 1)),
            14 => format!("(- {l})"),
            15 => format!("(~{l})"),
            16 | 17 => format!("p[{l} & 3]"),
            18 => format!("id({l})"),
            19 => format!("id({l}, {r})"),
            20 => format!("({l} {} {r})", self.pick(&["&&", "||", "??"])),
            21 => format!("(x = {l})"),
            22 => format!("(+{l})"),
            _ => format!("({l} | 0)"),
        }
    }

    /// A value with a new object, a string, or a function of numbers.
    fn new_value(&mut self, l: &str, r: &str) -> String {
        const ONE: [&str; 24] = [
            "acos", "acosh", "asin", "asinh", "atan", "atanh", "cbrt", "cos", "cosh", "exp",
            "expm1", "f16round", "hypot", "log", "log10", "log1p", "log2", "sin", "sinh", "tan",
            "tanh", "floor", "sqrt", "abs",
        ];
        let v = self.pick(&["v", "w", "v"]);
        match self.below(20) {
            0 | 1 => format!("({v}.x + {l})"),
            2 => format!("({v}.y - {r})"),
            3 => format!("{v}.sum(new V({l}, {r}))"),
            4 => format!("new V({l}, {r}).x"),
            5 => format!("{v}.plus({v}, {l}).y"),
            6 => format!("(({l}) ** {r})"),
            7 => format!("(({l}) ** 2)"),
            8 => format!("({l} % {r})"),
            9..=11 => format!("Math.{}({l})", self.pick(&ONE)),
            12 => format!("Math.{}({l}, {r})", self.pick(&["atan2", "hypot", "pow"])),
            13..=15 => format!("w0.charCodeAt({l})"),
            16 => format!("'a\\u20ac'.charCodeAt({l} & 1)"),
            17 => "w0.length".to_string(),
            18 => format!("({v}.k + {v}.n)"),
            _ => format!("(w0 = w0 + {l}).length"),
        }
    }

    /// The body of a constructor with up to `most` statements.
    fn construct(&mut self, most: u32) -> String {
        let mut out = "this.x = q; this.y = r; ".to_string();
        if self.below(4) == 0 {
            out = "this.y = r; this.x = q; ".to_string();
        }
        for _ in 0..self.below(most) {
            let l = self.pick(&[
                "q", "r", "0", "0.5", "q * 2", "r | 0", "this.x", "null", "gx", "'s'", "q + r",
            ]);
            out += &match self.below(16) {
                0..=6 => format!(
                    "this.{} = {l}; ",
                    self.pick(&["k", "m", "n", "x", "e0", "e1", "e2"])
                ),
                7 | 8 => format!("if (q < 2) this.k = {l}; "),
                9 => format!("if (q > 6) return {{ x: {l}, y: 1 }}; "),
                10 => format!("for (var i = 0; i < 2; i++) this.x = {l}; "),
                11 => "id(this); ".to_string(),
                12 => format!("this.z = {l}; "),
                13 => "if (q > 1e9) throw r; ".to_string(),
                14 => "if (q === 5) return 7; ".to_string(),
                _ => format!("this['y'] = {l}; "),
            };
        }
        out
    }

    /// A statement with a new object or a string, or a change of what new objects are made from.
    fn new_statement(&mut self) -> String {
        let (l, v) = (self.value(1), self.pick(&["v", "w", "v"]));
        match self.below(24) {
            0..=4 => format!("{v} = new V({l}, {}); ", self.value(1)),
            5 | 6 => format!("{v} = new F({l}, {}); ", self.leaf()),
            7 => format!("{v} = new Sub({l}, {}); ", self.leaf()),
            8 | 9 => format!("{v} = {v}.plus({}, {l}); ", self.pick(&["v", "w"])),
            10 => format!("{}.next = {v}; ", self.pick(&["o", "u"])),
            11 | 12 => format!("{v}.{} = {l}; ", self.pick(&["x", "y", "k", "q"])),
            13 => format!("w0 = w0 + {l}; "),
            14 => format!("w0 = (w0 + {l} + 'and more text').slice({}, 15); ", self.pick(&["0", "1", "2"])),
            15 => "w0 += '\\u20ac'; ".to_string(),
            16..=18 => "for (var n0 = 0; n0 < w0.length && n0 < 20; n0++) x = (x * 31 + w0.charCodeAt(n0)) | 0; ".to_string(),
            19 => "if (w0.length > 200) w0 = 'short'; ".to_string(),
            _ => {
                let change = self.pick(&[
                    "F.prototype = { __proto__: V.prototype, n: 4 }",
                    "F.prototype = null",
                    "String.prototype.charCodeAt = (n) => n",
                    "Math.cos = Math.sin",
                    "Object.defineProperty(V.prototype, 'k', { configurable: true, set(n) { id(n); } })",
                    "V.prototype.n = 9",
                    "delete v.x",
                    "Object.freeze(w)",
                ]);
                format!("if ({}) {{ {change}; }} ", self.test(1))
            }
        }
    }

    /// A call of `Math`, of a function of the script, or a getter.
    fn call(&mut self, l: &str, r: &str) -> String {
        const ONE: [&str; 11] = [
            "abs", "ceil", "clz32", "floor", "fround", "round", "sign", "sqrt", "trunc", "sin",
            "exp",
        ];
        let o = self.pick(&["o", "o", "u", "o", "p"]);
        if self.methods && self.below(3) > 0 {
            return match self.below(12) {
                0..=4 => format!("{o}.a({l}, {r})"),
                5..=7 => format!("{o}.b({l})"),
                8 => format!("{o}.c({l}, {r})"),
                9 => format!("{o}['a']({l}, {r})"),
                10 => format!("in_h({o}, {l})"),
                _ => format!("h0({o}, {l}, {r})"),
            };
        }
        match self.below(16) {
            0..=4 => format!("Math.{}({l})", self.pick(&ONE)),
            5..=7 => format!(
                "Math.{}({l}, {r})",
                self.pick(&["min", "max", "imul", "pow"])
            ),
            8 if self.methods => format!("parseInt({l})"),
            8..=10 => format!("h0({o}, {l}, {r})"),
            11 => format!("h1({o}, {l})"),
            12 => format!("h2({o}, {l}, {r})"),
            13 | 14 => format!("{o}.v"),
            _ => format!("({l} + {o}.r)"),
        }
    }

    /// The body of the function `name`. Most of them can be in the place of their call.
    fn small(&mut self, name: &str) -> String {
        let object = if name.contains("et_") { "this" } else { "p" };
        let mut out = String::new();
        for _ in 0..self.below(3) {
            let (l, r) = (self.part(object, 1), self.part(object, 1));
            out += &match self.below(20) {
                0..=5 => format!("if ({l} < {r}) return {}; ", self.part(object, 1)),
                6..=8 => format!("var t{0} = {l}; {object}.x = t{0}; ", self.below(2)),
                9..=12 => format!("{object}.{} = {l}; ", self.pick(&["x", "y"])),
                13 => format!("if ({l}) {{ {object}.y = {r}; }} else {{ {object}.x = 1; }} "),
                14 => format!("{object}.w = {l}; "),
                15 => format!("id({l}); "),
                16 => format!("if ({l} > 1e9) throw {r}; "),
                17 => format!("for (var i = 0; i < 2; i++) {object}.x = {l}; "),
                // Only functions that come later, so that there is no end without a return.
                18 if name == "h0" => format!("{object}.x = h1({object}, {l}, {r}); "),
                18 if name == "h1" => format!("{object}.x = h2({object}, {l}); "),
                _ => "if (arguments.length > 3) return 1; ".to_string(),
            };
        }
        if name != "set_v" || self.below(4) == 0 {
            out += &format!("return {}; ", self.part(object, 2));
        }
        out
    }

    /// The body of the method `name`: stores with checks below them, paths that end with an error, paths that
    /// the training may never see, and calls of the other methods.
    fn method(&mut self, name: &str) -> String {
        // Only methods that come later, so that there is no end without a return.
        let next = match name {
            "any_a" => &["this.b(#)", "this.next.b(#)", "in_h(this, #)"][..],
            "any_b" | "far_a" => &["in_h(this, #)", "this.c(#)"][..],
            _ => &["c0(#, 1)"][..],
        };
        let mut out = String::new();
        for _ in 0..1 + self.below(3) {
            let (l, r) = (self.field(1), self.field(1));
            let call = self.pick(next).replace('#', &l);
            let field = self.pick(&["x", "x", "y", "z"]);
            out += &match self.below(24) {
                0 => format!("this.{field} = {l}; "),
                1..=4 => format!("this.{field} = {l} - {r}; "),
                5..=7 => format!("this.{field} = {l} | 0; "),
                8 | 9 => format!("this.{field} = {call} * 2; "),
                10 | 11 => format!("if ({l} < {r}) return {call}; "),
                12 | 13 => {
                    format!("if ({l}) {{ this.{field} = 0 - {r}; }} else {{ this.x = 1; }} ")
                }
                14 => format!("if ({l}) return {r}; "),
                15 => format!("if ({l} > 6) throw {r}; "),
                16 => format!("if ({l} > 6) return this.next.x; "),
                17 => format!("if ({l} > 1e9) this.{field} = r.x; "),
                18 => format!("if ({l} > {r}) {{ this.y = 2; return 3; }} "),
                19 => format!("{call}; "),
                20 => format!(
                    "if (this === {}) this.x = 4; ",
                    self.pick(&["q", "this", "r"])
                ),
                21 => format!("if (({l} < 3) == ({r} < 3)) return {call}; "),
                22 if self.below(3) == 0 => format!("id({l}); "),
                _ => format!("this.{field}++; "),
            };
        }
        if name != "set_v" {
            let last = match self.below(4) {
                0 => "this".to_string(),
                1 => self.pick(next).replace('#', "3"),
                _ => self.field(2),
            };
            out += &format!("return {last}; ");
        }
        out
    }

    /// A value in a method.
    fn field(&mut self, depth: u32) -> String {
        self.part("me", depth).replace("me.", "this.")
    }

    /// A value in a function with the parameters `q` and `r`, which may be missing.
    fn part(&mut self, object: &str, depth: u32) -> String {
        if depth == 0 || self.below(4) == 0 {
            let text = self.pick(&[
                "#.x", "#.y", "q", "q", "r", "1", "0.5", "3", "gx", "#.k", "-1",
            ]);
            // A getter has no parameter, and a setter has one.
            let text = match (object, text) {
                ("this", "r") => "arguments[0]",
                ("this", "q") => "#.z",
                (_, text) => text,
            };
            return text.replace('#', object);
        }
        let (l, r) = (self.part(object, depth - 1), self.part(object, depth - 1));
        match self.below(12) {
            0..=5 => format!("({l} {} {r})", self.pick(&["+", "-", "*", "/", "|", "&"])),
            6 | 7 => format!(
                "Math.{}({l})",
                self.pick(&["floor", "sqrt", "abs", "round", "cos"])
            ),
            8 => format!("Math.{}({l}, {r})", self.pick(&["min", "max"])),
            9 => format!("({l} < {r} ? {l} : {r})"),
            10 => format!("({l} | 0)"),
            _ if self.methods => format!("parseInt({l}, 10)"),
            _ => l,
        }
    }

    fn test(&mut self, depth: u32) -> String {
        let (l, r) = (self.value(depth), self.value(depth));
        match self.below(12) {
            0..=5 => {
                let op = self.pick(&["<", ">", "<=", ">=", "===", "!==", "==", "!="]);
                format!("{l} {op} {r}")
            }
            6 => l,
            7 => format!("!{l}"),
            8 => format!("!({l} < {r})"),
            9 => format!("({l} && !{r})"),
            10 => self
                .pick(&["s", "!s", "t", "!t", "s === t", "s && !t"])
                .into(),
            _ => format!(
                "{l} {} {}",
                self.pick(&["==", "!=="]),
                self.pick(&["null", "undefined", "s"])
            ),
        }
    }

    /// One statement. `depth`: how many can be around the ones in it. `loops`: the loops around it.
    fn statement(&mut self, depth: u32, loops: u32) -> String {
        if self.news && self.below(3) == 0 {
            return self.new_statement();
        }
        if self.objects && self.below(3) == 0 {
            return self.field_statement();
        }
        let v = self.pick(&["x", "y", "a", "b"]);
        match self.below(if depth > 0 { 30 } else { 19 }) {
            0..=3 => format!("{v} = {}; ", self.value(2)),
            4 | 5 => format!(
                "{v} {} {}; ",
                self.pick(&["+=", "-=", "*=", "|="]),
                self.value(1)
            ),
            6 => format!("{v}{}; ", self.pick(&["++", "--"])),
            7 | 8 => format!("{} = {}; ", self.pick(&["s", "t"]), self.test(1)),
            9 => format!("{0} = !{0}; ", self.pick(&["s", "t"])),
            10 => format!("p[{} & 3] = {}; ", self.value(1), self.value(2)),
            11 => format!(
                "{}[{}] = {}; ",
                self.pick(&["p", "q", "h"]),
                self.pick(&["0", "1", "i", "j"]),
                self.value(2)
            ),
            12 => format!("o.{} = {}; ", self.pick(&["x", "z"]), self.value(2)),
            13 => format!("c = {}; ", self.value(1)),
            14 => format!("if ({}) return {}; ", self.test(1), self.value(1)),
            15 | 16 if loops > 0 => {
                let to = if loops > 1 && self.below(3) == 0 {
                    " l"
                } else {
                    ""
                };
                let how = self.pick(&["break", "continue"]);
                format!("if ({}) {how}{to}; ", self.test(1))
            }
            17 => self
                .pick(&["spoil(q); ", "grow(p); ", "spoil(o); ", "bump(); "])
                .into(),
            15 | 16 | 18 => format!("id({}); ", self.pick(&["s", "x", "p[1]", "!t"])),
            19..=21 => {
                let (yes, no) = (self.body(depth - 1, loops), self.body(depth - 1, loops));
                format!("if ({}) {{ {yes}}} else {{ {no}}} ", self.test(1))
            }
            22..=26 => {
                let i = ["i", "j", "k"][loops as usize];
                let label = if loops == 0 { "l: " } else { "" };
                let body = self.body(depth - 1, loops + 1);
                if self.leaves && self.below(3) == 0 {
                    // An index that is inside the array, as long as the body does not change it. The other
                    // limit ends the loop when the body adds elements.
                    let p = self.pick(&["p", "q", "h"]);
                    let v = self.value(1);
                    // A loop from -2147483648 has no end in the time of a test.
                    let first = self.pick(&["0", "0", "0", "x & 3", "x < -9 ? -9 : x", "-1"]);
                    let use_it = match self.below(4) {
                        0 => format!("{p}[{i}] = {v}; "),
                        1 => format!("x = {v} + {p}[{i}]; "),
                        2 => format!("x += {p}[{i}] * {i}; "),
                        _ => format!("{p}[{i}] = {p}[{i}] + {v}; "),
                    };
                    let (before, after) = if self.below(4) == 0 {
                        (&body, &use_it)
                    } else {
                        (&use_it, &body)
                    };
                    return format!(
                        "{label}for (var {i} = {first}; {i} < {p}.length && {i} < 9; {i}++) {{ {before}{after}}} "
                    );
                }
                match self.below(6) {
                    0 => format!("{label}for (var {i} = 4; {i}--;) {{ {body}}} "),
                    1 => format!(
                        "var {i} = 0; {label}do {{ {i}++; {body}}} while ({i} < 4 && {}); ",
                        self.test(0)
                    ),
                    2 => format!(
                        "{label}for (var {i} = 0; {i} < 4 && {}; {i}++) {{ {body}}} ",
                        self.test(0)
                    ),
                    _ => format!("{label}for (var {i} = 0; {i} < 4; {i}++) {{ {body}}} "),
                }
            }
            27 => {
                let (a, b, c) = (
                    self.body(depth - 1, loops),
                    self.body(depth - 1, loops),
                    self.body(depth - 1, loops),
                );
                format!(
                    "switch ({} & 3) {{ case 0: {a}case 1: {b}break; default: {c}}} ",
                    self.value(1)
                )
            }
            28 => {
                let (body, more) = (self.body(depth - 1, loops), self.body(depth - 1, loops));
                format!(
                    "try {{ {body}if ({}) boom({}); {more}}} catch (e) {{ x = e; }} ",
                    self.test(1),
                    self.value(1)
                )
            }
            _ => {
                let (body, last) = (self.body(depth - 1, loops), self.body(0, 0));
                format!("try {{ {body}}} finally {{ {last}}} ")
            }
        }
    }

    /// A store, a new object, or a call that changes one.
    fn field_statement(&mut self) -> String {
        let o = self.pick(&["o", "u"]);
        if self.leaves && self.below(4) == 0 {
            let v = self.value(1);
            return match self.below(10) {
                0..=3 => format!("{o}.v = {v}; "),
                4..=6 => format!("h0({o}, {v}, y); "),
                7 => format!("if ({}) redefine(); ", self.test(1)),
                8 if self.methods => format!("if ({}) relink(); ", self.test(1)),
                8 => format!("if ({}) retune(); ", self.test(1)),
                _ => format!("if ({}) h0 = h1; ", self.test(1)),
            };
        }
        match self.below(24) {
            0..=7 => {
                let name = self.pick(&["x", "y", "z", "x"]);
                format!("{o}.{name} = {}; ", self.value(1))
            }
            8 | 9 => format!("{o}.x += {}; ", self.value(1)),
            10..=12 => {
                let name = self.pick(&["w", "v", "r", "k"]);
                format!("{o}.{name} = {}; ", self.value(1))
            }
            13 | 14 => format!("{} = {}; ", self.pick(&["gx", "gy", "lx"]), self.value(1)),
            15 => format!("{o} = {{ x: {}, y: {} }}; ", self.value(1), self.leaf()),
            16 => format!("{o} = {{}}; {o}.x = {}; {o}.y = 1; ", self.value(1)),
            17 => "o = u; ".to_string(),
            18 => format!("{o}.z = o; "),
            19 => format!("id({o}.x, u.y); "),
            _ => {
                let call = self.pick(&[
                    "poke()",
                    "extend()",
                    "shadow()",
                    "setter()",
                    "drop(o)",
                    "freeze(u)",
                    "reproto(o)",
                    "hide()",
                    "spoil(u)",
                ]);
                format!("if ({}) {call}; ", self.test(1))
            }
        }
    }

    fn body(&mut self, depth: u32, loops: u32) -> String {
        (0..1 + self.below(4))
            .map(|_| self.statement(depth, loops))
            .collect()
    }
}
