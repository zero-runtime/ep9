//! What the step knows of one value: a set of kinds, and the objects of the program that it can be.
//!
//! ```text
//!  Val { bits, objs }      bits: the kinds that some line of the program gives this value
//!                          objs: up to 4 objects of `heap.rs` (a class instance, a literal, a function, ..)
//!  no bit                  no line was seen yet that gives the value
//!  ANY                     code that the step can not see may give it too
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | V1 | A value only grows: [`Val::join`] never takes a kind away. So the rounds over the program end |
//! | V2 | More than [`MOST`] objects: the list is dropped and [`MANY`] stays |
//! | V3 | The four number bits say where a number is in its range: [`INT`] a small whole number (a counter, a length, a constant), [`FULL`] any int32 (a bit operation gave it), [`WIDE`] whole, but maybe past int32 (a sum over a loop), [`FRACTION`] any other number. The hint of an operation comes from them |
//! | V4 | [`LOOP`] is on a number that the loop around it changes. A sum of it and a value that is no constant grows with each pass, so it is [`WIDE`] (`number.rs`). A counter (`i++`, `i += 2`) has no [`HOT`]: `i * n` is an index and stays small |
//! | V5 | [`VARIES`]: the number is no constant of the text |
//! | V6 | `from` is the cell of `heap.rs` that a number was read from, also after a sum with another number. A store of it back into the cell is a sum that grows (`total += x`), so the cell is [`WIDE`], or [`FULL`] if the sum was cut (`t = (t + x) \| 0`) |
//! | V7 | With [`CONSTANT`], `from` is a constant of the text: the value of a number, or the name (`program.rs`) of a string or a symbol |
//! | V8 | [`SELF`] marks the `this` of a function in its registers. So the stores of a constructor are known (`layout.rs`) also when it is the parent of more classes than a value names |

/// A small whole number.
pub(crate) const INT: u32 = 1 << 0;
/// Any int32.
pub(crate) const FULL: u32 = 1 << 1;
/// A whole number that may be past int32.
pub(crate) const WIDE: u32 = 1 << 2;
/// A number that may have a fraction.
pub(crate) const FRACTION: u32 = 1 << 3;
/// `undefined`.
pub(crate) const UNDEFINED: u32 = 1 << 4;
/// `null`.
pub(crate) const NULL: u32 = 1 << 5;
/// `true` or `false`.
pub(crate) const BOOLEAN: u32 = 1 << 6;
/// A string.
pub(crate) const STRING: u32 = 1 << 7;
/// A symbol.
pub(crate) const SYMBOL: u32 = 1 << 8;
/// A BigInt.
pub(crate) const BIGINT: u32 = 1 << 9;
/// An object that the step does not follow.
pub(crate) const OBJECT: u32 = 1 << 10;
/// More objects than [`MOST`].
pub(crate) const MANY: u32 = 1 << 11;
/// Code outside of the program, or a line that the step does not follow, may give the value.
pub(crate) const ANY: u32 = 1 << 12;
/// The value comes from a guess by the name of a property alone.
pub(crate) const NAMED: u32 = 1 << 13;
/// The loop around the line changes this number (rule V4).
pub(crate) const LOOP: u32 = 1 << 14;
/// The number is no constant of the text (rule V5).
pub(crate) const VARIES: u32 = 1 << 15;

/// The number grows with each pass of the loop (`number.rs`, rules N2 and N3).
pub(crate) const GROWS: u32 = 1 << 16;

/// The number is a sum or a product with a number that is no constant (rule V6).
pub(crate) const SUM: u32 = 1 << 17;

/// The register that the number comes from changes in the loop, and not only by a constant step (rule V4).
pub(crate) const HOT: u32 = 1 << 18;

/// The sum was cut to int32 (rule V6).
pub(crate) const CUT: u32 = 1 << 19;

/// The value is the `this` of the function at hand (rule V8).
pub(crate) const SELF: u32 = 1 << 20;

/// The number may be negative (or `-0`). Kept in cells and across loops, as the other range bits.
pub(crate) const NEG: u32 = 1 << 21;

/// In [`Val::from`]: the rest is a constant of the text (rule V7).
pub(crate) const CONSTANT: u32 = 1 << 31;

/// Any int32 value.
pub(crate) const INT32: u32 = INT | FULL;
/// Any number.
pub(crate) const NUMBER: u32 = INT | FULL | WIDE | FRACTION;
/// `undefined` or `null`.
pub(crate) const NULLISH: u32 = UNDEFINED | NULL;
/// The kinds, with no mark.
pub(crate) const KINDS: u32 = NUMBER | NULLISH | BOOLEAN | STRING | SYMBOL | BIGINT | OBJECT | MANY;

/// The most objects that a value names (rule V2): the number of cases of a site.
pub(crate) const MOST: usize = 4;

/// An object of `heap.rs`; 0 is none.
pub(crate) type Obj = u32;

/// See the module docs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Val {
    pub bits: u32,
    /// Rule V6; 0 is none.
    pub from: u32,
    /// Ascending, then 0.
    objs: [Obj; MOST],
}

impl Val {
    /// No line gives this value yet.
    pub const NONE: Val = Val {
        bits: 0,
        from: 0,
        objs: [0; MOST],
    };

    pub const fn of(bits: u32) -> Val {
        Val {
            bits,
            from: 0,
            objs: [0; MOST],
        }
    }

