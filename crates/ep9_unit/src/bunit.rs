//! Opening a bytecode unit (`.ep9u`, A1; docs/plan/notes/a1-design.md section 4.3): an H35
//! container with a `bytecode` and a `source` section that `ep9c` writes. In every build (the
//! writer, `crate::blob`, is `aot` only).
//!
//! ```text
//!  open(bytes, host)
//!    the verdict of the bytes                               (crate::check, S4 steps 1-4)
//!      LoadError ----------------------------------------> LoadError (no section is used)
//!      header source flags name eval code ---------------> LoadError (row I9: eval code is
//!                                                          never in a unit)
//!      BuildId | bytecode ABI ---------------------------> Source: the source section and the
//!                                                          header source flags, for the compiler
//!      Load, or a step-4 difference:
//!        then the sections must agree, else LoadError ("sections do not agree"):
//!          inner unit build id == header build id; inner flags == header source_flags;
//!          inner source_len == source section length; inner source absent, or byte-equal to
//!          the source section (TypeScript: the text without the types, of the same length);
//!          decode; attach the source section; verify (its source hash);
//!          the module cells of the module records (`bad_records`)
//!        no text section, Load --------------------------> Load(unit)
//!        no text section, a step-4 difference -----------> NativeNa(unit): nothing to drop;
//!                                                          counted by reason, no warning
//!        a text section, Load, a function table and
//!          unwind data that decode ----------------------> Native(unit, NativePart): the caller
//!                                                          gives the part to an isolate that runs
//!                                                          unit code ([`NativePart::code`])
//!        a text section, else ---------------------------> Bytecode(unit)
//! ```
//!
//! NATIVE-N/A is the one new rule (a1-design.md 4.3; a1-adr-fill.md item 2): a unit with no
//! text section has no native part, so a step-4 difference (another root-shape hash, CPU,
//! native contract version, ...) loses nothing. [`crate::check()`] still gives BYTECODE for it;
//! the rule is here, in the caller. The H35 S5 line (no warning, not an error under
//! `--unit-strict`) lands with the first binary that prints the warning (PR-C); until then
//! this module only names the outcome.
//!
//! The check of the sections against each other is the a1-adr-fill.md item 8 text: the content
//! hash cannot catch it, since a writer can hash a container made from parts that do not
//! belong together.
//!
//! A unit is trusted code (H35, D6), and these checks do not change that: they find a damaged unit
//! and a unit of another build, text or goal. A unit that somebody wrote on purpose can hold the
//! bytecode of any program.

use core::fmt;

use ep9_bytecode::sha256::sha256;
use ep9_bytecode::{
    CodeKind, CompiledUnit, LoadError, VerifiedUnit, VerifyError, VerifyErrorKind, decode_unit,
    peek_header, unit_flags, verify,
};

use crate::cache::{flags_fit, unit_source_flags};
use crate::check::{Outcome, Sections, Verdict, with_parts};
use crate::codes::SectionKind;
use crate::functions;
use crate::header::{BadUnit, UnitHeader, compat_flags};
use crate::host::HostInfo;

/// Why a bytecode unit gives a load error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// S4 step 1 or 2.
    Check(BadUnit),
    /// The sections do not agree (what differs).
    Disagree(&'static str),
    /// The CompiledUnit in the bytecode section does not decode.
    Bytecode(LoadError),
    /// The verifier refused the CompiledUnit.
    Verify(VerifyError),
    /// A module cell of the module records is out of range, or the module has no scope.
    Records(&'static str),
    /// The source section is not UTF-8.
    SourceUtf8,
    /// The header source flags name the eval code kind (row I9: never in a unit).
    EvalCode,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Check(e) => e.fmt(f),
            Self::Disagree(what) => write!(f, "sections do not agree: {what}"),
            Self::Bytecode(e) => write!(f, "bytecode section: {e}"),
            Self::Verify(e) => write!(f, "bytecode section: verification failed: {e}"),
            Self::Records(what) => write!(f, "bytecode section: module records: {what}"),
            Self::SourceUtf8 => f.write_str("the source section is not UTF-8"),
            Self::EvalCode => f.write_str("eval code is never in a bytecode unit"),
        }
    }
}

impl std::error::Error for OpenError {}

