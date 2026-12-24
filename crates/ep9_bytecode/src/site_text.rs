//! What the source text says at an instruction that throws a TypeError: the words that V8 puts in
//! the message (`x.y is not a function`, `Cannot destructure property 'a' of 'x' as it is
//! undefined.`). Test frameworks and programs read these texts.
//!
//! ```text
//! VM: an operand has no [[Call]], [[Construct]] or @@iterator, or is null or undefined in an
//!     object pattern, at (unit, function, offset)
//!       |  SiteTextHook (the VM keeps the last answers)
//!       v
//! front end: reads the callee there, or parses that function again ──> SiteText
//!       |
//!       v
//! VM: SiteText + the value ──> the message
//! ```
//!
//! The compiler writes nothing for this: a unit has its source text and the position table, and a
//! program that throws no such error pays nothing.

use crate::operand::FunctionId;
use crate::unit::CompiledUnit;

/// The words for the message ([`SiteTextHook`]). Texts are as V8 prints expressions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SiteText {
    /// The operand: the callee of a call or a construct, or the operand of `for-of`, of `yield*`,
    /// of a spread element or of an array pattern (`{0} is not iterable`).
    Operand(String),
    /// The operand of an iteration is a call or a construct of this callee (`{0} is not a function
    /// or its return value is not iterable`).
    CallResult(String),
    /// The operand of the last argument, a spread argument.
    SpreadArgument(String),
    /// An iteration that shows the value and not the text.
    Value,
    /// An iteration of the result of this callee, with the text of an iteration that shows the
    /// value.
    Callee(String),
    /// An array pattern in the object pattern of a declaration, whose initializer is this.
    Nested(String),
    /// An object pattern that reads the property `name` first. `of`: the text of the value;
    /// `None`: a parameter, which shows the value.
    Property {
        /// The first property.
        name: String,
        /// The text of the value.
        of: Option<String>,
    },
    /// An object pattern with no plain name first.
    Pattern {
        /// The text of the value.
        of: Option<String>,
    },
    /// A read or a write (`set`) of a private accessor `name` that has no getter or no setter.
    PrivateAccessor {
        /// The name with its `#`.
        name: String,
        /// A write.
        set: bool,
    },
    /// An object pattern whose first step reads this property as a property access does.
    Read(String),
}

impl SiteText {
    /// The bytes of its texts.
    #[must_use]
    pub fn text_len(&self) -> usize {
        match self {
            SiteText::Value => 0,
            SiteText::Operand(s)
            | SiteText::CallResult(s)
            | SiteText::SpreadArgument(s)
            | SiteText::Callee(s)
            | SiteText::Nested(s)
            | SiteText::Read(s)
            | SiteText::PrivateAccessor { name: s, .. } => s.len(),
            SiteText::Property { name, of } => name.len() + of.as_ref().map_or(0, String::len),
            SiteText::Pattern { of } => of.as_ref().map_or(0, String::len),
        }
    }
}

/// The words for the instruction of `function` that holds the bytecode offset `offset`. `None`: the
/// unit has no text, or the front end is not certain; the message then shows the value.
pub type SiteTextHook =
    fn(unit: &CompiledUnit, function: FunctionId, offset: u32) -> Option<SiteText>;
