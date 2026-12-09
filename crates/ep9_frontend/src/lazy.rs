//! L1 lazy compile (H04; plan 01 §5 `compile_lazy(script_id, fn_range, ScopeInfo)`, §8 L1):
//! the C3-a frame. The API and the same-bytes check (H04-Q2) are here; the lazy path is not.
//!
//! ```text
//! now (C3-a, L0 under the frame)           later (C3-b, L1)
//! ------------------------------           ----------------
//! LazyScript (id, source, opts, options)   the same inputs, keyed by script id in the
//!                                          per-isolate arena cache (64 MB start, 01 §8)
//! compile_lazy(script, target)             compile_lazy(script, target)
//!   compile the whole script (L0)            arena hit: compile one function from the AST
//!   check the target against the unit        arena miss: re-parse once, compile the rest
//!   take function target.function_id      the VM: a "not compiled" slot kind (H04-Q1) and
//!                                            the cold call path (ep9_vm, on the switch list)
//! check_same_bytes(script)                 check_same_bytes(script): the H04-Q2 test
//!   eager unit vs compile_lazy of each       (unchanged: it calls the real compile_lazy)
//!   function: Function values equal
//! ```
//!
//! While [`compile_lazy`] compiles the whole script, [`check_same_bytes`] passes by
//! construction: it proves the harness and the target check, not the H04-Q2 rule. It proves
//! the rule once [`compile_lazy`] compiles one function alone (C3-b).
//!
//! # Decisions
//!
//! | # | Decision | Why |
//! |---|---|---|
//! | Z1 | The target is the SFI view of one function: its script id, the function id, its source range and its outer scope ([`LazyTarget`]) | H04 "As built": a `FunctionInfo` reaches its compile inputs through its unit and function id. The id is the key (H2: stable preorder index); the script id, the range and the scope are checked, so a stale or wrong target, or a target of another script, fails ([`LazyError::Target`]) and never returns another function's code |
//! | Z2 | Function 0 is never a lazy target ([`LazyError::TopLevel`]) | L1 compiles the top level eagerly (01 §8); only inner functions get the "not compiled" state |
//! | Z3 | Same bytes = equal [`Function`] values: bytecode, constants, feedback slot kinds, handlers, positions, counts, flags, range, scope | H04-Q2: profiles, hints and deopt data key by function id and bytecode offset or feedback slot (H2, H37), so every field the VM reads must match. String and scope ids are unit ids: a lazy compile writes into the same unit, so the ids must match too |
//! | Z4 | No `ep9_vm`, `ep9_bytecode` or `bytecodegen/` change; the frame calls the public eager entry [`crate::compile`] | Keep C3-a off the switch list (RD-7). The real one-function compile needs a `bytecodegen/func.rs` entry (on the list, C3-b) |
//! | Z5 | Script and Module sources only; eval and `new Function` units are not targets yet | Their compile entries take an `EvalContext`; L1 adds them with the cache (01 §8: L1 applies to scripts, eval, `new Function`, modules without a unit) |

use std::fmt;

use ep9_bytecode::{CompiledUnit, Function, FunctionId, ScopeId, VerifiedUnit};

use crate::bytecodegen::{CodegenError, CompileOptions};
use crate::{ByteSpan, SourceOpts};

/// The key of a script in the per-isolate L1 cache (01 §8). The frame keeps no cache, so the
/// id is carried only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScriptId(pub u64);

/// What a later compile of one function of a script needs: the source text and how it was
/// compiled. L1 keeps one per script beside its arena (01 §8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LazyScript {
    id: ScriptId,
    source: Box<str>,
    opts: SourceOpts,
    options: CompileOptions,
}

impl LazyScript {
    /// The inputs of the script `id`: its source text and the options of its eager compile.
    #[must_use]
    pub fn new(id: ScriptId, source: &str, opts: SourceOpts, options: CompileOptions) -> Self {
        Self {
            id,
            source: source.into(),
            opts,
            options,
        }
    }

    /// The script id.
    #[must_use]
    pub fn id(&self) -> ScriptId {
        self.id
    }

    /// The source text.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The source options.
    #[must_use]
    pub fn opts(&self) -> SourceOpts {
        self.opts
    }

