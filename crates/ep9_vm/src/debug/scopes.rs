//! The scopes of a frame, from the innermost to the global object.
//!
//! ```text
//! frame at source position p of function F
//!   the scopes of F that hold p (DebugInfo)        each with its context, if it has one now: the frame's context
//!     block | catch: with a binding of the text      chain, compared by the scope descriptor
//!     function and its body: one `local`
//!   the contexts outside of F, from the chain      closure | block | catch | with | module; names from the descriptor
//!   the script's `let` and `const`                 script (if there is one)
//!   the global object                              global
//! ```
//!
//! A binding of F has its home from the scope pass: a register, an argument slot or a context slot. A
//! binding outside of F that no closure uses has no home any more, and is left out, as in V8.

use ep9_bytecode::{DebugHome, DebugScope, DebugScopeKind, UnitString};

use crate::abi::{Cx, Local};
use crate::frame::{HOLE, UNDEFINED, slot};
use crate::function_info::fi_flags;
use crate::kinds;
use crate::object;
use crate::runtime::Runtime;
use crate::{module, props};

use super::frames::RawFrame;
use super::{DEBUGGER_BINDING_WRITE, DebugCx, Debugger, Place, Script, pop_fuse};

/// What a scope is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScopeKind {
    /// The function of the frame, or the top level of its script.
    Local,
    /// A block.
    Block,
    /// A `catch` clause.
    Catch,
    /// A function around the function of the frame.
    Closure,
    /// The object of a `with` statement.
    With,
    /// The top level of the module.
    Module,
    /// The `let`, `const` and `class` bindings of the scripts.
    Script,
    /// The global object.
    Global,
}

/// A scope of a frame, for a client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// What it is.
    pub kind: ScopeKind,
    /// The name of the function of a [`ScopeKind::Local`] or [`ScopeKind::Closure`].
    pub name: String,
    /// It is an object ([`DebugCx::scope_object`]), a [`ScopeKind::With`] or a
    /// [`ScopeKind::Global`]; every other scope has bindings.
    pub is_object: bool,
    /// The text of the scope, for the scopes of the function of the frame.
    pub range: Option<(Place, Place)>,
    /// The names of its bindings and where each one is.
    pub bindings: Vec<(String, BindingHome)>,
}

/// Where the value of a binding is, for a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindingHome {
    /// In the frame: a register or an argument.
    Frame,
    /// In a context, because a closure uses it.
    Context,
    /// In the record of the module.
    Module,
    /// In the scope of the scripts.
    Script,
}

/// Why [`DebugCx::write`] stored nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WriteError {
    /// The scope has no binding of that name.
    NoBinding,
    /// The binding is a register of a frame of optimized or AOT code: the code may not read it again.
    FrameNotInterpreted,
    /// A binding that no debugger write can reach: `this`, an import, a property of the global object
    /// or of a `with` object.
    NotWritable,
}

/// Where the value of a binding is.
#[derive(Clone, Copy)]
pub(super) enum Home {
    /// Word `i` of the frame.
    Frame(isize),
    /// Slot `i` of a context.
    Context(u64, u32),
    /// A cell of a module record: below 0 an import.
    Module(u64, i32),
    /// A property of the script scope record of the realm of the frame, by its atom.
    Script(u64),
    Receiver,
    Callee,
}

pub(super) struct Binding {
    pub name: String,
    pub home: Home,
    /// An assignment in the source throws, or does nothing (`own_name`).
    pub constant: bool,
    /// The name of a function expression inside of it: sloppy code can assign to it, with no effect.
    pub own_name: bool,
}

impl Binding {
    /// `None` for what is no variable: `this`, and the own name of a function expression.
    fn note(self) -> Option<(String, BindingHome)> {
        let home = match self.home {
            Home::Frame(_) => BindingHome::Frame,
            Home::Context(..) => BindingHome::Context,
            Home::Module(..) => BindingHome::Module,
            Home::Script(_) => BindingHome::Script,
            Home::Receiver | Home::Callee => return None,
        };
        (self.name != "this").then_some((self.name, home))
    }
}