/// What [`open`] gives.
#[derive(Debug)]
pub enum Opened<'a> {
    /// Every check passed and the unit has no text section: use every section.
    Load(VerifiedUnit),
    /// A step-4 difference on a unit with no text section: every section is used; the
    /// verdict is the reason (counted, no warning).
    NativeNa {
        /// The unit, with the source section attached.
        unit: VerifiedUnit,
        /// The step-4 difference.
        verdict: Verdict,
    },
    /// Every check passed and the unit has native code (A3): use every section, or leave the native
    /// part out in an isolate that runs no unit code.
    Native {
        /// The unit, with the source section attached.
        unit: VerifiedUnit,
        /// The native part, which borrows the bytes of the unit.
        native: NativePart<'a>,
    },
    /// A unit with a text section that does not run here: its bytecode runs. `verdict` is `Load` when
    /// the function table or the unwind section is missing or bad.
    Bytecode {
        /// The unit, with the source section attached.
        unit: VerifiedUnit,
        /// The S4 verdict.
        verdict: Verdict,
    },
    /// Another engine build or bytecode ABI: compile the source section with these flags.
    Source {
        /// The source section.
        source: &'a str,
        /// The header source flags (goal, strict, TS bits).
        flags: u32,
        /// The step-3 difference.
        verdict: Verdict,
    },
    /// A clean load error: no section is used.
    LoadError(OpenError),
}

impl Opened<'_> {
    /// The outcome name in the counts: `load`, `native-n/a`, `bytecode`, `source` or
    /// `load-error`.
    pub fn outcome_name(&self) -> &'static str {
        match self {
            Self::Load(_) | Self::Native { .. } => "load",
            Self::NativeNa { .. } => "native-n/a",
            Self::Bytecode { .. } => "bytecode",
            Self::Source { .. } => "source",
            Self::LoadError(_) => "load-error",
        }
    }

    /// The unit, for the outcomes that run it.
    pub fn unit(&self) -> Option<&VerifiedUnit> {
        match self {
            Self::Load(u)
            | Self::NativeNa { unit: u, .. }
            | Self::Native { unit: u, .. }
            | Self::Bytecode { unit: u, .. } => Some(u),
            Self::Source { .. } | Self::LoadError(_) => None,
        }
    }
}

/// Opens the bytecode unit `bytes` on `host` (module doc). The caller passes the isolate's
/// `HostInfo` (a1-design.md B-1: no A1 function calls `HostInfo::current` itself). Never
/// panics.
///
/// A big unit is hashed on a second thread while this one reads its sections
/// (`check::with_parts`); the answer is the same.
pub fn open<'a>(bytes: &'a [u8], host: &HostInfo) -> Opened<'a> {
    open_with_text(bytes, host).0
}

/// [`open`], and the source section: the text of the file that the unit was made from. For a TypeScript
/// unit that is not the source of the unit ([`stale_typescript`]). Empty for a load error of the check.
pub fn open_with_text<'a>(bytes: &'a [u8], host: &HostInfo) -> (Opened<'a>, &'a str) {
    let opened = with_parts(bytes, host, |verdict, header, sections| {
        let source = sections.get(SectionKind::Source).map(|r| &bytes[r]);
        let text = source.and_then(|s| core::str::from_utf8(s).ok());
        let opened = open_parts(bytes, host, verdict, header, sections);
        (opened, text.unwrap_or_default())
    });
    opened.unwrap_or_else(|e| (Opened::LoadError(OpenError::Check(e)), ""))
}

