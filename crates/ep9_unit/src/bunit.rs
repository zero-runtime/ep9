//! Opening a bytecode unit (`.ep9u`, A1; docs/plan/notes/a1-design.md section 4.3): an H35
//! container with a `bytecode` and a `source` section that `ep9c` writes. In every build (the
//! writer, `crate::blob`, is `aot` only).
//!
//! ```text
//!  open(bytes, host)
//!    verdict(bytes, host)                                   (crate::check, S4 steps 1-4)
//!      LoadError ----------------------------------------> LoadError (no section is used)
//!      header source flags name eval code ---------------> LoadError (row I9: eval code is
//!                                                          never in a unit)
//!      BuildId | bytecode ABI ---------------------------> Source: the source section and the
//!                                                          header source flags, for the compiler
//!      Load, or a step-4 difference:
//!        then the sections must agree, else LoadError ("sections do not agree"):
//!          inner unit build id == header build id; inner flags == header source_flags;
//!          inner source_len == source section length; inner source absent, or byte-equal to
//!          the source section; decode; attach the source section; verify (its source hash)
//!        no text section, Load --------------------------> Load(unit)
//!        no text section, a step-4 difference -----------> NativeNa(unit): nothing to drop;
//!                                                          counted by reason, no warning
//!        a text section ---------------------------------> Bytecode(unit): native code is the
//!                                                          A2 loader's case, not A1's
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

use core::fmt;

use ep9_bytecode::sha256::sha256;
use ep9_bytecode::{
    CodeKind, CompiledUnit, LoadError, VerifiedUnit, VerifyError, VerifyErrorKind, decode_unit,
    peek_header, unit_flags, verify,
};

use crate::cache::{flags_fit, unit_source_flags};
use crate::check::{Outcome, Verdict, verdict_parts};
use crate::codes::SectionKind;
use crate::header::BadUnit;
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
    /// A unit with a text section: A1 runs its bytecode (native code is the A2 loader's).
    /// `verdict` is `Load` when only the opener, not the host, leaves the native part out.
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
            Self::Load(_) => "load",
            Self::NativeNa { .. } => "native-n/a",
            Self::Bytecode { .. } => "bytecode",
            Self::Source { .. } => "source",
            Self::LoadError(_) => "load-error",
        }
    }

    /// The unit, for the outcomes that run it.
    pub fn unit(&self) -> Option<&VerifiedUnit> {
        match self {
            Self::Load(u) | Self::NativeNa { unit: u, .. } | Self::Bytecode { unit: u, .. } => {
                Some(u)
            }
            Self::Source { .. } | Self::LoadError(_) => None,
        }
    }
}

/// Opens the bytecode unit `bytes` on `host` (module doc). The caller passes the isolate's
/// `HostInfo` (a1-design.md B-1: no A1 function calls `HostInfo::current` itself). Never
/// panics.
pub fn open<'a>(bytes: &'a [u8], host: &HostInfo) -> Opened<'a> {
    let (verdict, parts) = verdict_parts(bytes, host);
    let Some((header, sections)) = parts else {
        return match verdict {
            Verdict::LoadError(e) => Opened::LoadError(OpenError::Check(e)),
            // Steps 1 and 2 passed whenever there is no LoadError verdict.
            _ => Opened::LoadError(OpenError::Disagree("no sections")),
        };
    };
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
            let unit = match inner_unit(code, source, &header) {
                Ok(u) => u,
                Err(e) => return Opened::LoadError(e),
            };
            if section(SectionKind::Text).is_some() {
                Opened::Bytecode { unit, verdict }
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
fn inner_unit(
    code: &[u8],
    source: &str,
    header: &crate::header::UnitHeader,
) -> Result<VerifiedUnit, OpenError> {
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
        Some(inside) if inside != source => {
            return Err(OpenError::Disagree("a second source copy"));
        }
        // decode_unit checked an inner copy against the inner hash.
        Some(_) => {}
        None => unit.source = Some(source.to_owned()),
    }
    verify(unit).map_err(|e| match e.kind {
        VerifyErrorKind::Source => OpenError::Disagree("source hash"),
        _ => OpenError::Verify(e),
    })
}

/// Whether `unit` was made from the file text `text` with the requested flags `flags`
/// (`ep9 --unit u.ep9u f.js`: else the unit is stale and the file is compiled). The rule of a
/// cache hit: the same code kind and TS bits, a strict unit when strict was asked for, and the
/// same source length and SHA-256.
pub fn fits_text(unit: &CompiledUnit, text: &str, flags: u32) -> bool {
    unit.header.source_len as usize == text.len()
        && flags_fit(unit_source_flags(&unit.header), flags)
        && unit.header.source_hash == sha256(text.as_bytes())
}