pub(super) struct RawScope {
    pub kind: ScopeKind,
    name: String,
    object: Option<u64>,
    range: Option<(u32, u32)>,
    pub bindings: Vec<Binding>,
}

/// The value at `home`, the hole before its declaration ran.
pub(super) fn read(frame: &RawFrame, home: Home) -> u64 {
    match home {
        Home::Frame(i) => frame.word(i),
        Home::Context(c, i) => object::context_get(c, i).unwrap_or(HOLE),
        Home::Module(m, cell) => module::cell_get(m, cell).unwrap_or(HOLE),
        Home::Script(name) => props::own_get(frame.globals().1, name).map_or(HOLE, |(v, _)| v),
        Home::Receiver => frame.receiver(),
        Home::Callee => frame.word(slot::CALLEE),
    }
}

/// A name of the text, not one that the front end made (`#x` is private, `.x` internal).
fn is_named(name: &str) -> bool {
    !name.starts_with(['#', '.', '*'])
}

fn text(s: &UnitString) -> String {
    match s {
        UnitString::Latin1(b) => b.iter().map(|&c| char::from(c)).collect(),
        UnitString::Utf16(u) => String::from_utf16_lossy(u),
    }
}

/// The indexes of the scopes of function `id` that hold the source position `at`, the innermost
/// first. The function scope is always there.
fn around(scopes: &[DebugScope], id: u32, root: u32, at: u32) -> Vec<usize> {
    let mut inner = root as usize;
    // A child comes after its parent, so the last one that holds the position is the innermost.
    for (i, s) in scopes.iter().enumerate() {
        if s.function == id && s.start <= at && at < s.end && i >= inner {
            inner = i;
        }
    }
    let mut chain = Vec::new();
    let mut next = Some(inner);
    while let Some(i) = next.filter(|&i| scopes[i].function == id) {
        chain.push(i);
        next = scopes[i].parent.map(|p| p as usize);
    }
    chain
}

