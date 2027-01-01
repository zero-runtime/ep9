//! `ep9c inspect <unit>` (a1-design.md 4.1): the outcome of the unit on this host, then its
//! header, versions, sections and function count. One `key: value` line each, so a script (the
//! G13 check "inspect says load or native-n/a", a1-design.md section 7) reads one line:
//!
//! ```text
//!  outcome: <load | native-n/a | bytecode | source | load-error>   ep9_unit::bunit::open
//!  verdict: <the H35 S4 reason>                                     ep9_unit::verdict
//!  error: <why the unit does not load>                              load-error only
//!  size, container, build id, versions, target, source flags, native (header fields;
//!  a field that differs from this host names the host's value)
//!  section <kind> offset <o> size <s>                               one line per table entry
//!  functions: <n>                                                   the bytecode section
//!  native functions: <n>, text <s> bytes                            a unit whose native code runs
//! ```

use std::fmt::Write as _;

use ep9_bytecode::sha256::to_hex;
use ep9_bytecode::{CodeKind, decode_unit, unit_flags};
use ep9_unit::bunit::{self, Opened};
use ep9_unit::{
    Contract, HostInfo, MAX_SECTIONS, SECTION_ENTRY_SIZE, SECTION_TABLE_OFFSET, SectionKind,
    TableEntry, UnitHeader, target_abi, target_arch, unit_section, verdict,
};

/// The report of `bytes` on `host`, and whether the unit loads (every outcome but
/// `load-error`).
pub fn report(bytes: &[u8], host: &HostInfo) -> (String, bool) {
    let mut s = String::new();
    let opened = bunit::open(bytes, host);
    let _ = writeln!(s, "outcome: {}", opened.outcome_name());
    let _ = writeln!(s, "verdict: {}", verdict(bytes, host));
    if let Opened::LoadError(e) = &opened {
        let _ = writeln!(s, "error: {e}");
    }
    let _ = writeln!(s, "size: {} bytes", bytes.len());
    match UnitHeader::decode(bytes) {
        Ok(h) => header_lines(&mut s, bytes, &h, host),
        Err(e) => {
            let _ = writeln!(s, "header: {e}");
        }
    }
    let functions = match opened.unit() {
        Some(u) => Ok(u.functions.len()),
        None => match unit_section(bytes, SectionKind::Bytecode) {
            Some(code) => decode_unit(code)
                .map(|u| u.functions.len())
                .map_err(|e| e.to_string()),
            None => Err("no bytecode section".to_string()),
        },
    };
    let _ = match functions {
        Ok(n) => writeln!(s, "functions: {n}"),
        Err(e) => writeln!(s, "functions: unknown ({e})"),
    };
    if let Opened::Native { native, .. } = &opened {
        let (n, text) = (native.functions(), native.text_len());
        let _ = writeln!(s, "native functions: {n}, text {text} bytes");
    }
    (s, !matches!(opened, Opened::LoadError(_)))
}

fn header_lines(s: &mut String, bytes: &[u8], h: &UnitHeader, host: &HostInfo) {
    let _ = writeln!(
        s,
        "container: version {}, {} sections, content hash {}",
        ep9_unit::CONTAINER_VERSION,
        h.section_count,
        to_hex(&h.content_hash)
    );
    let _ = writeln!(
        s,
        "build id: {}{}",
        to_hex(&h.engine_build_id),
        host_value(
            h.engine_build_id == host.engine_build_id,
            &to_hex(&host.engine_build_id)
        )
    );
    let versions: Vec<String> = Contract::ALL
        .iter()
        .map(|&c| {
            let (u, v) = (h.versions.get(c), host.versions.get(c));
            format!("{} {u}{}", c.name(), host_value(u == v, &v.to_string()))
        })
        .collect();
    let _ = writeln!(s, "versions: {}", versions.join(", "));
    let _ = writeln!(
        s,
        "target: {}/{}{}, heap page 2^{}{}, cpu_required {:#x}",
        arch_name(h.target_arch),
        abi_name(h.target_abi),
        host_value(
            (h.target_arch, h.target_abi) == (host.target_arch, host.target_abi),
            &format!(
                "{}/{}",
                arch_name(host.target_arch),
                abi_name(host.target_abi)
            )
        ),
        h.heap_page_log2,
        host_value(
            h.heap_page_log2 == host.heap_page_log2,
            &format!("2^{}", host.heap_page_log2)
        ),
        h.cpu_required
    );
    let _ = writeln!(s, "source flags: {}", flags_text(h.source_flags));
    let _ = writeln!(
        s,
        "native: runtime_table_len {}, unit_data_slot {}, root_shapes {}, codegen_flags {}",
        h.runtime_table_len,
        h.unit_data_slot,
        to_hex(&h.root_shapes),
        to_hex(&h.codegen_flags)
    );
    let count = (h.section_count as usize).min(MAX_SECTIONS as usize);
    for i in 0..count {
        let at = SECTION_TABLE_OFFSET + i * SECTION_ENTRY_SIZE;
        let Some(entry) = bytes.get(at..at + SECTION_ENTRY_SIZE) else {
            let _ = writeln!(s, "section {i}: past the end of the file");
            break;
        };
        let _ = match TableEntry::decode(entry) {
            Ok(e) => writeln!(
                s,
                "section {} offset {} size {}",
                kind_name(e.kind()),
                e.offset(),
                e.size()
            ),
            Err(err) => writeln!(s, "section {i}: {err}"),
        };
    }
}

/// `""` when the unit's value is the host's, else `" (this engine: <host>)"`.
fn host_value(same: bool, host: &str) -> String {
    if same {
        String::new()
    } else {
        format!(" (this engine: {host})")
    }
}

fn arch_name(code: u8) -> String {
    match code {
        target_arch::X86_64 => "x86_64".into(),
        target_arch::AARCH64 => "aarch64".into(),
        c => format!("unknown arch {c}"),
    }
}

fn abi_name(code: u8) -> String {
    match code {
        target_abi::LINUX => "linux".into(),
        target_abi::APPLE => "apple".into(),
        target_abi::WINDOWS => "windows".into(),
        c => format!("unknown abi {c}"),
    }
}

fn kind_name(kind: u32) -> String {
    match SectionKind::from_u32(kind) {
        Some(k) => k.name().into(),
        None => format!("extension {kind:#x}"),
    }
}

/// The goal, strictness and TS bits of a `source_flags` word.
fn flags_text(flags: u32) -> String {
    let kind = CodeKind::from_u8((flags & unit_flags::CODE_KIND_MASK) as u8)
        .map_or("unknown kind", CodeKind::name);
    let mut out = format!(
        "{kind} {}",
        if flags & unit_flags::STRICT != 0 {
            "strict"
        } else {
            "sloppy"
        }
    );
    for (bit, name) in [
        (unit_flags::TYPESCRIPT, "typescript"),
        (
            unit_flags::TS_USE_DEFINE_FOR_CLASS_FIELDS,
            "use-define-for-class-fields",
        ),
        (
            unit_flags::TS_EXPERIMENTAL_DECORATORS,
            "experimental-decorators",
        ),
        (
            unit_flags::TS_EMIT_DECORATOR_METADATA,
            "emit-decorator-metadata",
        ),
    ] {
        if flags & bit != 0 {
            out.push(' ');
            out.push_str(name);
        }
    }
    let _ = write!(out, " ({flags:#x})");
    out
}
