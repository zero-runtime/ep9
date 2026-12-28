//! TypeScript (H03): the lowering of the TypeScript AST in front of the scope pass and BytecodeGen.
//!
//! ```text
//! source ── oxc_parser, TypeScript ──> AST with types
//!   │  step 1 (erase.rs, class.rs, enums.rs): one walk
//!   │    what has no meaning at run time goes, and its text is white space (text.rs)
//!   │    fields of parameter properties, enums; depth guard layer 2
//!   │  step 2 (names.rs), only with a namespace or an enum that needs the scopes
//!   v
//! JavaScript AST + a text of the same length
//!   ── oxc_semantic, scope pass, BytecodeGen as for JavaScript ──> unit, header flag TYPESCRIPT
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | T1 | Every node that the lowering makes has the span of a node of the source. A node whose first token was in a type starts after the type | H03: positions. It is the span that a parse of the text (T2) gives |
//! | T2 | The text of the unit is the text of the file with white space in the place of the types | `text.rs`: `toString` gives text that `eval` reads; positions stay |
//! | T3 | After the lowering the program has the source type of JavaScript, so its early errors are those of JavaScript. No type error is reported, and no mistake of the grammar that has no meaning at run time (`TYPE_MISTAKES`) | node; ep9 runs, tsrs checks |
//! | T4 | Imports and exports by the rule of `verbatimModuleSyntax` | `erase.rs` |
//! | T5 | The names that only the lowering uses start with a dot (`.init`, `.N`) | no text can say them |
//! | T6 | Decorators are a SyntaxError | H03: they need `oxc_transformer`, a later step |
//! | T7 | The markers for BytecodeGen: `f<>` around `member, constant` (a read of an enum, `enums.rs`), `!` on a field (`[[Set]]`), `abstract` on a class (its fields are late), `(void this)<>` and `this<>` (its private names, and its fields, `class_fields.rs`) | no other TypeScript node is left, and oxc_semantic reads none of these marks |

use std::cell::OnceCell;
use std::collections::HashMap;

use ep9_bytecode::{SourceText, TsFlags, VerifiedUnit};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Declaration, Expression, ModuleExportName, Program, Statement, TSInstantiationExpression,
};
use oxc_ast_visit::VisitJsMut;
use oxc_diagnostics::{Diagnostics, OxcDiagnostic};
use oxc_span::{GetSpan, SourceType, Span};

use super::func::{FnGen, Gen};
use super::{CodegenError, CompileOptions, generate};
use crate::depth::{self, AST_CAP, DepthLayer, PRESCAN_CAP};
use crate::regex_check;
use crate::scope::{self, Resolution};
use crate::{
    ByteSpan, CompileError, EarlyErrors, FrontEnd, Goal, Lang, RangeError, RangeErrorKind,
    SourceOpts, Strictness, l1, prescan,
};

mod build;
mod class;
mod enums;
mod erase;
mod names;
mod text;

#[cfg(test)]
mod random;
#[cfg(test)]
mod tests;

/// Compile the TypeScript text `source`. The header of the unit has `flags`, and its source is the
/// text without the types: the same length, the same lines, the same positions.
///
/// A type error is never reported. Decorators are a SyntaxError.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_typescript(
    source: &str,
    goal: Goal,
    flags: TsFlags,
    options: CompileOptions,
) -> Result<VerifiedUnit, CodegenError> {
    let form = match goal {
        Goal::Script => Form::Script,
        Goal::Module => Form::Module,
    };
    with_typescript(source, form, flags, l1::WORKER, move |fe| {
        let analysis = scope::analyze(fe)?;
        generate(fe, &analysis, options)
    })
}

/// [`compile_script_with_completion`](super::compile_script_with_completion) of the TypeScript text
/// of a CommonJS module in its wrapper function: `(function (exports, ..) { text })`.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_typescript_wrapper(
    source: &str,
    flags: TsFlags,
) -> Result<VerifiedUnit, CodegenError> {
    with_typescript(source, Form::Wrapper, flags, l1::WORKER, |fe| {
        let analysis = scope::analyze(fe)?;
        generate(fe, &analysis, CompileOptions::default())
    })
}

/// [`compile_script_with_completion`](super::compile_script_with_completion) for TypeScript:
/// a Script whose function 0 returns its completion value, with `strictness` and `flags`.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_typescript_script_with_completion(
    source: &str,
    strictness: Strictness,
    flags: TsFlags,
) -> Result<VerifiedUnit, CodegenError> {
    with_typescript(
        source,
        Form::ScriptWithCompletion(strictness),
        flags,
        l1::WORKER,
        |fe| {
            let analysis = scope::analyze(fe)?;
            generate(fe, &analysis, CompileOptions::default())
        },
    )
}