/// The scopes of `frame`.
pub(super) fn of(debugger: &Debugger<'_>, frame: &RawFrame) -> Vec<RawScope> {
    let rt = debugger.rt;
    let script = debugger
        .d
        .script(frame.script)
        .expect("a script of a frame");
    // SAFETY: a unit lives until the isolate drops, and its box does not move.
    let unit = unsafe { &*rt.unit(script.unit.get()) };
    let id = frame.info().function_id;
    let mut found: Vec<RawScope> = Vec::new();
    let mut context = frame.word(slot::CONTEXT);
    let info = debugger.info(&script);
    if let Some(info) = info.as_deref()
        && let Some(function) = info.functions.get(id as usize)
    {
        let at = frame.info().source_offset(frame.offset).unwrap_or(0);
        let chain = around(&info.scopes, id, function.scope, at);
        let descriptor = |i: usize| {
            let scope = info.scopes[i].context?;
            unit.unit.scopes.get(scope as usize)
        };
        for (k, &i) in chain.iter().enumerate() {
            let scope = &info.scopes[i];
            // The context of this scope, if the chain has it: before it only contexts that the
            // position says nothing about (none in practice), after it those of the scopes around.
            let mut own = None;
            if let Some(want) = descriptor(i) {
                let mut c = context;
                while kinds::is_context(c) {
                    let (_, here) = object::context_scope(c);
                    if core::ptr::eq(here, want) {
                        own = Some(c);
                        context = object::context_previous(c);
                        break;
                    }
                    if chain[k..]
                        .iter()
                        .any(|&o| descriptor(o).is_some_and(|o| core::ptr::eq(o, here)))
                    {
                        break;
                    }
                    c = object::context_previous(c);
                }
            }
            let record = module::module_of_context(frame.word(slot::CONTEXT), 0);
            let bindings: Vec<Binding> = scope
                .bindings
                .iter()
                .filter_map(|b| {
                    let home = match b.home {
                        DebugHome::Register(n) => Home::Frame(n as isize),
                        DebugHome::Parameter(n) => Home::Frame(slot::PARAM0 - n as isize),
                        DebugHome::Context(n) => Home::Context(own?, n),
                        DebugHome::Module(cell) => Home::Module(record?, cell),
                        DebugHome::Receiver => Home::Receiver,
                        DebugHome::Callee => Home::Callee,
                        // They are in the script scope and in the global object.
                        DebugHome::Global | DebugHome::GlobalLexical => return None,
                    };
                    Some(Binding {
                        name: b.name.clone(),
                        home,
                        constant: b.constant,
                        own_name: scope.kind == DebugScopeKind::FunctionName,
                    })
                })
                .collect();
            let kind = match scope.kind {
                DebugScopeKind::Block => ScopeKind::Block,
                DebugScopeKind::Catch => ScopeKind::Catch,
                DebugScopeKind::With => ScopeKind::With,
                DebugScopeKind::Top if script.module => ScopeKind::Module,
                DebugScopeKind::Top | DebugScopeKind::Function | DebugScopeKind::FunctionName => {
                    ScopeKind::Local
                }
            };
            match kind {
                ScopeKind::Local => match found.last_mut() {
                    // The body, the parameters and the own name of a function are one scope.
                    Some(last) if last.kind == ScopeKind::Local => {
                        for b in bindings {
                            if !last.bindings.iter().any(|o| o.name == b.name) {
                                last.bindings.push(b);
                            }
                        }
                    }
                    _ => found.push(RawScope {
                        kind,
                        name: if id == 0 {
                            String::new()
                        } else {
                            frame.info().name.as_str().to_owned()
                        },
                        object: None,
                        range: Some((function.start, function.end)),
                        bindings,
                    }),
                },
                ScopeKind::With => found.push(RawScope {
                    kind,
                    name: String::new(),
                    object: own.and_then(|c| object::context_get(c, 0)),
                    range: Some((scope.start, scope.end)),
                    bindings: Vec::new(),
                }),
                _ if bindings.is_empty() && kind != ScopeKind::Module => {}
                _ => found.push(RawScope {
                    kind,
                    name: String::new(),
                    object: None,
                    range: Some((scope.start, scope.end)),
                    bindings,
                }),
            }
        }
        // The context of a scope of this function that the position does not name.
        while kinds::is_context(context) {
            let (_, here) = object::context_scope(context);
            let own = info.scopes.iter().any(|s| {
                s.function == id
                    && s.context
                        .and_then(|c| unit.unit.scopes.get(c as usize))
                        .is_some_and(|d| core::ptr::eq(d, here))
            });
            if !own {
                break;
            }
            context = object::context_previous(context);
        }
    }
    outside(&mut found, debugger, &script, context);
    let (global, lexical) = frame.globals();
    if let Some(script_scope) = script_scope(lexical) {
        found.push(script_scope);
    }
    found.push(RawScope {
        kind: ScopeKind::Global,
        name: String::new(),
        object: Some(global),
        range: None,
        bindings: Vec::new(),
    });
    found
}

