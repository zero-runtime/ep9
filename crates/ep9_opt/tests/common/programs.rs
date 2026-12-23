//! Random JS functions. The same seed gives the same program.

use super::check::{A, A::*};
use ep9_facts::ElementsKind;

const LIST: A = L(&[1.0, 2.0, 3.0, 4.0]);
const Q: A = L(&[0.5, 1.5, 2.5, 3.5]);
const H: A = K(ElementsKind::HoleyElements, &[N(1.0), Hole, S("h"), N(2.0)]);
const E: A = O(&[("x", N(5.0)), ("y", N(6.0)), ("z", N(0.5))]);

/// The function in the program, and its arguments: those of the training, and others.
pub const FUNCTION: u32 = 2;
pub const TRAIN: &[&[A]] = &[&[N(3.0), N(5.0), LIST, Q, E, H]];
pub const MORE: &[&[A]] = &[
    &[N(0.5), N(-2.0), LIST, Q, E, H],
    &[N(3.0), N(5.0), Q, LIST, E, LIST],
    &[N(2_147_483_647.0), S("w"), LIST, LIST, U, Null],
];

const CHILD: A = P(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0))]);
const OTHER: A = O(&[("y", N(2.5)), ("x", N(4.0)), ("k", N(8.0))]);
const TEXTS: A = P(&[("x", S("s")), ("y", N(0.5)), ("z", Null)]);
const SMALL: A = P(&[("x", N(6.0))]);

/// The training of a program with objects: `o` and `u` have one shape, two, or three.
pub fn train_objects(seed: u64) -> &'static [&'static [A]] {
    const ONE: &[A] = &[N(3.0), N(5.0), LIST, Q, CHILD, H, CHILD];
    const TWO: &[A] = &[N(4.0), N(1.0), LIST, Q, OTHER, H, CHILD];
    const THREE: &[A] = &[N(4.0), N(0.5), LIST, Q, TEXTS, H, SMALL];
    match seed % 8 {
        0..=3 => &[ONE],
        4 | 5 => &[ONE, TWO],
        _ => &[ONE, THREE, TWO],
    }
}

/// Other arguments for them.
pub const MORE_OBJECTS: &[&[A]] = &[
    &[N(0.5), N(-2.0), LIST, Q, CHILD, H, OTHER],
    &[N(3.0), N(5.0), Q, LIST, TEXTS, LIST, CHILD],
    &[N(2_147_483_647.0), S("w"), LIST, LIST, U, Null, S("text")],
    &[N(1.0), N(1.0), LIST, Q, SMALL, H, LIST],
    &[N(2.0), N(7.0), LIST, Q, CHILD, H, Same(4)],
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
}

impl Random {
    fn new(seed: u64) -> Random {
        let mut random = Random {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            objects: false,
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