/// The early errors of the TypeScript text `source`, as
/// [`check_early_errors`](crate::check_early_errors) finds them in JavaScript. `Ok`: the text
/// without the types, which is what the unit has as its source.
///
/// # Errors
///
/// See [`check_early_errors`](crate::check_early_errors).
pub fn check_typescript(source: &str, goal: Goal) -> Result<SourceText, CompileError> {
    let form = match goal {
        Goal::Script => Form::Script,
        Goal::Module => Form::Module,
    };
    let checked = with_typescript(source, form, TsFlags::DEFAULT, l1::WORKER, |fe| {
        scope::check(fe)?;
        Ok(fe.source.clone())
    });
    checked.map_err(|error| match error {
        CodegenError::Compile(error) => error,
        // The consumer above gives no other error.
        other => CompileError::Range(RangeError {
            kind: RangeErrorKind::StackLimit,
            message: other.to_string(),
            span: None,
            position: None,
        }),
    })
}

/// What a TypeScript text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Script,
    Module,
    /// A sloppy script that is one function expression, with a completion value.
    Wrapper,
    /// A script with a completion value and explicit strictness (embedded TS library files).
    ScriptWithCompletion(Strictness),
}

/// [`crate::with_front_end_at`] for TypeScript: the same layers of the depth guard, with the
/// lowering in the place of the walk of layer 2.
pub(crate) fn with_typescript<R, F>(
    source: &str,
    form: Form,
    flags: TsFlags,
    stack: l1::Stack,
    consumer: F,
) -> Result<R, CodegenError>
where
    R: Send + 'static,
    F: for<'a> FnOnce(&FrontEnd<'a>) -> Result<R, CodegenError> + Send + 'static,
{
    let estimate = prescan::estimate(source.as_bytes(), form == Form::Module);
    if estimate.depth > PRESCAN_CAP && !depth::layer0_off() {
        let error = RangeError::too_deep(DepthLayer::PreScan, source, Some(estimate.at));
        return Err(CompileError::Range(error).into());
    }
    let owned: SourceText = source.into();
    let job = move || {
        let allocator = crate::buffers::arena(owned.len());
        let text = OnceCell::new();
        let program = lowered(&allocator, &owned, form, flags, &text)?;
        let source = text.get().unwrap_or(&owned);
        let semantic = crate::semantic(source, &program)?;
        let opts = match form {
            Form::Module => SourceOpts::module(),
            Form::Script | Form::Wrapper => SourceOpts::script(Strictness::Sloppy),
            Form::ScriptWithCompletion(strictness) => SourceOpts::script(strictness),
        };
        consumer(&FrontEnd {
            source,
            opts: opts.with_lang(Lang::Unit(PackedFlags::new(flags))),
            program: &program,
            semantic: &semantic,
        })
    };
    let ran = l1::run(stack, job);
    crate::buffers::make_room(source.len(), false);
    match ran {
        Ok(result) => result,
        Err(spawn) => Err(CompileError::Range(RangeError {
            kind: RangeErrorKind::StackUnavailable,
            message: spawn.message,
            span: None,
            position: None,
        })
        .into()),
    }
}

/// Parse `source` and lower it to JavaScript. `text` gets the text without the types.
fn lowered<'a>(
    allocator: &'a Allocator,
    source: &'a SourceText,
    form: Form,
    flags: TsFlags,
    text: &'a OnceCell<SourceText>,
) -> Result<Program<'a>, CompileError> {
    let module = form == Form::Module;
    let source_type = if module {
        SourceType::ts().with_module(true)
    } else {
        SourceType::ts().with_script(true)
    };
    let parsed = regex_check::parse(allocator, source, source_type).map_err(|stopped| {
        #[cfg(debug_assertions)]
        if let regex_check::Stopped::Fatal(found) = &stopped
            && let Some(error) = error_in(source, found, true)
        {
            return error;
        }
        stopped.into_error(source)
    })?;
    if parsed.diagnostics.has_errors()
        && let Some(error) = error_in(source, &parsed.diagnostics, parsed.fatal_error)
    {
        return Err(error);
    }
    let mut program = parsed.program;
    let b = build::Build {
        arena: allocator,
        ids: program.next_node_id,
    };
    let how = erase::How {
        module,
        wrapped: form == Form::Wrapper,
        define: flags.use_define_for_class_fields,
        cap: AST_CAP,
    };
    let mut step = erase::Eraser::new(b, source, how);
    step.visit_program(&mut program);
    if let Some(stop) = step.stop {
        let error = if stop.stack {
            RangeError::stack_limit(source, Some(stop.at))
        } else {
            RangeError::too_deep(DepthLayer::Ast, source, Some(stop.at))
        };
        return Err(error.into());
    }
    if let Some(refused) = step.error {
        let error = (
            refused.message.into_owned(),
            Some(ByteSpan::of(refused.span)),
        );
        return Err(EarlyErrors::at(source, std::iter::once(error)).into());
    }
    if !l1::passes_fit(step.measured().saturating_add(LOWERED_LEVELS)) {
        return Err(RangeError::stack_limit(source, None).into());
    }
    if !step.cuts.is_empty() {
        let text = text.get_or_init(|| step.cuts.text(source).into());
        program.source_text = text;
    }
    let mut deeper = step.deeper;
    if step.names {
        names::lower(&mut program, step.enums, b);
        deeper = true;
    }
    if matches!(form, Form::Wrapper | Form::ScriptWithCompletion(_)) {
        if !crate::eval::rewrite_completion(&b.ast(), &mut program) {
            return Err(RangeError::stack_limit(source, None).into());
        }
        deeper = true;
    }
    if form == Form::ScriptWithCompletion(Strictness::Strict) {
        crate::force_strict(allocator, &mut program);
        deeper = true;
    }
    if deeper {
        crate::check_depth(&program, source)?;
    }
    if module {
        let same = same_exports(&program, source);
        if !same.is_empty() {
            return Err(EarlyErrors::at(source, same.into_iter()).into());
        }
    }
    program.source_type = if module {
        SourceType::mjs()
    } else {
        SourceType::script()
    };
    Ok(program)
}