/// The scopes of the contexts from `context` out, and of the module record at the end of the chain.
fn outside(found: &mut Vec<RawScope>, debugger: &Debugger<'_>, script: &Script, mut context: u64) {
    use ep9_bytecode::ScopeKind as Kind;
    let mut in_module = false;
    while kinds::is_context(context) {
        let (owner, scope) = object::context_scope(context);
        let kind = match scope.kind {
            Kind::With => ScopeKind::With,
            Kind::Catch => ScopeKind::Catch,
            Kind::Block | Kind::Class => ScopeKind::Block,
            Kind::Module => ScopeKind::Module,
            Kind::Script | Kind::Eval | Kind::Function => ScopeKind::Closure,
        };
        if kind == ScopeKind::With {
            found.push(RawScope {
                kind,
                name: String::new(),
                object: object::context_get(context, 0),
                range: None,
                bindings: Vec::new(),
            });
        } else {
            let bindings: Vec<Binding> = scope
                .slots
                .iter()
                .zip(0..)
                .map(|(s, i)| Binding {
                    name: text(&owner.unit.strings[s.name.index()]),
                    home: Home::Context(context, i),
                    constant: matches!(
                        s.mode,
                        ep9_bytecode::VariableMode::Const
                            | ep9_bytecode::VariableMode::FunctionName
                    ),
                    own_name: s.mode == ep9_bytecode::VariableMode::FunctionName,
                })
                .filter(|b| is_named(&b.name))
                .collect();
            in_module |= kind == ScopeKind::Module;
            if !bindings.is_empty() || kind == ScopeKind::Module {
                found.push(RawScope {
                    kind,
                    name: String::new(),
                    object: None,
                    range: None,
                    bindings,
                });
            }
        }
        context = object::context_previous(context);
    }
    // The cells of the module: bindings that another module can see.
    if !script.module {
        return;
    }
    let Some(record) = module::module_of_context(context, 0) else {
        return;
    };
    let Some(info) = debugger.info(script) else {
        return;
    };
    let cells = info.scopes[0].bindings.iter().filter_map(|b| match b.home {
        DebugHome::Module(cell) => Some(Binding {
            name: b.name.clone(),
            home: Home::Module(record, cell),
            constant: b.constant,
            own_name: false,
        }),
        _ => None,
    });
    // The frame of the module body has them from its own scope.
    if found
        .iter()
        .any(|s| s.kind == ScopeKind::Module && s.range.is_some())
    {
        return;
    }
    if in_module {
        if let Some(scope) = found.iter_mut().rfind(|s| s.kind == ScopeKind::Module) {
            scope.bindings.extend(cells);
        }
        return;
    }
    let bindings: Vec<Binding> = cells.collect();
    if !bindings.is_empty() {
        found.push(RawScope {
            kind: ScopeKind::Module,
            name: String::new(),
            object: None,
            range: None,
            bindings,
        });
    }
}

/// The lexical bindings of the scripts of a realm, if there is one.
fn script_scope(record: u64) -> Option<RawScope> {
    let bindings: Vec<Binding> = (0..props::own_count(record))
        .map(|i| props::own_entry(record, i))
        .filter(|&(key, _, _)| kinds::is_string(key))
        .map(|(key, _, attributes)| Binding {
            name: crate::string::to_rust_string(key),
            home: Home::Script(key),
            constant: attributes & object::attr::WRITABLE == 0,
            own_name: false,
        })
        .filter(|b| is_named(&b.name))
        .collect();
    (!bindings.is_empty()).then_some(RawScope {
        kind: ScopeKind::Script,
        name: String::new(),
        object: None,
        range: None,
        bindings,
    })
}

impl RawScope {
    /// The binding of `this`, if the scope has one.
    fn this(&self) -> Option<Home> {
        self.bindings
            .iter()
            .find(|b| b.name == "this")
            .map(|b| b.home)
    }
}

/// `this` in the frame.
pub(super) fn this(debugger: &Debugger<'_>, frame: &RawFrame, scopes: &[RawScope]) -> u64 {
    let info = frame.info();
    let in_eval = || {
        let script = debugger.d.script(frame.script);
        info.function_id == 0 && script.is_some_and(|s| s.is_direct_eval())
    };
    let value = if info.flags & fi_flags::ARROW != 0 || in_eval() {
        // The function around it that has a `this` keeps it in a context, if an arrow or an eval
        // uses it.
        scopes
            .iter()
            .find_map(RawScope::this)
            .map_or(UNDEFINED, |home| read(frame, home))
    } else {
        scopes
            .iter()
            .find(|s| matches!(s.kind, ScopeKind::Local | ScopeKind::Module))
            .and_then(RawScope::this)
            .map_or_else(|| frame.receiver(), |home| read(frame, home))
    };
    match value {
        HOLE => UNDEFINED,
        UNDEFINED | crate::frame::NULL if !info.is_strict() => frame.globals().0,
        v => v,
    }
}

