//! Turn 0 of a run with options of node's command line (`cli/node.rs`): the modules before the program, the text
//! of stdin, the check of the syntax.
//!
//! ```text
//!  -r a   require(a) in a turn ─► --import b   import(b), the loop runs until it ends ─► the entry
//!                                                                                    └─► -c: compile, no run
//! ```

use std::io::Read as _;
use std::sync::Arc;

use super::*;
use crate::module::BOOT_NAME;
use crate::node::line;
use crate::state::Shown;

/// The name of the text of stdin (node's name).
pub(crate) const STDIN_NAME: &str = "[stdin]";

impl Runtime {
    /// The modules of `-r` and `--import`. `Err`: one of them ended the run.
    pub(super) fn preload(&mut self, entry: &Entry) -> Result<(), RtError> {
        let node = Arc::clone(&self.shared.node);
        let (requires, mut imports) = (node.list("--require"), node.list("--import"));
        if matches!(entry, Entry::Tests) {
            // (the processes of the test files have them, or `test_runner/runner.rs` loads them behind the global setup)
            if node.text("--test-isolation") == Some("none") {
                return Ok(());
            }
            imports = &[];
        }
        if requires.is_empty() && imports.is_empty() {
            return Ok(());
        }
        let cwd = self.base.clone();
        let mut host = VmHost::new(&mut self.isolate, Rc::clone(&self.shared));
        let turn = host.turn(|cx, k| line::require_all(cx, k, &node, &cwd));
        self.ended(turn)?;
        if imports.is_empty() {
            return Ok(());
        }
        let boot = boot_script()?;
        let mut host = VmHost::new(&mut self.isolate, Rc::clone(&self.shared));
        let turn = host.turn(|cx, k| {
            let import = cx.run_script(boot, BOOT_NAME)?;
            let all = line::import_all(cx, &node, import)?;
            keep::set_main(cx, k, all)
        });
        self.ended(turn)?;
        // (the program starts when the promise of the imports settles; until then this is its loop)
        loop {
            let pending = self.isolate.with_cx(|cx| {
                let k = keep::of_global(cx)?;
                keep::main_pending(cx, k)
            });
            if !matches!(pending, Ok(true)) {
                return Ok(());
            }
            match self.run_loop(RunMode::Once) {
                LoopState::Alive => {}
                LoopState::Done => match self.status {
                    Some(s) => return Err(RtError::Js(s)),
                    // Nothing can end the wait: `run_rest` sees the pending promise.
                    None => {
                        self.main = Some(self.base.display().to_string());
                        return Err(RtError::Js(EXIT_UNSETTLED_TLA as u8));
                    }
                },
            }
        }
    }

    fn ended(&mut self, turn: crate::loop_::Turn) -> Result<(), RtError> {
        match turn {
            crate::loop_::Turn::Continue => Ok(()),
            crate::loop_::Turn::Exit(s) => {
                self.status = Some(s);
                Err(RtError::Js(s))
            }
        }
    }

    /// A module of `-r` has put its own function at `Module.runMain`: that one runs the entry.
    pub(super) fn ran_by_program(&mut self, entry: &Path) -> Result<bool, RtError> {
        let shared = Rc::clone(&self.shared);
        let early = !shared.node.list("--require").is_empty() && shared.module_class.get();
        if !early || shared.workers.is_worker() || shared.node.on("--check") {
            return Ok(false);
        }
        let abs = resolved(&self.entry_path(entry));
        let ran = Cell::new(false);
        let mut host = VmHost::new(&mut self.isolate, Rc::clone(&self.shared));
        let turn = host.turn(|cx, k| {
            let r = crate::node::run_patched_main(cx, k, &abs.display().to_string());
            ran.set(!matches!(r, Ok(false)));
            r.map(drop)
        });
        self.ended(turn)?;
        Ok(ran.get())
    }

    /// The entry as it runs: the text of stdin is read, a file with no extension is found.
    pub(super) fn found_entry(&mut self, entry: Entry) -> Result<Found0, RtError> {
        let node = Arc::clone(&self.shared.node);
        let print = node.on("--print");
        match entry {
            Entry::Stdin => {
                let mut bytes = Vec::new();
                let read = std::io::stdin().lock().read_to_end(&mut bytes);
                read.map_err(|e| RtError::Io(format!("cannot read stdin: {e}")))?;
                let code = String::from_utf8_lossy(&bytes).into_owned();
                let kind = node.input_kind();
                let _ = self.shared.stdin_text.set(code.clone());
                Ok(Found0::Text(code, kind, STDIN_NAME))
            }
            Entry::Eval { code, kind } => {
                let text = match kind {
                    EntryKind::Auto | EntryKind::CommonJs if !self.shared.workers.is_worker() => {
                        line::with_crypto(code, print)
                    }
                    _ => code,
                };
                Ok(Found0::Text(text, kind, EVAL_NAME))
            }
            Entry::File(path) if !self.shared.workers.is_worker() => {
                let given = self.entry_path(&path);
                let abs = resolved(&given);
                // (a `..` behind a link to a folder: node takes it away by the text)
                let path = match given
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
                {
                    true => abs.clone(),
                    false => given,
                };
                if abs.is_file() || load::is_device(&abs) {
                    return Ok(Found0::File(Entry::File(path)));
                }
                let found = self.shared.loader.borrow_mut().entry_file(abs.clone());
                if found == abs && node.argv0.is_some() {
                    return Err(self.no_entry_file(&abs));
                }
                Ok(Found0::File(Entry::File(if found == abs {
                    path
                } else {
                    found
                })))
            }
            entry => Ok(Found0::File(entry)),
        }
    }