/// [`open`] behind S4 steps 1 and 2: the outcome of `verdict`.
fn open_parts<'a>(
    bytes: &'a [u8],
    host: &HostInfo,
    verdict: Verdict,
    header: &UnitHeader,
    sections: &Sections,
) -> Opened<'a> {
    // Before any outcome: a SOURCE outcome would hand eval flags to the compiler.
    if header.source_flags & unit_flags::CODE_KIND_MASK == CodeKind::Eval as u32 {
        return Opened::LoadError(OpenError::EvalCode);
    }
    let section = |k: SectionKind| sections.get(k).map(|r| &bytes[r]);
    // Step 1 makes both required sections present.
    let (Some(code), Some(source)) = (section(SectionKind::Bytecode), section(SectionKind::Source))
    else {
        return Opened::LoadError(OpenError::Disagree("a required section is missing"));
    };
    let Ok(source) = core::str::from_utf8(source) else {
        return Opened::LoadError(OpenError::SourceUtf8);
    };
    match verdict.outcome() {
        Outcome::LoadError => match verdict {
            Verdict::LoadError(e) => Opened::LoadError(OpenError::Check(e)),
            _ => Opened::LoadError(OpenError::Disagree("verdict")),
        },
        Outcome::Source => Opened::Source {
            source,
            flags: header.source_flags,
            verdict,
        },
        Outcome::Load | Outcome::Bytecode => {
            let unit = match inner_unit(code, source, header) {
                Ok(u) => u,
                Err(e) => return Opened::LoadError(e),
            };
            if section(SectionKind::Text).is_some() {
                let native = (verdict == Verdict::Load)
                    .then(|| native_part(host, header, &section))
                    .flatten();
                match native {
                    Some(native) => Opened::Native { unit, native },
                    None => Opened::Bytecode { unit, verdict },
                }
            } else if verdict == Verdict::Load {
                Opened::Load(unit)
            } else {
                Opened::NativeNa { unit, verdict }
            }
        }
    }
}

/// The CompiledUnit of the bytecode section with the source section attached, after the
/// checks that the sections agree.
fn inner_unit(code: &[u8], source: &str, header: &UnitHeader) -> Result<VerifiedUnit, OpenError> {
    let peek = peek_header(code).map_err(|e| match e {
        // The header's bytecode ABI is this engine's (else SOURCE), so the inner one differs.
        LoadError::AbiMismatch { .. } => OpenError::Disagree("bytecode ABI"),
        e => OpenError::Bytecode(e),
    })?;
    if peek.engine_build_id != header.engine_build_id {
        return Err(OpenError::Disagree("build id"));
    }
    let mut unit = decode_unit(code).map_err(OpenError::Bytecode)?;
    if unit_source_flags(&unit.header) != header.source_flags {
        return Err(OpenError::Disagree("flags"));
    }
    if unit.header.source_len as usize != source.len() {
        return Err(OpenError::Disagree("source length"));
    }
    match &unit.source {
        // The text without the types: `ep9_unit::blob::write_unit`.
        Some(inside) if **inside != *source && unit.header.typescript.is_none() => {
            return Err(OpenError::Disagree("a second source copy"));
        }
        // decode_unit checked an inner copy against the inner hash.
        Some(_) => {}
        None => unit.source = Some(source.into()),
    }
    let unit = verify(unit).map_err(|e| match e.kind {
        VerifyErrorKind::Source => OpenError::Disagree("source hash"),
        _ => OpenError::Verify(e),
    })?;
    match bad_records(&unit) {
        Some(what) => Err(OpenError::Records(what)),
        None => Ok(unit),
    }
}

/// What is out of range in the module records of `unit` (H25, D6 rule 2: each index of a unit is
/// checked before its use). The verifier checks their string ids and request indices, and that no
/// cell is 0. The VM takes scope 0 for the environment of a module, and makes a box for each cell
/// up to the highest one.
fn bad_records(unit: &CompiledUnit) -> Option<&'static str> {
    let m = unit.module_records.as_ref()?;
    // BytecodeGen numbers the cells (`module_cells`): the exported bindings 1..=n, at most 1 for each
    // local export entry; the imports -1..=-n, 1 for each import entry.
    let in_range = |cell: i32, n: usize| (1..=n).contains(&(cell.unsigned_abs() as usize));
    let import = |cell: i32| cell < 0 && in_range(cell, m.import_entries.len());
    let export = |cell: i32| cell > 0 && in_range(cell, m.local_export_entries.len());
    if unit.scopes.is_empty() {
        Some("the module has no scope")
    } else if !m.import_entries.iter().all(|e| import(e.cell)) {
        Some("the cell of an import is out of range")
    } else if !(m.local_export_entries.iter()).all(|e| export(e.cell) || import(e.cell)) {
        Some("the cell of an export is out of range")
    } else {
        None
    }
}