    /// A constant of the text (rule V7).
    pub const fn constant(bits: u32, k: u32) -> Val {
        Val {
            bits,
            from: CONSTANT | k,
            objs: [0; MOST],
        }
    }

    /// The constant index that the value is.
    pub fn index(&self) -> Option<u32> {
        (self.from & CONSTANT != 0 && self.bits & KINDS == INT).then_some(self.from & !CONSTANT)
    }

    /// The name that the value is.
    pub fn name(&self) -> Option<u32> {
        let kind = self.bits & (KINDS | ANY);
        (self.from & CONSTANT != 0 && (kind == STRING || kind == SYMBOL))
            .then_some(self.from & !CONSTANT)
    }

    pub const fn object(o: Obj) -> Val {
        Val {
            bits: 0,
            from: 0,
            objs: [o, 0, 0, 0],
        }
    }

    /// The objects.
    pub fn objs(&self) -> &[Obj] {
        let n = self.objs.iter().position(|&o| o == 0).unwrap_or(MOST);
        &self.objs[..n]
    }

    /// True if no line gives the value.
    pub fn is_none(&self) -> bool {
        self.bits & (KINDS | ANY) == 0 && self.objs[0] == 0
    }

    pub fn has(&self, bits: u32) -> bool {
        self.bits & bits != 0
    }

    /// The value is an object in every case that was seen.
    pub fn only_objs(&self) -> bool {
        self.objs[0] != 0 && self.bits & KINDS == 0
    }

    /// The value with other marks and kinds taken away.
    pub fn without(mut self, bits: u32) -> Val {
        self.bits &= !bits;
        self
    }

    pub fn with(mut self, bits: u32) -> Val {
        self.bits |= bits;
        self
    }

    /// The value with no source (rules V6 and V7).
    pub fn plain(mut self) -> Val {
        self.from = 0;
        self
    }

    /// The kinds alone.
    pub fn kinds(self) -> Val {
        Val::of(self.bits)
    }

    /// The objects alone.
    pub fn objects(mut self) -> Val {
        self.bits &= MANY;
        self.plain()
    }

    /// The value, if it is one of these kinds.
    pub fn only(self, bits: u32) -> Val {
        if self.has(ANY) {
            return Val::of(self.bits & bits | ANY);
        }
        Val::of(self.bits & bits)
    }

    /// The kinds of a value that is used as an operand: `undefined` and `null` go, if there is another
    /// kind. The lines of a program test for them before they use the value.
    pub fn used(self) -> Val {
        if self.objs[0] != 0 || self.bits & (KINDS & !NULLISH) != 0 {
            self.without(NULLISH)
        } else {
            self
        }
    }

    /// Both (rule V1).
    #[must_use]
    pub fn join(self, other: Val) -> Val {
        if other == Val::NONE {
            return self;
        }
        if self == Val::NONE {
            return other;
        }
        let bits = self.bits | other.bits;
        let from = if self.from == other.from {
            self.from
        } else {
            0
        };
        if bits & MANY != 0 {
            return Val::of(bits);
        }
        if other.objs[0] == 0 || self.objs == other.objs {
            return Val {
                bits,
                from,
                objs: self.objs,
            };
        }
        if self.objs[0] == 0 {
            return Val {
                bits,
                from,
                objs: other.objs,
            };
        }
        let (mut objs, mut n) = ([0; MOST], 0);
        let (mut a, mut b) = (
            self.objs().iter().peekable(),
            other.objs().iter().peekable(),
        );
        loop {
            let o = match (a.peek(), b.peek()) {
                (Some(&&x), Some(&&y)) => {
                    if x <= y {
                        a.next();
                    }
                    if y <= x {
                        b.next();
                    }
                    x.min(y)
                }
                (Some(&&x), None) => {
                    a.next();
                    x
                }
                (None, Some(&&y)) => {
                    b.next();
                    y
                }
                (None, None) => break,
            };
            if n == MOST {
                return Val::of(bits | MANY);
            }
            objs[n] = o;
            n += 1;
        }
        Val { bits, from, objs }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_keeps_both_sides_and_only_grows() {
        let a = Val::object(3).join(Val::of(NULL));
        let b = Val::object(1).join(Val::object(3));
        let j = a.join(b);
        assert_eq!((j.bits, j.objs()), (NULL, &[1, 3][..]));
        assert_eq!(j.join(a), j);
        assert_eq!(b.join(a), j);
    }

    #[test]
    fn a_fifth_object_drops_the_list_for_good() {
        let four = (1..=4).fold(Val::NONE, |v, o| v.join(Val::object(o)));
        assert_eq!(four.objs(), &[1, 2, 3, 4]);
        let five = four.join(Val::object(5));
        assert_eq!((five.bits, five.objs()), (MANY, &[][..]));
        assert_eq!(five.join(Val::object(1)), five);
    }

    #[test]
    fn an_operand_has_no_nullish_kind_beside_another_one() {
        assert_eq!(Val::of(INT | UNDEFINED).used(), Val::of(INT));
        assert_eq!(Val::object(1).with(NULL).used(), Val::object(1));
        assert_eq!(Val::of(UNDEFINED).used(), Val::of(UNDEFINED));
        assert_eq!(Val::of(UNDEFINED | ANY).used(), Val::of(UNDEFINED | ANY));
    }
}
