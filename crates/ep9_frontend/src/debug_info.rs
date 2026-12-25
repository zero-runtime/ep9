//! The debug information of a source text ([`DebugInfo`]): the scopes with the home of every
//! binding, and the spans that correct a statement position. A debugger asks for it when it needs
//! it; no unit holds it.
//!
//! ```text
//! text --parse, oxc_semantic, scope pass--> ScopeAnalysis --BytecodeGen--> the unit (at the load)
//!      \--the same steps again-----------> ScopeAnalysis --this file----> DebugInfo (at a pause)
//! ```
//!
//! The scope pass is deterministic (H2) and BytecodeGen takes each home from it (G1: a named local
//! keeps its register), so the ids and the homes here are those of the unit of the same text, if the
//! goal is the one that it was compiled with.

use ep9_bytecode::{
    DebugBinding, DebugFunction, DebugHome, DebugInfo, DebugScope, DebugScopeKind, EvalContext,
};
use oxc_ast::ast::{Class, ClassElement, ReturnStatement, VariableDeclaration};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;

use crate::bytecodegen::{Parsed, module_cells};
use crate::eval::with_script_completion;
use crate::scope::{
    self, Binding, BindingKind, BindingLocation, FrameSlot, FunctionInfo, FunctionKind,
    ScopeAnalysis, ScopeInfo, ScopeKind,
};
use crate::{CodegenError, CompileError, FrontEnd, SourceOpts, Strictness, with_front_end};

/// How the text was compiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugGoal<'a> {
    /// A script, strict if its text or this says so.
    Script(Strictness),
    /// The same, compiled with its completion value (`compile_script_with_completion`).
    ScriptWithCompletion(Strictness),
    /// A module.
    Module,
    /// Eval code, compiled with this context.
    Eval(&'a EvalContext),
    /// The joined text of a `Function()` call.
    Function,
}

/// The debug information of `source`, the text that its unit has.
///
/// # Errors
///
/// As [`crate::analyze`]. A text that compiled has no error with its own goal.
pub fn debug_info(source: &str, goal: DebugGoal<'_>) -> Result<DebugInfo, CodegenError> {
    Ok(match goal {
        DebugGoal::Script(strictness) => {
            with_front_end(source, SourceOpts::script(strictness), of_program)?
        }
        DebugGoal::Module => with_front_end(source, SourceOpts::module(), of_program)?,
        DebugGoal::ScriptWithCompletion(strictness) => {
            with_script_completion(source, strictness, |fe| Ok(of_program(fe)?))?
        }
        DebugGoal::Eval(ctx) => crate::eval::debug_info(source, ctx)?,
        DebugGoal::Function => crate::function_ctor::debug_info(source)?,
    })
}

/// The debug information of a script or a module.
fn of_program(fe: &FrontEnd<'_>) -> Result<DebugInfo, CompileError> {
    let sa = scope::analyze(fe)?;
    Ok(info_of(Parsed::from_front_end(fe), &sa, false))
}

/// `eval`: `parsed` is eval code.
pub(crate) fn info_of(parsed: Parsed<'_>, sa: &ScopeAnalysis, eval: bool) -> DebugInfo {
    let mut spans = Spans {
        returns: Vec::new(),
        initializers: Vec::new(),
        classes: Vec::new(),
    };
    spans.visit_program(parsed.program);
    spans.returns.sort_unstable();
    spans.initializers.sort_unstable();
    let module = parsed.opts == SourceOpts::module();
    let cells = if module { module_cells(sa) } else { Vec::new() };
    // The script context, when the top level needs one, is scope 1 of the unit, and the scopes
    // after it move up by one (`bytecodegen::add_scopes`).
    let root = &sa.scopes()[0];
    let shifted = !module && !eval && root.needs_context;
    let context = |s: &ScopeInfo| s.needs_context.then_some(s.id.0 + u32::from(shifted));
    DebugInfo {
        functions: sa
            .functions()
            .iter()
            .map(|f| function(f, parsed.source, &spans.classes))
            .collect(),
        scopes: sa
            .scopes()
            .iter()
            .map(|s| DebugScope {
                kind: scope_kind(s.kind),
                function: s.function.0,
                parent: s.parent.map(|p| p.0),
                start: s.span.start,
                end: s.span.end,
                context: context(s),
                bindings: s
                    .bindings
                    .iter()
                    .filter_map(|&id| {
                        let cell = cells.get(id.index()).copied().unwrap_or(0);
                        binding(sa, sa.binding(id), cell)
                    })
                    .collect(),
            })
            .collect(),
        returns: spans.returns,
        initializers: spans.initializers,
    }
}