/// Why `unit` does not serve a run of the file text `text` with the flags `flags`; `None`: it was
/// made from them (`ep9 --unit u.ep9u f.js`: else the unit is stale and the file is compiled).
///
/// The rule of a cache hit (the same code kind and TS bits, a strict unit when strict was asked for,
/// the same source length and SHA-256), and 1 rule more. A cache key holds the request, so a strict
/// unit under a sloppy key comes from a directive. A unit file has no key: `ep9c --strict` makes a
/// strict unit of a sloppy text too, and that unit is another program. So a strict script unit
/// serves a sloppy run only when the text itself is strict.
///
/// A unit with its source inside is a [`VerifiedUnit`], so `source_hash` is the hash of that source:
/// the two texts are compared byte by byte, and `text` is not hashed.
pub fn stale_reason(unit: &VerifiedUnit, text: &str, flags: u32) -> Option<&'static str> {
    let made = unit_source_flags(&unit.header);
    if !flags_fit(made, flags) {
        return Some("the unit has another goal (script, module) or is not strict");
    }
    let same = match &unit.source {
        Some(source) => **source == *text,
        None => {
            unit.header.source_len as usize == text.len()
                && unit.header.source_hash == sha256(text.as_bytes())
        }
    };
    if !same {
        return Some("the text of the file is not the text of the unit");
    }
    let strict_by_flag = unit.header.code_kind == CodeKind::Script
        && made & !flags & unit_flags::STRICT != 0
        && !strict_by_text(text);
    strict_by_flag.then_some("the unit is strict by a flag, and the run is not")
}

/// [`stale_reason`] of a unit for the TypeScript file text `text`, as an ES module. `made_from`: the
/// text that the unit was made from ([`open_with_text`]). The unit's own source is the text without the
/// types, and to make that of `text` is a parse: so the two file texts are compared. The TypeScript flags
/// come from the project of the file, which the caller knows (`unit.header.typescript`).
pub fn stale_typescript(unit: &VerifiedUnit, made_from: &str, text: &str) -> Option<&'static str> {
    if unit.header.typescript.is_none() {
        Some("the unit is of a JavaScript text")
    } else if unit.header.code_kind != CodeKind::Module {
        Some("the unit has another goal (script, module) or is not strict")
    } else {
        (made_from != text).then_some("the text of the file is not the text of the unit")
    }
}

/// Whether `unit` was made from the file text `text` with the requested flags `flags`
/// ([`stale_reason`]).
pub fn fits_text(unit: &VerifiedUnit, text: &str, flags: u32) -> bool {
    stale_reason(unit, text, flags).is_none()
}

// ---- the directive prologue ----------------------------------------------------------------------

/// The line terminators of ECMAScript.
const LINE_ENDS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];

/// Whether the directive prologue of the script `text` has a Use Strict Directive (ES2026 11.2.1),
/// so the text is strict code with no flag. A scan of the first statements, not a parse, for a text
/// that compiles. Where it is not sure, the answer is false: the caller then compiles the text.
fn strict_by_text(text: &str) -> bool {
    let mut rest = match text.strip_prefix("#!") {
        Some(line) => line.trim_start_matches(|c| !LINE_ENDS.contains(&c)),
        None => text,
    };
    loop {
        rest = skip_space(rest).0;
        let Some(quote @ ('\'' | '"')) = rest.chars().next() else {
            return false;
        };
        let literal = &rest[1..];
        let mut escaped = false;
        let end = literal.find(|c| {
            let ends = c == quote && !escaped;
            escaped = c == '\\' && !escaped;
            ends
        });
        let Some(end) = end else { return false };
        let (after, new_line) = skip_space(&literal[end + 1..]);
        rest = match after.strip_prefix(';') {
            Some(next) => next,
            None if after.is_empty() || (new_line && !continues(after)) => after,
            // The literal is a part of a longer expression: the end of the prologue.
            None => return false,
        };
        // The exact source characters: an escape makes it no Use Strict Directive.
        if &literal[..end] == "use strict" {
            return true;
        }
    }
}

/// `s` after its white space and comments, and whether a line ended in them.
fn skip_space(mut s: &str) -> (&str, bool) {
    let mut new_line = false;
    loop {
        let t = s.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        new_line |= s[..s.len() - t.len()].contains(LINE_ENDS);
        if let Some(comment) = t.strip_prefix("//") {
            s = comment.trim_start_matches(|c| !LINE_ENDS.contains(&c));
        } else if let Some((comment, after)) = t.strip_prefix("/*").and_then(|c| c.split_once("*/"))
        {
            new_line |= comment.contains(LINE_ENDS);
            s = after;
        } else {
            return (t, new_line);
        }
    }
}

