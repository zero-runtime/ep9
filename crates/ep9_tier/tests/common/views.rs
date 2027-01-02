//! Random functions over typed arrays, as scripts: loads and stores of each type with each sort of index and value,
//! in loops that a length bounds or not, with buffers that are detached, resized or shared in the middle. Some
//! of them stand in small functions, in a constructor and in a method.
//!
//! ```text
//!  script(seed) ── 3 functions f(a, b, n, v), each with 1 or 2 loops
//!                  training: 2 fixed pairs of types ; then other types, other lengths, arrays, no arrays ; then both
//!                  the log: what each call gives or throws, and all elements after it
//! ```

use std::fmt::Write;

/// A small generator of numbers (splitmix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn pick(&mut self, list: &[&'static str]) -> &'static str {
        list[self.below(list.len())]
    }
}

/// The world: how a view is made, what is logged, and what a call in a loop does to the arrays.
const WORLD: &str = "
const T = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, Float16Array, BigInt64Array, BigUint64Array];
var out = [], hit = 0, A, B;
const text = (x) => typeof x === 'number' ? (Object.is(x, -0) ? '-0' : String(x)) : typeof x === 'object' && x !== null && 'length' in x
  ? Object.prototype.toString.call(x).slice(8, -1) + x.length + '[' + Array.from({ length: Math.min(x.length, 24) }, (_, i) => text(x[i])) + ']' : typeof x + String(x);
const make = (t, n, how) => { const C = T[t], big = t > 9, z = C.BYTES_PER_ELEMENT; let v;
  if (how === 1) v = new C(new ArrayBuffer(z * (n + 3)), z * 2, n);
  else if (how === 2) v = new C(new ArrayBuffer(z * n, { maxByteLength: z * (n + 8) }));
  else if (how === 3) v = new C(new ArrayBuffer(z * (n + 1), { maxByteLength: z * (n + 8) }), z, n);
  else if (how === 4) v = new C(new SharedArrayBuffer(z * n));
  else v = new C(n);
  for (let i = 0; i < n; i++) v[i] = big ? BigInt(i * 7 - 3) : i * 37.25 - 90;
  if (n > 5 && !big) { v[1] = -1; v[2] = 4294967295; v[3] = NaN; v[4] = 0.1; v[5] = -0; }
  return v; };
const spoil = (k) => { const x = k & 1 ? B : A, b = x && x.buffer; if (!b) return k;
  if (k & 2 && b.resizable) b.resize(k & 4 ? 0 : b.maxByteLength); else if (k & 8 && b.transfer && !(b instanceof SharedArrayBuffer)) b.transfer(); return k; };
const poke = (i) => { if (++hit === 9) spoil(hit * 5 + i); return i; };
const runs = (f, a, b, n, v) => { A = a; B = b; hit = 0; let r; try { r = text(f(a, b, n, v)); } catch (e) { r = '!' + (e instanceof Error ? e.name : text(e)); }
  out.push(r + ' ' + text(a) + ' ' + text(b)); if (out.length > 600) out = [String(out.length), ...out.slice(-20)]; };
const at = (x, i) => x[i], size = (x) => x.length, put = (x, i, y) => { x[i] = y; return x.length; };
class Cell { constructor(x, i, k) { this.x = x[i]; this.k = k; this.all = x; } sum(i) { this.k = this.all[i]; return this.x + this.k * 0.5; } keep(i) { this.all[i] = this.k; return this; } }
const odd = { valueOf() { hit += 3; spoil(hit); return 2; } };
";

const NUMBERS: &[&str] = &[
    "0",
    "1",
    "-1",
    "-0",
    "1.5",
    "255",
    "256",
    "300.5",
    "127.5",
    "NaN",
    "1e10",
    "-3.75",
    "4294967295",
    "2147483648",
    "1e300",
    "0.1",
    "(1/0)",
];