fn function(f: &FunctionInfo, source: &str, classes: &[ClassSpan]) -> DebugFunction {
    let (start, end) = (f.span.start, f.span.end);
    // Only an arrow with an expression as its body, and the top level, end without a `}`.
    let braces =
        f.parent.is_some() && end > start && source.as_bytes().get(end as usize - 1) == Some(&b'}');
    // A function that the front end made for a class has the range of the class body. The walk meets
    // the classes in the order of their bodies.
    let class = (f.kind.is_synthetic())
        .then(|| classes.binary_search_by_key(&start, |c| c.body).ok())
        .flatten()
        .map(|i| &classes[i]);
    let leave = class.map(|c| match f.kind {
        FunctionKind::InstanceMembersInitializer => c.fields_end,
        FunctionKind::StaticMembersInitializer => c.statics_end,
        _ => c.start,
    });
    DebugFunction {
        start,
        end,
        leave: leave.unwrap_or(end - u32::from(braces)),
        scope: f.scope.0,
    }
}

/// The places where the functions that the front end made for a class end, as in V8.
struct ClassSpan {
    /// The start of the class: the end of a constructor that the text does not have.
    start: u32,
    /// The start of its body: the start of these functions.
    body: u32,
    /// The end of its last instance field.
    fields_end: u32,
    /// The end of its last static field or block.
    statics_end: u32,
}

const fn scope_kind(kind: ScopeKind) -> DebugScopeKind {
    match kind {
        ScopeKind::Script | ScopeKind::Module | ScopeKind::Eval => DebugScopeKind::Top,
        ScopeKind::Function | ScopeKind::FunctionBody => DebugScopeKind::Function,
        ScopeKind::FunctionName => DebugScopeKind::FunctionName,
        ScopeKind::Block
        | ScopeKind::For
        | ScopeKind::Switch
        | ScopeKind::Class
        | ScopeKind::StaticBlock => DebugScopeKind::Block,
        ScopeKind::Catch => DebugScopeKind::Catch,
        ScopeKind::With => DebugScopeKind::With,
    }
}

/// The binding for a debugger; `None` for one that no source text names. `cell` is its module cell.
fn binding(sa: &ScopeAnalysis, b: &Binding, cell: i32) -> Option<DebugBinding> {
    let name = sa.name(b.name);
    let named = match b.kind {
        BindingKind::This | BindingKind::Arguments => true,
        BindingKind::NewTarget
        | BindingKind::HomeObject
        | BindingKind::Callee
        | BindingKind::EvalExt
        | BindingKind::PrivateName { .. } => false,
        _ => !name.starts_with(['.', '#', '*']),
    };
    if !named {
        return None;
    }
    let home = match b.location {
        BindingLocation::Register(n) => DebugHome::Register(n),
        BindingLocation::Parameter(n) => DebugHome::Parameter(n),
        BindingLocation::Context { slot, .. } => DebugHome::Context(slot),
        BindingLocation::Global => DebugHome::Global,
        BindingLocation::GlobalLexical => DebugHome::GlobalLexical,
        BindingLocation::Module => DebugHome::Module(cell),
        BindingLocation::Frame(FrameSlot::Receiver) => DebugHome::Receiver,
        BindingLocation::Frame(FrameSlot::Callee) => DebugHome::Callee,
        BindingLocation::Frame(_) => return None,
    };
    Some(DebugBinding {
        name: name.to_owned(),
        home,
        constant: b.kind.is_immutable() || b.kind == BindingKind::This,
    })
}

/// The walk for the spans.
struct Spans {
    returns: Vec<(u32, u32)>,
    initializers: Vec<(u32, u32)>,
    classes: Vec<ClassSpan>,
}