/// The error of a text in which the parser `found` errors. `None`: the program runs. `stopped`: the last
/// one stopped the parser.
fn error_in(source: &str, found: &Diagnostics, stopped: bool) -> Option<CompileError> {
    let errors = found.errors().filter(|it| !is_place_of_a_module(it));
    let mut errors = errors
        .filter(|it| stopped || !is_type_mistake(it))
        .peekable();
    errors.peek()?;
    Some(crate::early_errors(source, errors).into())
}

/// Is `error` a mistake in what has no meaning at run time? The program runs, as in node 24 and as
/// the output of tsc does; tsrs reports it. (The parser goes on after each of them.)
fn is_type_mistake(error: &OxcDiagnostic) -> bool {
    let number = error.code.number.as_deref();
    let known = error.code.scope.as_deref() == Some("TS")
        && number.is_some_and(|number| TYPE_MISTAKES.contains(&number));
    // The parser gives these two no number, and JavaScript has neither: `set a(b = 1)`, TS1052, and
    // `a as T = 1` with no parentheses around `a as T`. After every other use of the second text the
    // parser stops.
    known
        || error.message == "A 'set' accessor cannot have an initializer."
        || error.message == "Cannot assign to this expression"
}

/// An `import` or `export` that is not at the top level of the text. `erase.rs` has the rule for the
/// places (`Place`): a CommonJS module can have `import type`, and the parser sees only its wrapper
/// function around it. The messages of `erase.rs` are those of JavaScript, which the module
/// detection of `ep9_rt` reads.
fn is_place_of_a_module(error: &OxcDiagnostic) -> bool {
    error
        .message
        .ends_with("declaration can only be used at the top level of a module")
}

/// The numbers of tsc.
const TYPE_MISTAKES: &[&str] = &[
    "1009", // a<b,>(), interface A extends B, {}
    "1016", // (a?: T, b: T)
    "1268", "1337", // an index signature with another type of key
    "1036", "1039", "1221",
    "1222", // a value, a statement or a `*` in a `declare` form or an overload
    "1051", "1095", // set a(b?), set a(b): T
    "1098", "1099", // f<>()
    "1243", // private abstract
    "1257", "1354", "5085", "5086", "5087", // tuples, `readonly T`
    "1263", "1264", // let a! = 1
    "1363", "1392", // import type a, { b }; import type a = b
    "1477", // a<T>.b
    "2368", "2431", "2457", // a type parameter, an enum or a type with the name `string`
    "2452", // enum A { '1' }. The parser stops at a number as the name: that stays an error
    "2500", // class A implements this
];