    /// The unit options.
    #[must_use]
    pub fn options(&self) -> CompileOptions {
        self.options
    }

    /// The eager (L0) compile of the whole script: the unit the VM runs today.
    ///
    /// # Errors
    ///
    /// See [`CodegenError`].
    pub fn compile_eager(&self) -> Result<VerifiedUnit, CodegenError> {
        crate::compile(&self.source, self.opts, self.options)
    }
}

/// One function to compile lazily: what its SFI holds (H04 "As built", decision Z1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LazyTarget {
    /// The script of the function ([`LazyScript::id`]).
    pub script: ScriptId,
    /// The stable function id (H2: preorder index in the unit).
    pub function_id: FunctionId,
    /// The source range, UTF-8 byte offsets in the decoded source.
    pub range: ByteSpan,
    /// The scope in which a closure of the function is created (H4: the outer ScopeInfo).
    pub outer_scope: Option<ScopeId>,
}

impl LazyTarget {
    /// The target of function `id` of `unit`, the unit of the script `script`. `None` if the
    /// unit has no such function.
    #[must_use]
    pub fn of(script: ScriptId, unit: &CompiledUnit, id: FunctionId) -> Option<Self> {
        let f = unit.functions.get(id.index())?;
        Some(Self {
            script,
            function_id: id,
            range: ByteSpan {
                start: f.source_start,
                end: f.source_end,
            },
            outer_scope: f.outer_scope,
        })
    }
}

/// One lazily compiled function (01 §5 `CompiledFunction`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledFunction {
    /// The function id.
    pub function_id: FunctionId,
    /// The function: bytecode, constants, feedback slot kinds, handlers, positions.
    pub function: Function,
}

/// Why [`compile_lazy`] gave no function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LazyError {
    /// The script did not compile. An eager compile gives the same error.
    Compile(CodegenError),
    /// The target is function 0: the top level always compiles eagerly (decision Z2).
    TopLevel,
    /// The target is of another script, or the script has no function with the target id, or
    /// that function has another source range or outer scope (decision Z1). `found` is the
    /// target of the function with that id in this script, if there is one.
    Target {
        /// The asked target.
        wanted: LazyTarget,
        /// What the script has at that id.
        found: Option<LazyTarget>,
    },
}

impl fmt::Display for LazyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compile(e) => e.fmt(f),
            Self::TopLevel => write!(f, "function 0 (the top level) is never compiled lazily"),
            Self::Target { wanted, found } => write!(
                f,
                "no function {} with range {}..{} and outer scope {:?} in script {}; found {found:?}",
                wanted.function_id,
                wanted.range.start,
                wanted.range.end,
                wanted.outer_scope,
                wanted.script.0
            ),
        }
    }
}

impl std::error::Error for LazyError {}

impl From<CodegenError> for LazyError {
    fn from(e: CodegenError) -> Self {
        Self::Compile(e)
    }
}

/// Compile one function of `script` (01 §5 `compile_lazy(script_id, fn_range, ScopeInfo)`).
///
/// C3-a frame: it compiles the whole script eagerly and takes the target function, after it
/// checks the target's script id, range and outer scope against the script and its unit
/// (decision Z1). C3-b replaces the
/// body with a compile of the one function; the signature and the checks stay.
///
/// # Errors
///
/// [`LazyError::TopLevel`] for function 0, [`LazyError::Compile`] when the script does not
/// compile, [`LazyError::Target`] when the target does not name a function of this script.
pub fn compile_lazy(
    script: &LazyScript,
    target: LazyTarget,
) -> Result<CompiledFunction, LazyError> {
    if target.function_id.0 == 0 {
        return Err(LazyError::TopLevel);
    }
    let verified = script.compile_eager()?;
    let unit = verified.unit();
    let found = LazyTarget::of(script.id(), unit, target.function_id);
    if found != Some(target) {
        return Err(LazyError::Target {
            wanted: target,
            found,
        });
    }
    Ok(CompiledFunction {
        function_id: target.function_id,
        function: unit.function(target.function_id).clone(),
    })
}

/// A function whose lazy compile differs from its eager compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatch {
    /// The function id.
    pub function_id: FunctionId,
    /// The first field that differs (decision Z3), or the lazy error.
    pub what: String,
}

