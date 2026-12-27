//! The lazy unit of a file: a script, and a script with its completion value (the wrapper of a
//! CommonJS module). It is the lazy unit of eval code (`eval.rs` `skeleton_unit`,
//! `bytecodegen/lazy_unit.rs`) with the code kind of a script. The functions that run as soon as the
//! code around them does compile now; every other one is a stub until its first call.
//!
//! ```text
//! text --recognizer--> not sure: None, the caller takes the usual entry, which has every error
//!              |
//!              v
//!   (function (exports, require, ..) {      function 1: hinted (it is in parentheses), compiled now
//!      const a = 1;
//!      function f() { .. }                  a stub, with the note: `a` has a hole check
//!      const g = () => { .. a .. };         a stub, with the note: `a` has none
//!   })
//!              |                       first call of g: `compile_one` (`one.rs`)
//!              v
//!          VM: units of files           a request it does not take: `compile_one` of function 0
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | L1 | Every syntax error comes from the usual entry, at the load | The recognizer takes only texts that this entry takes (`recognize` R1) |
//! | L2 | A function has the bytecode, the slots and the positions of the eager unit (H04-Q2) | The profile, the hints and T1 use them. The scope pass of a file leaves out a hole check after the declaration (`scope/resolve.rs` T2): the stubs have the notes for it (`lazy_unit.rs` L9) |
//! | L3 | A unit with stubs goes only to an isolate with the lazy hooks, and never into a file of units | Only these hooks compile a stub, and a unit file has a meaning with no source text |
//! | L4 | [`MIN_FILE`] | A smaller file compiles whole in 15 to 20 ms, at its load. With stubs a program starts some of these ms sooner, but the first call of each function waits for its compile, and all of them one by one take 1.3 times as long as at once: the first run of a program that needs most of its functions takes 1.4 to 1.8 times as long |
//! | L5 | The switch is of the thread ([`set_lazy_files`]) and off from the start | A host has one isolate per thread, and compiles the files of a program there. A host that knows nothing of it gets no stub (L3) |
//! | L6 | [`LATER_PART`]: a file of data with some functions compiles whole | The load reads and compiles the data in each case. With stubs it takes the same time, and the first calls take more. The recognizer stops early in such a file (`Parser::mostly_data`) |
//! | L7 | [`read_too_often`]: a large file whose functions make the compiles read its text again and again compiles whole | An arrow function is no skipped body, so the compile of the function around it reads it, and its own compile reads it again. With 90 of them around 1 MB the first run of each took 80 times as long as the whole file. So it is with the parameters and the computed key of every function, with the fields and static blocks of a class whose constructor waits, and with a text that has too many names to keep its notes (`Recognized::read_again`): 15 levels took 1.5 to 3.4 times as long |
//! | L8 | In [`LazyMode::Auto`] a function of up to 128 bytes in the code of the file itself compiles with it, as in a function (F7 of `one.rs`) | A stub costs more than its code. A file of 100,000 functions of 30 bytes that all run took 2.1 times as long as the whole file, now 1.1 times. The load of typescript.js stays the same |

use std::cell::Cell;

use ep9_bytecode::{CodeKind, CompiledUnit, SourceText, VerifiedUnit};

use crate::bytecodegen::CompileOptions;
use crate::bytecodegen::lazy_unit::{LazyEval, LazyMode};
use crate::eval::{TextOf, skeleton_unit};
use crate::recognize;
use crate::{CodegenError, SourceOpts, Strictness};

/// What a file is (L4: which entry the caller takes when there is no lazy unit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A sloppy script: [`crate::compile_script`].
    Script,
    /// A sloppy script with its completion value: [`crate::compile_script_with_completion`].
    CompletionScript,
    /// A module: [`crate::compile_module`].
    Module,
}

impl FileKind {
    /// The entry of a file with no lazy unit.
    fn eager(self, source: &str) -> Result<VerifiedUnit, CodegenError> {
        match self {
            FileKind::Script => crate::compile_script(source, Strictness::Sloppy),
            FileKind::CompletionScript => {
                crate::compile_script_with_completion(source, Strictness::Sloppy)
            }
            FileKind::Module => crate::compile_module(source),
        }
    }
}

/// L4: in [`LazyMode::Auto`] a file of this many bytes or more has a lazy unit. The large files are
/// bundles and compilers, of which a run needs a small part.
pub const MIN_FILE: usize = 512 << 10;

/// L6: in [`LazyMode::Auto`] the functions that the load leaves out are at least this part (1 of 8) of
/// the text.
pub(crate) const LATER_PART: usize = 8;

/// L7: whether the compiles of all functions of a text of `text` bytes, one by one, read `again` bytes
/// ([`recognize::Recognized::read_again`]) and that is too much. In 72 large files of npm packages it
/// is at most 1.7 times the text, and 0.3 times in the middle one.
pub(crate) fn read_too_often(again: usize, text: usize) -> bool {
    again > 2 * text + (64 << 10)
}

thread_local! {
    static FILES: Cell<LazyEval> = const { Cell::new(LazyEval::Off) };
}