struct Make {
    rng: Rng,
    text: String,
    /// The variables of the loops around the place, the inner one last.
    loops: Vec<&'static str>,
}

impl Make {
    fn array(&mut self) -> &'static str {
        if self.rng.chance(60) { "a" } else { "b" }
    }

    fn index(&mut self) -> String {
        let i = self.loops.last().copied().unwrap_or("n");
        match self.rng.below(16) {
            0..=7 => i.into(),
            8 => format!("{i} + 1"),
            9 => format!("{i} - 1"),
            10 => format!("{i} & 7"),
            11 => format!("({i} * 3) % 11"),
            12 => format!("{i} >> 1"),
            13 => self.rng.pick(&["0", "2", "-1", "n", "1e3"]).into(),
            14 => format!("{}[{i}]", self.array()),
            _ => match self.rng.below(4) {
                0 => "v".into(),
                1 => format!("{i} * 0.5"),
                _ => format!("n - {i}"),
            },
        }
    }

    fn value(&mut self, deep: u32) -> String {
        let i = self.loops.last().copied().unwrap_or("n");
        match self.rng.below(if deep > 2 { 7 } else { 16 }) {
            0 => i.into(),
            1 => "s".into(),
            2 => "t".into(),
            3 => self.rng.pick(NUMBERS).into(),
            4 | 5 => format!("{}[{}]", self.array(), self.index()),
            6 => match self.rng.below(6) {
                0 => "v".into(),
                1 => format!("{}.length", self.array()),
                _ => "k".into(),
            },
            7 => format!(
                "({} | {})",
                self.value(deep + 1),
                self.rng.pick(&["0", "1", "255"])
            ),
            8 => format!(
                "({} >>> {})",
                self.value(deep + 1),
                self.rng.pick(&["0", "1", "24"])
            ),
            9 => format!(
                "Math.{}({})",
                self.rng.pick(&["fround", "sqrt", "floor", "abs"]),
                self.value(deep + 1)
            ),
            10 => format!("at({}, {})", self.array(), self.index()),
            11 => match self.rng.below(3) {
                0 => format!("size({})", self.array()),
                _ => format!(
                    "new Cell({}, {}, {}).sum({})",
                    self.array(),
                    self.index(),
                    self.value(deep + 1),
                    self.index()
                ),
            },
            _ => {
                let (x, y) = (self.value(deep + 1), self.value(deep + 1));
                format!(
                    "({x} {} {y})",
                    self.rng.pick(&["+", "-", "*", "/", "&", "^", "+", "*"])
                )
            }
        }
    }

    fn statement(&mut self, deep: u32) {
        let (a, i) = (self.array(), self.index());
        let v = self.value(1);
        let line = match self.rng.below(18) {
            0..=2 => format!("s += {a}[{i}];"),
            3 | 4 => format!("{a}[{i}] = {v};"),
            5 => format!(
                "{a}[{i}] {}= {v};",
                self.rng.pick(&["+", "-", "*", "|", "^", ">>>"])
            ),
            6 => format!("{a}[{i}]{};", self.rng.pick(&["++", "--"])),
            7 => format!("s ^= {a}[{i}];"),
            8 => format!("t = {v};"),
            9 => format!("s = {v};"),
            10 => format!("t = {a}[{i}] = {v};"),
            11 => format!("{}[{a}[{i}]]++;", self.array()),
            12 if deep < 2 => {
                let test = self.rng.pick(&["<", ">", "===", "!=="]);
                write!(self.text, "if ({a}[{i}] {test} {v}) {{ ").unwrap();
                self.statement(deep + 1);
                self.text.push_str("} else { ");
                self.statement(deep + 1);
                "}".into()
            }
            13 if deep < 2 && self.rng.chance(40) => "poke(s | 0);".into(),
            14 if deep < 2 && !self.loops.is_empty() && self.rng.chance(30) => {
                format!("if ({v} > 1e9) break;")
            }
            15 => format!("s += put({a}, {i}, {v});"),
            16 => format!("t = new Cell({a}, {i}, {v}).keep({i}).k;"),
            _ => format!("s = s * 3 + {a}[{i}] | 0;"),
        };
        self.text.push_str(&line);
        self.text.push(' ');
    }

    fn one_loop(&mut self, deep: usize) {
        let i = ["i", "j", "l"][self.loops.len()];
        let a = self.array();
        let step = self.rng.pick(&["++", "++", "++", " += 2", " += 3"]);
        let head = match self.rng.below(8) {
            0..=3 => format!("for (let {i} = 0; {i} < {a}.length; {i}{step})"),
            4 | 5 => format!("for (let {i} = 0; {i} < n; {i}{step})"),
            6 => format!("for (let {i} = {a}.length - 1; {i} >= 0; {i}--)"),
            _ => format!("for (let {i} = 1, e = {a}.length; {i} <= e; {i}{step})"),
        };
        write!(self.text, "{head} {{ ").unwrap();
        self.loops.push(i);
        for _ in 0..1 + self.rng.below(4) {
            self.statement(0);
        }
        if deep == 0 && self.rng.chance(35) {
            self.one_loop(1);
        }
        self.loops.pop();
        self.text.push_str("} ");
    }
}

