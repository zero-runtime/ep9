//! What a debugger needs of a source text and a [`CompiledUnit`](crate::CompiledUnit) does not
//! hold: the scopes with the home of every binding, and the spans that correct a statement
//! position. Plain data, not part of any unit and not serialized: `ep9_frontend::debug_info`
//! makes it from the text again when a debugger asks, and `ep9_vm` (`debug/`) reads it.
//!
//! ```text
//! source text --ep9_frontend::debug_info (parse, scope pass)--> DebugInfo
//!                                         ids and homes are those of the unit of the same text
//! ```

/// The debug information of one source text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugInfo {
    /// One entry per function, by function id of the unit.
    pub functions: Vec<DebugFunction>,
    /// Every scope, a parent before its children.
    pub scopes: Vec<DebugScope>,
    /// The `return` statements: (start, end), sorted by the start.
    pub returns: Vec<(u32, u32)>,
    /// The declarators with an initializer: (start, start of the initializer), sorted by the
    /// start.
    pub initializers: Vec<(u32, u32)>,
}

/// A function of a [`DebugInfo`]. Offsets are UTF-8 byte offsets of the source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DebugFunction {
    /// The start of the function (of its parameters, for a method).
    pub start: u32,
    /// One past its last byte.
    pub end: u32,
    /// Where control leaves the function with no `return` statement: its `}`, or its end when
    /// the body has no braces. For the field initializers of a class the end of the last one, and for
    /// a constructor that the text does not have the start of the class.
    pub leave: u32,
    /// The scope of the parameters, an index of [`DebugInfo::scopes`].
    pub scope: u32,
}

/// What a [`DebugScope`] is for a debugger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugScopeKind {
    /// The top level of a script, a module or eval code.
    Top,
    /// The parameters and the body of a function.
    Function,
    /// The name of a function expression.
    FunctionName,
    /// A block, a loop head, a `switch`, a class or a static block.
    Block,
    /// A `catch` clause.
    Catch,
    /// A `with` statement: its object is the environment.
    With,
}

/// One scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugScope {
    /// The kind.
    pub kind: DebugScopeKind,
    /// The function whose code runs in it.
    pub function: u32,
    /// The enclosing scope, across functions.
    pub parent: Option<u32>,
    /// The start of the scope node.
    pub start: u32,
    /// One past its last byte.
    pub end: u32,
    /// The scope id in the unit of the context that the scope has at run time.
    pub context: Option<u32>,
    /// The names that the source declares here, and `this` where a closure or eval code reads it.
    pub bindings: Vec<DebugBinding>,
}

/// One binding of a [`DebugScope`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugBinding {
    /// The name.
    pub name: String,
    /// Where the value is.
    pub home: DebugHome,
    /// An assignment in the source would throw or do nothing.
    pub constant: bool,
}

/// Where the value of a binding is at run time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugHome {
    /// Register `r<n>` of the frame.
    Register(u32),
    /// Parameter `a<n>` of the frame.
    Parameter(u32),
    /// This slot of the context of the scope.
    Context(u32),
    /// A property of the global object.
    Global,
    /// The script-level lexical binding of this name.
    GlobalLexical,
    /// This cell of the module.
    Module(i32),
    /// The receiver of the frame.
    Receiver,
    /// The function of the frame: the own name of a function expression.
    Callee,
}