impl<'a> Visit<'a> for Spans {
    fn visit_class(&mut self, it: &Class<'a>) {
        let (start, body) = (it.span.start, it.body.span.start);
        let mut span = ClassSpan {
            start,
            body,
            fields_end: body,
            statics_end: body,
        };
        for e in &it.body.body {
            let (is_static, key, value) = match e {
                ClassElement::StaticBlock(b) => {
                    span.statics_end = b.span.end;
                    continue;
                }
                ClassElement::PropertyDefinition(p) => (p.r#static, &p.key, &p.value),
                ClassElement::AccessorProperty(p) => (p.r#static, &p.key, &p.value),
                _ => continue,
            };
            let end = value.as_ref().map_or(key.span().end, |v| v.span().end);
            *(if is_static {
                &mut span.statics_end
            } else {
                &mut span.fields_end
            }) = end;
        }
        self.classes.push(span);
        walk::walk_class(self, it);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.returns.push((it.span.start, it.span.end));
        walk::walk_return_statement(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        for d in &it.declarations {
            if let Some(init) = &d.init {
                self.initializers.push((d.span.start, init.span().start));
            }
        }
        walk::walk_variable_declaration(self, it);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compile_module, compile_script, compile_script_with_completion};
    use ep9_bytecode::Opcode;

    fn find<'a>(info: &'a DebugInfo, function: u32, name: &str) -> &'a DebugBinding {
        info.scopes
            .iter()
            .filter(|s| s.function == function)
            .flat_map(|s| &s.bindings)
            .find(|b| b.name == name)
            .unwrap_or_else(|| panic!("no {name} in function {function}: {info:#?}"))
    }

    fn text_of(s: &ep9_bytecode::UnitString) -> String {
        match s {
            ep9_bytecode::UnitString::Latin1(b) => b.iter().map(|&c| char::from(c)).collect(),
            ep9_bytecode::UnitString::Utf16(u) => String::from_utf16_lossy(u),
        }
    }

    #[test]
    fn homes_are_those_of_the_unit() {
        let text = "function f(a, b) {\n  let sum = a + b;\n  const get = () => sum2;\n  \
                    var sum2 = 1;\n  return sum;\n}\n";
        let info =
            debug_info(text, DebugGoal::Script(Strictness::Sloppy)).expect("the text compiles");
        let unit = compile_script(text, Strictness::Sloppy).expect("the text compiles");
        assert_eq!(info.functions.len(), unit.functions.len());
        assert_eq!(find(&info, 0, "f").home, DebugHome::Global);
        assert_eq!(find(&info, 1, "a").home, DebugHome::Parameter(0));
        assert_eq!(find(&info, 1, "b").home, DebugHome::Parameter(1));
        let DebugHome::Register(sum) = find(&info, 1, "sum").home else {
            panic!("sum is a local");
        };
        // The unit stores `a + b` to that register.
        let code = &unit.functions[1].bytecode;
        let stores = ep9_bytecode::Instructions::new(code)
            .map(|i| i.expect("verified code"))
            .filter(|i| i.opcode == Opcode::Star)
            .any(|i| i.register(0).local_index() == Some(sum));
        assert!(stores, "no store to r{sum}");
        assert!(find(&info, 1, "get").constant && !find(&info, 1, "sum").constant);
        // `sum2` is captured: a slot of the context of a scope that the unit has too.
        let DebugHome::Context(slot) = find(&info, 1, "sum2").home else {
            panic!("sum2 is captured");
        };
        let scope = info
            .scopes
            .iter()
            .find(|s| s.bindings.iter().any(|b| b.name == "sum2"))
            .expect("a scope");
        let there = &unit.scopes[scope.context.expect("a context") as usize].slots[slot as usize];
        assert_eq!(text_of(unit.string(there.name)), "sum2");
    }

    #[test]
    fn the_script_context_moves_the_scopes() {
        // `this` of the top level is captured by an arrow, so the script has a context.
        let text = "const f = () => this;\n{ let x = 1; (() => x)(); }\n";
        let info =
            debug_info(text, DebugGoal::Script(Strictness::Sloppy)).expect("the text compiles");
        let unit = compile_script(text, Strictness::Sloppy).expect("the text compiles");
        for s in info.scopes.iter().filter(|s| s.context.is_some()) {
            let there = &unit.scopes[s.context.expect("filtered") as usize];
            for b in &s.bindings {
                if let DebugHome::Context(slot) = b.home {
                    let name = there.slots[slot as usize].name;
                    assert_eq!(text_of(unit.string(name)), b.name);
                }
            }
        }
        assert_eq!(info.scopes[0].context, Some(1));
    }

    #[test]
    fn module_cells_and_spans() {
        let text = "import { a } from './a.js';\nexport let b = 1, c;\nexport function g() \
                    { return b; }\nconst h = x => x;\n";
        let info = debug_info(text, DebugGoal::Module).expect("the text compiles");
        let unit = compile_module(text).expect("the text compiles");
        assert_eq!(info.functions.len(), unit.functions.len());
        assert_eq!(find(&info, 0, "a").home, DebugHome::Module(-1));
        assert!(matches!(find(&info, 0, "b").home, DebugHome::Module(n) if n > 0));
        let at = |s: &str| u32::try_from(text.find(s).expect("in the text")).expect("short");
        assert_eq!(info.returns, [(at("return b"), at("return b") + 9)]);
        assert_eq!(
            info.initializers,
            [(at("b = 1"), at("1, c")), (at("h = x"), at("x => x"))]
        );
        // A body with braces is left at its `}`, an expression body at its end.
        let (g, h) = (info.functions[1], info.functions[2]);
        assert_eq!(g.leave, at("}\nconst h"));
        assert_eq!((h.leave, h.end), (at("x => x") + 6, at("x => x") + 6));
    }

    /// The completion value has a register of its own in front of those of a block.
    #[test]
    fn a_script_with_a_completion_value() {
        let text = "{ let a = 7; a++; { let b = a; b; } }";
        let info = debug_info(text, DebugGoal::ScriptWithCompletion(Strictness::Sloppy))
            .expect("the text compiles");
        let unit = compile_script_with_completion(text, Strictness::Sloppy).expect("it compiles");
        let plain =
            debug_info(text, DebugGoal::Script(Strictness::Sloppy)).expect("the text compiles");
        assert_ne!(find(&info, 0, "a").home, find(&plain, 0, "a").home);
        let DebugHome::Register(a) = find(&info, 0, "a").home else {
            panic!("a is a local");
        };
        // The first store of the code is the one of 7 to `a`.
        let mut code = ep9_bytecode::Instructions::new(&unit.functions[0].bytecode)
            .map(|i| i.expect("verified code"))
            .skip_while(|i| i.opcode != Opcode::LdaSmi);
        assert_eq!(code.next().map(|i| i.signed(0)), Some(7));
        let store = code.next().expect("a store");
        assert_eq!(store.opcode, Opcode::Star);
        assert_eq!(store.register(0).local_index(), Some(a));
    }

    /// The register that function 0 of `unit` stores the number `n` to.
    fn home_of(unit: &ep9_bytecode::VerifiedUnit, n: i32) -> DebugHome {
        let mut code = ep9_bytecode::Instructions::new(&unit.functions[0].bytecode)
            .map(|i| i.expect("verified code"))
            .skip_while(|i| i.opcode != Opcode::LdaSmi || i.signed(0) != n);
        let store = code.nth(1).expect("a store");
        assert_eq!(store.opcode, Opcode::Star);
        DebugHome::Register(store.register(0).local_index().expect("a local"))
    }

    #[test]
    fn eval_code_has_the_registers_of_its_unit() {
        let text =
            "let x = 11; { const z = 12; x = z; } function f() { let y = 2; return y; } f();";
        for (strict, direct) in [(false, false), (false, true), (true, false), (true, true)] {
            let ctx = EvalContext {
                strict,
                direct,
                ..EvalContext::default()
            };
            let info = debug_info(text, DebugGoal::Eval(&ctx)).expect("it compiles");
            let unit = crate::compile_eval(text, &ctx, crate::CompileOptions::default())
                .expect("it compiles");
            assert_eq!(info.functions.len(), unit.functions.len());
            assert_eq!(find(&info, 0, "x").home, home_of(&unit, 11));
            assert_eq!(find(&info, 0, "z").home, home_of(&unit, 12));
            assert!(matches!(find(&info, 1, "y").home, DebugHome::Register(_)));
        }
    }

    /// Names that only the caller of the eval has.
    #[test]
    fn eval_code_of_a_method() {
        let text = "let t = [new.target, super.m, this.#p]; t";
        let ctx = EvalContext {
            strict: true,
            direct: true,
            in_function: true,
            in_method: true,
            new_target_ok: true,
            super_property_ok: true,
            private_names: vec!["p".into()],
            ..EvalContext::default()
        };
        let info = debug_info(text, DebugGoal::Eval(&ctx)).expect("it compiles");
        assert!(matches!(find(&info, 0, "t").home, DebugHome::Register(_)));
        assert!(debug_info(text, DebugGoal::Eval(&EvalContext::default())).is_err());
    }

    /// The name `anonymous` of a `Function()` text is no binding.
    #[test]
    fn the_text_of_a_function_call() {
        let text = "(function anonymous(a\n) {\nlet b = a; return b;\n})";
        let info = debug_info(text, DebugGoal::Function).expect("it compiles");
        assert!(
            info.scopes
                .iter()
                .all(|s| s.bindings.iter().all(|b| b.name != "anonymous"))
        );
        assert_eq!(find(&info, 1, "a").home, DebugHome::Parameter(0));
        assert!(matches!(find(&info, 1, "b").home, DebugHome::Register(_)));
    }
}