/// Which files that [`compile_file`] compiles on this thread get a lazy unit: none, those of
/// [`MIN_FILE`] bytes or more, or all. The isolate that runs them must have the lazy hooks
/// (`Isolate::set_lazy_eval_hooks` of `ep9_vm`, with [`crate::compile_one`]), and the units must stay
/// in it (L3).
pub fn set_lazy_files(files: LazyEval) {
    FILES.set(files);
}

/// Runs `compile` with no lazy file on this thread if `whole` says so: the unit serves more than one
/// load, and each load of a unit with stubs compiles its functions again.
pub fn compile_whole_if<T>(whole: impl FnOnce() -> bool, compile: impl FnOnce() -> T) -> T {
    let files = FILES.get();
    if files == LazyEval::Off || !whole() {
        return compile();
    }
    FILES.set(LazyEval::Off);
    let out = compile();
    FILES.set(files);
    out
}

/// Compiles the file `source` of a program: its lazy unit, if [`set_lazy_files`] asks for one and
/// there is one, else its eager unit.
///
/// # Errors
///
/// Those of the eager entry of `kind`.
pub fn compile_file(source: &str, kind: FileKind) -> Result<VerifiedUnit, CodegenError> {
    let mode = FILES.get().eval_mode();
    let lazy = mode.and_then(|mode| compile_file_lazy(source, kind, mode));
    lazy.map_or_else(|| kind.eager(source), Ok)
}

/// The lazy unit of the file `source`. `None`: the caller takes the eager entry of `kind`, which
/// gives the unit or the error. That is so for a text that the recognizer does not take, a text with
/// no function to skip, and in [`LazyMode::Auto`] a text under [`MIN_FILE`] or with few of its bytes
/// in functions (L6).
#[must_use]
pub fn compile_file_lazy(source: &str, kind: FileKind, mode: LazyMode) -> Option<VerifiedUnit> {
    let options = CompileOptions::default();
    let long = source.len() >= MIN_FILE || mode == LazyMode::Force;
    if !long || !options.embed_source || !recognize::is_on() || crate::worker::on_worker() {
        return None;
    }
    let of = match kind {
        FileKind::Script => TextOf::Script,
        FileKind::CompletionScript => TextOf::Completion,
        FileKind::Module => TextOf::Module,
    };
    let text: SourceText = source.into();
    let job = move || {
        let _limit = crate::l1::LimitScope::small();
        skeleton_unit(&text, Some(&text), options, mode, of)
    };
    let made = if let Some(_limit) = crate::l1::LimitScope::small_here() {
        job()
    } else {
        crate::l1::run(crate::l1::WORKER, job).ok()?
    };
    crate::buffers::make_room(source.len(), true);
    let (unit, facts) = made?;
    recognize::kept::keep_file(&unit, facts);
    Some(unit)
}

/// The eager unit of the text of `unit`, a unit of [`compile_file_lazy`] (the request for function 0,
/// `ep9_bytecode::function_request` Q7). Its function 0 never runs, so it has no completion value.
/// `None`: a limit of the compiler, which the load did not reach.
pub(crate) fn whole(unit: &CompiledUnit) -> Option<VerifiedUnit> {
    let opts = match unit.header.code_kind {
        CodeKind::Script => SourceOpts::script(Strictness::Sloppy),
        CodeKind::Module => SourceOpts::module(),
        CodeKind::Eval => return None,
    };
    let options = CompileOptions {
        engine_build_id: unit.header.engine_build_id,
        ..CompileOptions::default()
    };
    crate::compile(unit.source.as_ref()?, opts, options).ok()
}

/// The full path of a text of [`compile_file_lazy`], for the checks of the debug builds: `check` with
/// its program and its analysis.
#[cfg(any(test, debug_assertions))]
pub(crate) fn checked<R>(
    text: &str,
    of: TextOf,
    check: impl FnOnce(crate::bytecodegen::Parsed<'_>, &crate::ScopeAnalysis) -> R,
) -> Result<R, crate::CodegenError> {
    let allocator = oxc_allocator::Allocator::default();
    let opts = match of {
        TextOf::Module => SourceOpts::module(),
        TextOf::Eval | TextOf::Script | TextOf::Completion => {
            SourceOpts::script(Strictness::Sloppy)
        }
    };
    let mut program = crate::parse(&allocator, text, opts)?;
    if of == TextOf::Completion {
        let ast = oxc_ast::builder::AstBuilder::from_program(&allocator, &program);
        assert!(crate::eval::rewrite_completion(&ast, &mut program));
    }
    let semantic = crate::semantic(text, &program)?;
    let shared: SourceText = text.into();
    let fe = crate::FrontEnd {
        source: &shared,
        opts,
        program: &program,
        semantic: &semantic,
    };
    let analysis = crate::scope::analyze(&fe)?;
    Ok(check(
        crate::bytecodegen::Parsed::from_front_end(&fe),
        &analysis,
    ))
}

#[cfg(test)]
pub(crate) mod tests;