/// The result of [`check_same_bytes`] for one script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SameBytes {
    /// Functions of the eager unit, function 0 included.
    pub functions: usize,
    /// Functions compiled lazily and compared.
    pub compared: usize,
    /// The functions that differ.
    pub mismatches: Vec<Mismatch>,
}

/// The H04-Q2 differential check for one script: compile it eagerly, then compile each
/// function `1..` with [`compile_lazy`] and compare it with the eager one (decision Z3).
///
/// `pick` chooses the function ids to compare (all, or a sample for a large corpus); ids
/// outside `1..functions` are skipped.
///
/// # Errors
///
/// The eager compile error. A lazy error is a [`Mismatch`], not an `Err`: the eager compile
/// passed, so the lazy one must too.
pub fn check_same_bytes(
    script: &LazyScript,
    pick: impl Fn(usize) -> Vec<FunctionId>,
) -> Result<SameBytes, CodegenError> {
    let eager = script.compile_eager()?;
    let unit = eager.unit();
    let mut out = SameBytes {
        functions: unit.functions.len(),
        ..SameBytes::default()
    };
    for id in pick(unit.functions.len()) {
        if id.0 == 0 || id.index() >= unit.functions.len() {
            continue;
        }
        let Some(target) = LazyTarget::of(script.id(), unit, id) else {
            continue;
        };
        out.compared += 1;
        let what = match compile_lazy(script, target) {
            Ok(lazy) if lazy.function_id != id => {
                Some(format!("function id {} (want {id})", lazy.function_id))
            }
            Ok(lazy) => first_difference(unit.function(id), &lazy.function),
            Err(e) => Some(format!("lazy compile failed: {e}")),
        };
        if let Some(what) = what {
            out.mismatches.push(Mismatch {
                function_id: id,
                what,
            });
        }
    }
    Ok(out)
}

/// All ids `0..n` (function 0 is skipped by [`check_same_bytes`]).
#[must_use]
pub fn all_functions(n: usize) -> Vec<FunctionId> {
    (0..n)
        .filter_map(|i| u32::try_from(i).ok().map(FunctionId))
        .collect()
}