/// Two exports of one name. The parser leaves that check out in TypeScript, where a type and a value
/// can have one name: here only the values are left. The messages and the places are those of
/// JavaScript.
fn same_exports(program: &Program<'_>, source: &str) -> Vec<(String, Option<ByteSpan>)> {
    let mut names: Vec<(&str, Span)> = Vec::new();
    // The exports with the name `default`.
    let mut defaults = Vec::new();
    for statement in &program.body {
        let at = names.len();
        match statement {
            Statement::ExportDeclaration(it) => match &it.declaration {
                Declaration::VariableDeclaration(it) => {
                    for declarator in &it.declarations {
                        let ids = declarator.id.get_binding_identifiers();
                        names.extend(ids.iter().map(|id| (id.name.as_str(), id.span)));
                    }
                }
                declaration => {
                    names.extend(declaration.id().map(|id| (id.name.as_str(), id.span)));
                }
            },
            Statement::ExportNamedDeclaration(it) => {
                names.extend(it.specifiers.iter().map(|it| export_name(&it.exported)));
            }
            Statement::ExportFromDeclaration(it) => {
                names.extend(it.specifiers.iter().map(|it| export_name(&it.exported)));
            }
            Statement::ExportAllDeclaration(it) => {
                names.extend(it.exported.as_ref().map(export_name));
            }
            Statement::ExportDefaultDeclaration(it) => {
                let keyword = text::next_token(source, it.span.start + 6);
                defaults.push(Span::sized(keyword, 7));
            }
            _ => {}
        }
        let new = names.extract_if(at.., |(name, _)| *name == "default");
        defaults.extend(new.map(|(_, span)| span));
    }
    let mut errors = Vec::new();
    let mut known = HashMap::new();
    for (name, span) in names {
        if let Some(first) = known.insert(name, span) {
            let message = format!("Duplicated export '{name}'");
            errors.push((message, Some(ByteSpan::of(first))));
        }
    }
    if defaults.len() > 1 {
        let message = "A module cannot have multiple default exports.";
        errors.push((message.to_owned(), Some(ByteSpan::of(defaults[0]))));
    }
    errors
}

fn export_name<'s>(name: &'s ModuleExportName<'_>) -> (&'s str, Span) {
    let span = name.span();
    (name.name().as_str(), span)
}

/// The levels that step 1 adds under a node: the marker of an enum read, the statements of an enum
/// and those of a constructor. What can add more sets `deeper`.
const LOWERED_LEVELS: u32 = 16;

/// [`TsFlags`] in one byte that has room for the other languages of [`Lang`]. A larger
/// [`SourceOpts`] moves the fields of the state of BytecodeGen, and each function of a JavaScript
/// file pays some instructions for that (measured).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum PackedFlags {
    None,
    Define,
    Decorators,
    DefineDecorators,
    Metadata,
    DefineMetadata,
    DecoratorsMetadata,
    All,
}

const _: () = assert!(size_of::<SourceOpts>() == 3);

impl PackedFlags {
    const EACH: [Self; 8] = [
        Self::None,
        Self::Define,
        Self::Decorators,
        Self::DefineDecorators,
        Self::Metadata,
        Self::DefineMetadata,
        Self::DecoratorsMetadata,
        Self::All,
    ];

    const fn new(flags: TsFlags) -> Self {
        let define = flags.use_define_for_class_fields as usize;
        let decorators = flags.experimental_decorators as usize;
        let metadata = flags.emit_decorator_metadata as usize;
        Self::EACH[define | decorators << 1 | metadata << 2]
    }

    const fn get(self) -> TsFlags {
        let bits = self as u8;
        TsFlags {
            use_define_for_class_fields: bits & 1 != 0,
            experimental_decorators: bits & 2 != 0,
            emit_decorator_metadata: bits & 4 != 0,
        }
    }
}

impl SourceOpts {
    /// The flags of the unit header: the text was TypeScript.
    pub(crate) const fn typescript(self) -> Option<TsFlags> {
        match self.lang {
            Lang::Unit(flags) => Some(flags.get()),
            Lang::Js | Lang::Ts => None,
        }
    }
}

impl<'a> FnGen<'a, '_> {
    /// The markers with `<>` (T7). A read `E.A` (`enums.rs` E6): the constant, if `E` is the enum
    /// here.
    pub(crate) fn marker(&mut self, it: &'a TSInstantiationExpression<'a>) -> Gen {
        match &it.expression {
            Expression::ThisExpression(_) => return self.run_late_fields(it.span, &it.expression),
            Expression::UnaryExpression(void) => {
                return self.late_private_names(it.span, &void.argument);
            }
            _ => {}
        }
        let Some((member, constant, declared_at)) = enums::marked(&it.expression) else {
            return self.unsupported("TypeScript type arguments", it.span);
        };
        let is_enum = enums::member_read(member).is_some_and(|(id, _)| {
            let reference = id
                .reference_id
                .get()
                .and_then(|reference| self.sa.reference(reference));
            match reference.map(|reference| &reference.resolution) {
                Some(Resolution::Binding { binding, .. }) => {
                    self.sa.declared_at(declared_at) == Some(*binding)
                }
                _ => false,
            }
        });
        let value: &'a Expression<'a> = if is_enum { constant } else { member };
        self.expr(value)
    }
}