/// Whether `rest`, the start of a line, can go on with the expression of the line before, so no `;`
/// comes in between (ES2026 12.10). `++`, `--` and an HTML-like comment count as such a start too.
fn continues(rest: &str) -> bool {
    let in_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '\\');
    let word = rest.split(|c| !in_word(c)).next();
    matches!(word, Some("in" | "instanceof"))
        || rest.starts_with("!=")
        || rest.starts_with([
            '.', '?', '[', '(', '`', '+', '-', '*', '/', '%', '&', '|', '^', '<', '>', '=', ',',
        ])
}

// ---- the native part (A3) ------------------------------------------------------------------------

/// One row of [`NativePart`], as `ep9_vm::Cx::unit_code` takes it: function, digest, kind,
/// lowering, tag, entry, length, CPU bits, the words of its loops ([`functions::loop_words`]), its deopt table,
/// the words of its links.
type Row = (
    u32,
    [u8; 16],
    u8,
    u8,
    u8,
    u32,
    u32,
    u64,
    Vec<u32>,
    Vec<u8>,
    Vec<u32>,
);

/// The native part of a unit whose checks all passed ([`Opened::Native`]): its text, its unwind
/// section and its function table. It borrows the bytes that were checked, so they cannot change
/// between the check and [`NativePart::code`].
#[derive(Clone, Debug)]
pub struct NativePart<'a> {
    host: HostInfo,
    content_hash: [u8; 32],
    text: &'a [u8],
    unwind: &'a [u8],
    pads: bool,
    rows: Vec<Row>,
}

impl NativePart<'_> {
    /// The functions with native code (a function with 2 variants counts twice).
    pub fn functions(&self) -> usize {
        self.rows.len()
    }

    /// The length of the text.
    pub fn text_len(&self) -> usize {
        self.text.len()
    }

    /// A copy of the native part for the load of `unit` (`ep9_vm::UnitCode::offer`): each function of it
    /// then gets its native code when it is hot, in an isolate whose preset runs unit code. `None`, and
    /// `unit` runs its bytecode: the part was opened for another host than this one, or its function
    /// table does not lie in the text in pieces.
    pub fn code(&self, unit: &VerifiedUnit) -> Option<ep9_vm::UnitCode> {
        let now = HostInfo::current();
        if self.host != now {
            return None;
        }
        // SAFETY: `open` made this value from bytes that it checked: the verdict (S4 steps 1-4) was
        // Load on the host that this process runs on (compared just now), and the fields are the
        // sections and the content hash of those bytes, which the borrow keeps unchanged. `unit` only
        // names the source text: a function runs this code only if its bytecode has the digest that
        // the table binds the code to.
        #[allow(unsafe_code)]
        unsafe {
            ep9_vm::Cx::unit_code(
                unit,
                self.content_hash,
                self.text,
                self.unwind,
                self.pads,
                now.cpu_features,
                &self.rows,
            )
        }
    }
}

/// The native part of the sections of a unit with the verdict Load; `None` when there is no function
/// table or no unwind section, or the table is bad. A variant that names a fuse has no row: this
/// loader checks no fuse.
fn native_part<'a>(
    host: &HostInfo,
    header: &UnitHeader,
    section: &impl Fn(SectionKind) -> Option<&'a [u8]>,
) -> Option<NativePart<'a>> {
    let text = section(SectionKind::Text)?;
    let unwind = section(SectionKind::Unwind)?;
    let rodata = section(SectionKind::Rodata)?;
    let (entries, _) = functions::decode(rodata, text.len()).ok()?;
    let mut rows = Vec::with_capacity(entries.len());
    for e in &entries {
        for v in e.variants.iter().filter(|v| v.fuse_count == 0) {
            // `decode` checked the range.
            let deopt = match v.meta {
                functions::NO_META => Vec::new(),
                at => rodata
                    .get(at as usize..)?
                    .get(..v.meta_len as usize)?
                    .to_vec(),
            };
            rows.push((
                e.function,
                e.digest,
                v.kind.code(),
                v.lowering,
                v.tag,
                v.entry,
                v.text_len,
                v.cpu_required,
                functions::loop_words(&v.loops),
                deopt,
                v.links.clone(),
            ));
        }
    }
    Some(NativePart {
        host: *host,
        content_hash: header.content_hash,
        text,
        unwind,
        pads: header.compat_flags & compat_flags::HAS_PADS != 0,
        rows,
    })
}
