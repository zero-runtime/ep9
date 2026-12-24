//! What a value is: its machine form ([`Repr`]), how sure its type is ([`Trust`]) and its type
//! ([`Ty`], a bit set).
//!
//! ```text
//!  Repr   Tagged | Int32 | Bool | Float64 | Raw | None      the form in a register
//!  Trust  Proven ⊑ Predicted(source) ⊑ Unknown              a phi takes the weakest of its inputs
//!  Ty     INT32 DOUBLE BOOL UNDEFINED NULL STRING OBJECT ARRAY FUNCTION OTHER HOLE
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | T1 | A type is what the value **is** at that node, never a hope: a guard node has the narrow type because the code leaves when the check fails |
//! | T2 | `INT32` is an int32 Value or an [`Repr::Int32`]; `DOUBLE` is a number whose Value is a double. A [`Repr::Float64`] has both bits: 5.0 boxes to an int32 Value |
//! | T3 | `HOLE` is the hole Value. A binding before its declaration and a field that is not filled can hold it |

use core::fmt;

use ep9_facts::FactSource;

/// The machine form of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Repr {
    /// A Value (NaN boxed), in a general register.
    Tagged,
    /// An int32 in the low 32 bits of a general register. The high bits are junk.
    Int32,
    /// 0 or 1 in the low 32 bits of a general register. The high bits are junk.
    Bool,
    /// A double, in a double register.
    Float64,
    /// An untagged address inside a cell. It must not live across a safepoint.
    Raw,
    /// No value: effects and control.
    None,
}

impl Repr {
    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            Repr::Tagged => "tagged",
            Repr::Int32 => "int32",
            Repr::Bool => "bool",
            Repr::Float64 => "float64",
            Repr::Raw => "raw",
            Repr::None => "none",
        }
    }

    /// True if a deopt record or a frame slot can take the value: it boxes with no allocation.
    pub const fn is_js(self) -> bool {
        matches!(
            self,
            Repr::Tagged | Repr::Int32 | Repr::Bool | Repr::Float64
        )
    }
}

/// How sure a type is (H30). The order is `Proven` ⊑ `Predicted` ⊑ `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trust {
    /// It holds for every input, by the language or by the op.
    Proven,
    /// A fact says so, and a guard above the use checks it.
    Predicted(FactSource),
    /// Nothing is known.
    Unknown,
}

impl Trust {
    /// The place in the order: a larger rank is weaker.
    pub const fn rank(self) -> u8 {
        match self {
            Trust::Proven => 0,
            Trust::Predicted(FactSource::Runtime) => 1,
            Trust::Predicted(FactSource::Profiled) => 2,
            Trust::Predicted(FactSource::Hinted) => 3,
            Trust::Unknown => 4,
        }
    }

    /// The weaker of the two.
    pub const fn join(self, other: Trust) -> Trust {
        if self.rank() >= other.rank() {
            self
        } else {
            other
        }
    }

    /// The name in a printed graph.
    pub const fn name(self) -> &'static str {
        match self {
            Trust::Proven => "proven",
            Trust::Predicted(s) => s.name(),
            Trust::Unknown => "unknown",
        }
    }
}

/// A set of JS types.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ty(u16);

impl Ty {
    /// No value: code with an input of this type does not run.
    pub const NONE: Ty = Ty(0);
    /// A number whose Value is an int32.
    pub const INT32: Ty = Ty(1 << 0);
    /// A number whose Value is a double.
    pub const DOUBLE: Ty = Ty(1 << 1);
    /// `true` or `false`.
    pub const BOOL: Ty = Ty(1 << 2);
    /// `undefined`.
    pub const UNDEFINED: Ty = Ty(1 << 3);
    /// `null`.
    pub const NULL: Ty = Ty(1 << 4);
    /// A string.
    pub const STRING: Ty = Ty(1 << 5);
    /// An object that is no Array and no function.
    pub const OBJECT: Ty = Ty(1 << 6);
    /// An Array.
    pub const ARRAY: Ty = Ty(1 << 7);
    /// A function.
    pub const FUNCTION: Ty = Ty(1 << 8);
    /// A symbol, a BigInt, or a cell that JS does not see (a context).
    pub const OTHER: Ty = Ty(1 << 9);
    /// The hole.
    pub const HOLE: Ty = Ty(1 << 10);

    /// Any number.
    pub const NUMBER: Ty = Ty(Ty::INT32.0 | Ty::DOUBLE.0);
    /// `undefined` or `null`.
    pub const NULLISH: Ty = Ty(Ty::UNDEFINED.0 | Ty::NULL.0);
    /// Any object.
    pub const RECEIVER: Ty = Ty(Ty::OBJECT.0 | Ty::ARRAY.0 | Ty::FUNCTION.0);
    /// Any cell.
    pub const CELL: Ty = Ty(Ty::RECEIVER.0 | Ty::STRING.0 | Ty::OTHER.0);
    /// Any Value but the hole.
    pub const ANY: Ty = Ty(Ty::TOP.0 & !Ty::HOLE.0);
    /// Any Value.
    pub const TOP: Ty = Ty((1 << 11) - 1);

    /// Each single type with its name, in bit order.
    pub const BITS: [(Ty, &'static str); 11] = [
        (Ty::INT32, "int32"),
        (Ty::DOUBLE, "double"),
        (Ty::BOOL, "bool"),
        (Ty::UNDEFINED, "undefined"),
        (Ty::NULL, "null"),
        (Ty::STRING, "string"),
        (Ty::OBJECT, "object"),
        (Ty::ARRAY, "array"),
        (Ty::FUNCTION, "function"),
        (Ty::OTHER, "other"),
        (Ty::HOLE, "hole"),
    ];

    /// The types of both sets.
    pub const fn union(self, other: Ty) -> Ty {
        Ty(self.0 | other.0)
    }

    /// The types in each of the two sets.
    pub const fn intersect(self, other: Ty) -> Ty {
        Ty(self.0 & other.0)
    }

    /// The types that are not in `other`.
    pub const fn without(self, other: Ty) -> Ty {
        Ty(self.0 & !other.0)
    }

    /// True if each type of `self` is in `other`.
    pub const fn is(self, other: Ty) -> bool {
        self.0 & !other.0 == 0
    }

    /// True if no type is in both sets: the two values can never be of one type.
    pub const fn disjoint(self, other: Ty) -> bool {
        self.0 & other.0 == 0
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (set, name) in [
            (Ty::NONE, "-"),
            (Ty::TOP, "top"),
            (Ty::ANY, "any"),
            (Ty::NUMBER, "number"),
            (Ty::NULLISH, "nullish"),
            (Ty::RECEIVER, "receiver"),
            (Ty::CELL, "cell"),
        ] {
            if *self == set {
                return f.write_str(name);
            }
        }
        let mut first = true;
        for (bit, name) in Ty::BITS {
            if bit.is(*self) {
                if !first {
                    f.write_str("|")?;
                }
                first = false;
                f.write_str(name)?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ty({self})")
    }
}