/// The name of the first field where `eager` and `lazy` differ, or `None` if they are equal.
fn first_difference(eager: &Function, lazy: &Function) -> Option<String> {
    if eager == lazy {
        return None;
    }
    let fields: [(&str, bool); 15] = [
        ("bytecode", eager.bytecode == lazy.bytecode),
        ("constants", eager.constants == lazy.constants),
        (
            "feedback_slots",
            eager.feedback_slots == lazy.feedback_slots,
        ),
        ("handlers", eager.handlers == lazy.handlers),
        ("positions", eager.positions == lazy.positions),
        (
            "register_count",
            eager.register_count == lazy.register_count,
        ),
        (
            "parameter_count",
            eager.parameter_count == lazy.parameter_count,
        ),
        ("length", eager.length == lazy.length),
        ("kind", eager.kind == lazy.kind),
        ("flags", eager.flags == lazy.flags),
        ("name", eager.name == lazy.name),
        ("parent", eager.parent == lazy.parent),
        ("outer_scope", eager.outer_scope == lazy.outer_scope),
        (
            "source range",
            (eager.source_start, eager.source_end) == (lazy.source_start, lazy.source_end),
        ),
        (
            "mapped_parameters",
            eager.mapped_parameters == lazy.mapped_parameters,
        ),
    ];
    Some(
        fields
            .iter()
            .find(|(_, same)| !same)
            .map_or("a field", |(name, _)| *name)
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Strictness;

    const SRC: &str = "function a(x) { return function b() { return x; }; }\nvar c = () => 1;\n";

    fn script() -> LazyScript {
        LazyScript::new(
            ScriptId(7),
            SRC,
            SourceOpts::script(Strictness::Sloppy),
            CompileOptions::default(),
        )
    }

    #[test]
    fn each_function_matches_its_eager_compile() {
        let s = script();
        assert_eq!(s.id(), ScriptId(7));
        let r = check_same_bytes(&s, all_functions).expect("compiles");
        assert_eq!((r.functions, r.compared), (4, 3), "{r:?}");
        assert!(r.mismatches.is_empty(), "{r:?}");
    }

    #[test]
    fn top_level_is_refused() {
        let s = script();
        let eager = s.compile_eager().expect("compiles");
        let t = LazyTarget::of(s.id(), eager.unit(), FunctionId(0)).expect("function 0");
        assert_eq!(compile_lazy(&s, t), Err(LazyError::TopLevel));
    }

    #[test]
    fn a_wrong_target_is_refused() {
        let s = script();
        let eager = s.compile_eager().expect("compiles");
        let good = LazyTarget::of(s.id(), eager.unit(), FunctionId(2)).expect("function 2");
        assert!(compile_lazy(&s, good).is_ok());
        // Another range: refused, never another function's code.
        let moved = LazyTarget {
            range: ByteSpan {
                start: good.range.start + 1,
                end: good.range.end,
            },
            ..good
        };
        assert!(matches!(
            compile_lazy(&s, moved),
            Err(LazyError::Target { found: Some(f), .. }) if f == good
        ));
        // Another outer scope.
        let scoped = LazyTarget {
            outer_scope: None,
            ..good
        };
        assert_ne!(good.outer_scope, None);
        assert!(matches!(
            compile_lazy(&s, scoped),
            Err(LazyError::Target { .. })
        ));
        // No such function.
        let gone = LazyTarget {
            function_id: FunctionId(99),
            ..good
        };
        assert!(matches!(
            compile_lazy(&s, gone),
            Err(LazyError::Target { found: None, .. })
        ));
    }

    #[test]
    fn a_target_of_another_script_is_refused() {
        let opts = SourceOpts::script(Strictness::Sloppy);
        let a = LazyScript::new(
            ScriptId(1),
            "function f() { return 1; }",
            opts,
            CompileOptions::default(),
        );
        let b = LazyScript::new(
            ScriptId(2),
            "function f() { return 2; }",
            opts,
            CompileOptions::default(),
        );
        let ea = a.compile_eager().expect("A compiles");
        let eb = b.compile_eager().expect("B compiles");
        let ta = LazyTarget::of(a.id(), ea.unit(), FunctionId(1)).expect("A function 1");
        let tb = LazyTarget::of(b.id(), eb.unit(), FunctionId(1)).expect("B function 1");
        // Same id, range and outer scope: only the script id tells them apart.
        assert_eq!(
            (ta.function_id, ta.range, ta.outer_scope),
            (tb.function_id, tb.range, tb.outer_scope)
        );
        assert_ne!(
            ea.unit().function(FunctionId(1)),
            eb.unit().function(FunctionId(1))
        );
        // With its own script: A's code.
        let ok = compile_lazy(&a, ta).expect("A's target with A");
        assert_eq!(&ok.function, ea.unit().function(FunctionId(1)));
        // With script B: refused, never B's code.
        assert!(matches!(
            compile_lazy(&b, ta),
            Err(LazyError::Target { wanted, found: Some(f) })
                if wanted == ta && f == tb && f.script == ScriptId(2)
        ));
    }

    #[test]
    fn a_compile_error_is_the_eager_error() {
        let s = LazyScript::new(
            ScriptId(1),
            "function f() { return 1 +; }",
            SourceOpts::script(Strictness::Sloppy),
            CompileOptions::default(),
        );
        let eager = s.compile_eager().expect_err("a syntax error");
        let t = LazyTarget {
            script: ScriptId(1),
            function_id: FunctionId(1),
            range: ByteSpan { start: 0, end: 28 },
            outer_scope: None,
        };
        assert_eq!(compile_lazy(&s, t), Err(LazyError::Compile(eager)));
    }

    #[test]
    fn first_difference_names_the_field() {
        let s = script();
        let eager = s.compile_eager().expect("compiles");
        let f = eager.unit().function(FunctionId(1));
        assert_eq!(first_difference(f, f), None);
        let mut g = f.clone();
        g.register_count += 1;
        assert_eq!(first_difference(f, &g).as_deref(), Some("register_count"));
        let mut h = f.clone();
        h.bytecode.push(0);
        assert_eq!(first_difference(f, &h).as_deref(), Some("bytecode"));
    }
}