/// The script of the program `seed`.
pub fn script(seed: u64) -> String {
    let mut m = Make {
        rng: Rng(seed),
        text: String::from(WORLD),
        loops: Vec::new(),
    };
    for f in 0..3 {
        write!(
            m.text,
            "function f{f}(a, b, n, v) {{ let s = 0, t = 0; const k = {}; ",
            m.rng.pick(NUMBERS)
        )
        .unwrap();
        if m.rng.chance(30) {
            m.statement(1);
        }
        for _ in 0..1 + m.rng.below(2) {
            m.one_loop(0);
        }
        m.text.push_str("return s + 1e-3 * t; }\n");
    }
    // The types with a plain form; the others come later.
    let pair = |m: &mut Make, plain: bool| {
        let types = if plain { 9 } else { 12 };
        let (t, u) = (m.rng.below(types), m.rng.below(types));
        let how = if plain {
            m.rng.below(2)
        } else {
            m.rng.below(5)
        };
        let (n, l) = (m.rng.below(12) + 8, m.rng.below(12) + 8);
        let end = if plain { n } else { m.rng.below(24) };
        let v = match m.rng.below(if plain { 3 } else { 8 }) {
            0 => "1",
            1 => "2.5",
            2 => "0",
            3 => "'1'",
            4 => "odd",
            5 => "undefined",
            6 => "'x'",
            _ => "null",
        };
        let first = match m.rng.below(12) {
            // A store at the length would grow it without end.
            0 if !plain => "Object.preventExtensions([1, 2.5, 3, 4])".to_string(),
            1 if !plain => "'text'".to_string(),
            2 if !plain => format!("make({t}, 0, 0)"),
            _ => format!("make({t}, {n}, {how})"),
        };
        format!("{first}, make({u}, {l}, {how}), {end}, {v}")
    };
    let mut lines = [String::new(), String::new()];
    for f in 0..3 {
        for _ in 0..2 {
            writeln!(lines[0], "  runs(f{f}, {});", pair(&mut m, true)).unwrap();
        }
        for _ in 0..5 {
            writeln!(lines[1], "  runs(f{f}, {});", pair(&mut m, false)).unwrap();
        }
    }
    let [train, more] = lines;
    write!(
        m.text,
        "const train = () => {{\n{train}}};\nconst more = () => {{\n{more}}};\n\
         for (let r = 0; r < 6; r++) train();\n\
         for (let r = 0; r < 3; r++) more();\n\
         for (let r = 0; r < 4; r++) {{ train(); more(); }}\n\
         out.join('\\n');"
    )
    .unwrap();
    m.text
}