    /// node's error for an entry that is no file.
    fn no_entry_file(&mut self, path: &Path) -> RtError {
        let path = path.display();
        self.shared.out.error_line(&format!(
            "node:internal/modules/cjs/loader\n  throw err;\n  ^\n\nError: Cannot find module '{path}' {{\n  \
             code: 'MODULE_NOT_FOUND',\n  requireStack: []\n}}\n\nNode.js {}",
            crate::node::process::NODE_VERSION_V
        ));
        self.status = Some(EXIT_JS_ERROR);
        RtError::Js(EXIT_JS_ERROR)
    }
}

/// `path.resolve(file)`: an absolute path with no `.` and no `..` in it.
pub(super) fn resolved(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    match abs.to_str() {
        // (Windows: `absolute` has done it)
        Some(text) if cfg!(unix) => crate::node::path::resolve_str(&[text.to_owned()], "/").into(),
        _ => abs,
    }
}

/// What [`Runtime::found_entry`] found.
pub(super) enum Found0 {
    /// A text that is no file: its goal and its name.
    Text(String, EntryKind, &'static str),
    File(Entry),
}

/// The unit of the host script whose value is a function that imports its argument.
pub(super) fn boot_script() -> Result<ep9_bytecode::VerifiedUnit, RtError> {
    load::host_code(BOOT_SOURCE, load::HostKind::TsScript, |text| {
        ep9_frontend::compile_typescript_script_with_completion(
            text,
            Strictness::Strict,
            ep9_bytecode::TsFlags::DEFAULT,
        )
    })
    .map_err(|e| RtError::Isolate(format!("the boot script does not compile: {e:?}")))
}

/// The line `line` of a source and a mark under `column`.
fn marked(file: &str, line: u32, column: u32, source: Option<&str>) -> String {
    let text = source.and_then(|s| s.lines().nth(line.saturating_sub(1) as usize));
    let pad = " ".repeat(column.saturating_sub(1) as usize);
    match text {
        Some(text) => format!("{file}:{line}\n{text}\n{pad}^\n"),
        None => format!("{file}:{line}\n"),
    }
}

/// node's text of an uncaught error: the place of the throw with its line, the stack, the version.
/// `shown`: [`show_uncaught`](crate::node::process::show_uncaught).
pub(crate) fn uncaught_text(
    e: &ep9_vm::Exception,
    place: Option<&str>,
    shown: Option<Shown>,
    shared: &Shared,
) -> String {
    let at = shown.as_ref().and_then(|s| s.at.as_ref());
    let has_throw = at.is_some();
    let place = match (place, at.or(e.location.as_ref())) {
        (Some(place), _) => format!("{place}\n"),
        // (the module that runs `--import`: node shows its own code there)
        (None, Some(at)) if at.file == BOOT_NAME => String::new(),
        (None, Some(at)) => {
            let read = || {
                let path = Path::new(&at.file);
                path.is_absolute()
                    .then(|| std::fs::read_to_string(path).ok())?
            };
            let source = match at.file.as_str() {
                EVAL_NAME => shared.node.text("--eval").map(str::to_owned),
                STDIN_NAME => shared.stdin_text.get().cloned(),
                _ => read(),
            };
            marked(&at.file, at.line, at.column, source.as_deref())
        }
        (None, None) => String::new(),
    };
    let version = crate::node::process::NODE_VERSION_V;
    let text = shown.as_ref().map(|s| s.text.as_str());
    if has_throw && shown.as_ref().is_some_and(|s| !s.is_error) {
        // (node prints the place of a value that is no error at once)
        let text = text.unwrap_or_default();
        return format!("\n{place}{text}\n\nNode.js {version}");
    }
    let text = text.or(e.stack.as_deref()).unwrap_or(&e.message);
    format!("{place}\n{text}\n\nNode.js {version}")
}

/// node's text of a compile error of the entry: the line, a mark under the place, the error.
pub(super) fn syntax_text(file: &str, source: &str, e: &CodegenError, cjs: bool) -> String {
    let (_, kind, message) = compile_error_parts(file, e, cjs);
    let position = match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => errors.first().position,
        CodegenError::Compile(CompileError::Range(r)) => r.position,
        _ => None,
    };
    let kind = match kind {
        ErrorKind::RangeError => "RangeError",
        _ => "SyntaxError",
    };
    let place = position.map_or_else(
        || format!("{file}\n"),
        |p| {
            let column = match cjs {
                true => cjs::source_column(p.line, p.column),
                false => p.column,
            };
            marked(file, p.line, column, Some(source))
        },
    );
    format!(
        "{place}\n{kind}: {message}\n\nNode.js {}",
        crate::node::process::NODE_VERSION_V
    )
}
