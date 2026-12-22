//! Random JS functions. The same seed gives the same program.

use super::check::{A, A::*};
use ep9_facts::ElementsKind;

const P: A = L(&[1.0, 2.0, 3.0, 4.0]);
const Q: A = L(&[0.5, 1.5, 2.5, 3.5]);
const H: A = K(ElementsKind::HoleyElements, &[N(1.0), Hole, S("h"), N(2.0)]);
const E: A = O(&[("x", N(5.0)), ("y", N(6.0)), ("z", N(0.5))]);

/// The function in the program, and its arguments: those of the training, and others.
pub const FUNCTION: u32 = 2;
pub const TRAIN: &[&[A]] = &[&[N(3.0), N(5.0), P, Q, E, H]];
pub const MORE: &[&[A]] = &[
    &[N(0.5), N(-2.0), P, Q, E, H],
    &[N(3.0), N(5.0), Q, P, E, P],
    &[N(2_147_483_647.0), S("w"), P, P, U, Null],
];

/// The program of `seed`. `c` and `d` are in the contexts of the small T0.
pub fn source(seed: u64) -> String {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    random.below(1);
    let depth = 1 + random.below(3);
    let body = random.body(depth, 0);
    format!(
        "function g() {{ var c = 1; let d = 2; function f(a, b, p, q, o, h) {{ var x = 0, y = 1, s = false, t = true, i = 0, j = 0, k = 0; {body}return x + y * 3 + a - b + (s ? 1 : 0) + (t ? 2 : 0); }} return f; }}"
    )
}

/// A generator of numbers with a state of 64 bits (xorshift).
struct Random(u64);

impl Random {
    /// A number below `n`.
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (((self.0 >> 32) * u64::from(n)) >> 32) as u32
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

    fn body(&mut self, depth: u32, loops: u32) -> String {
        (0..1 + self.below(4))
            .map(|_| self.statement(depth, loops))
            .collect()
    }
}