impl<'s> DebugCx<'_, 's> {
    pub(super) fn frame(&self, frame: usize) -> RawFrame {
        self.frames[frame]
    }

    /// The scopes of a frame, the innermost first; [`ScopeKind::Global`] is the last one. Panics if
    /// there is no such frame.
    pub fn scopes(&self, frame: usize) -> Vec<Scope> {
        let debugger = self.debugger();
        let frame = self.frame(frame);
        let script = debugger
            .d
            .script(frame.script)
            .expect("a script of a frame");
        of(&debugger, &frame)
            .into_iter()
            .map(|s| Scope {
                kind: s.kind,
                name: s.name,
                is_object: s.object.is_some(),
                bindings: s.bindings.into_iter().filter_map(Binding::note).collect(),
                range: s.range.map(|(start, end)| {
                    (
                        debugger.place(frame.script, &script, start),
                        debugger.place(frame.script, &script, end),
                    )
                }),
            })
            .collect()
    }

    /// The object of scope `scope` of a frame, if it is one.
    pub fn scope_object(&self, frame: usize, scope: usize) -> Option<Local<'s>> {
        let scopes = of(&self.debugger(), &self.frame(frame));
        scopes.get(scope)?.object.map(Local::from_bits)
    }

    /// Calls `each` for the bindings of scope `scope` of a frame, in the order of their declarations.
    /// `None`: a binding whose declaration did not run yet. Nothing for a scope that is an object.
    pub fn for_each_binding(
        &mut self,
        frame: usize,
        scope: usize,
        mut each: impl FnMut(&mut Cx<'s>, &str, Option<Local<'s>>),
    ) {
        let raw = self.frame(frame);
        let scopes = of(&self.debugger(), &raw);
        for b in scopes.get(scope).into_iter().flat_map(|s| &s.bindings) {
            if b.name == "this" || matches!(b.home, Home::Callee) {
                continue;
            }
            // Read now: the pause keeps the frame, and it keeps the value.
            let v = read(&raw, b.home);
            each(self.cx, &b.name, (v != HOLE).then(|| Local::from_bits(v)));
        }
    }

    /// `this` in a frame. Panics if there is no such frame.
    pub fn this(&self, frame: usize) -> Local<'s> {
        let debugger = self.debugger();
        let frame = self.frame(frame);
        let scopes = of(&debugger, &frame);
        Local::from_bits(this(&debugger, &frame, &scopes))
    }

    /// Stores `value` in the binding `name` of a scope, also in a constant one.
    ///
    /// # Errors
    ///
    /// [`WriteError`]; then nothing changed.
    pub fn write(
        &mut self,
        frame: usize,
        scope: usize,
        name: &str,
        value: impl Into<Local<'s>>,
    ) -> Result<(), WriteError> {
        let value = value.into().bits();
        let debugger = self.debugger();
        let frame = self.frame(frame);
        let scopes = of(&debugger, &frame);
        let scope = scopes.get(scope).ok_or(WriteError::NoBinding)?;
        if scope.object.is_some() {
            return Err(WriteError::NotWritable);
        }
        let binding = scope
            .bindings
            .iter()
            .find(|b| b.name == name)
            .ok_or(WriteError::NoBinding)?;
        store(debugger.rt, &frame, binding.home, value)
    }
}

/// Stores `value` at `home`.
pub(super) fn store(
    rt: &Runtime,
    frame: &RawFrame,
    home: Home,
    value: u64,
) -> Result<(), WriteError> {
    let stored = match home {
        Home::Frame(i) => {
            if !frame.writable {
                return Err(WriteError::FrameNotInterpreted);
            }
            // SAFETY: a register or an argument slot of the live frame (the scope pass and the
            // verifier agree on the register count).
            unsafe { *frame.fp.offset(i) = value };
            true
        }
        Home::Context(c, i) => {
            pop_fuse(rt, DEBUGGER_BINDING_WRITE);
            object::context_set(rt, c, i, value)
        }
        Home::Module(m, cell) => {
            pop_fuse(rt, DEBUGGER_BINDING_WRITE);
            module::cell_set(rt, m, cell, value)
        }
        Home::Script(name) => {
            pop_fuse(rt, DEBUGGER_BINDING_WRITE);
            props::own_replace(rt, frame.globals().1, name, value)
        }
        Home::Receiver | Home::Callee => false,
    };
    if stored {
        Ok(())
    } else {
        Err(WriteError::NotWritable)
    }
}
