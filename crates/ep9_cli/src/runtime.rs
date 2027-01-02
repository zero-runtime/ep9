//! `ep9 run <file>`: the runtime `ep9_rt` in the `ep9` binary (H40 stage 6).
//!
//! The command line is the one of the dev binary `ep9rt`: both call [`ep9_rt::cli`]. What `ep9 run`
//! adds:
//! - the default port: an ES module file whose default export has a `fetch` function is served on
//!   127.0.0.1 at `--port`, else at the env var `PORT`, else at 3000 (R40 MD-8);
//! - the unit loader (`--unit-dir`) and the code cache (`code_cache.rs`);
//! - native addons (`--no-addons` turns them off). The other commands of `ep9` never load one;
//! - the tier flags (`--tier`, `--force-tier`, `--tier-report`, `--jitless`, `--hybrid`), wired through
//!   `ep9_tier` here so `ep9_rt` stays mode-blind (H40 rule 6).

use std::ffi::OsStr;
use std::process::ExitCode;

use ep9_rt::cli::{self, Front};
use ep9_rt::load::{HostKind, HostUnit};
use ep9_vm::ExecOptions;

use crate::args::{self, Tier};
use crate::code_cache;
use crate::run::EXIT_USAGE;

/// The TS files of the runtime as bytecode units, made at the build (`build_host_units.rs`,
/// which has the form).
static HOST_UNITS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/host_units.bin"));

/// The units of [`HOST_UNITS`].
fn host_units() -> Vec<HostUnit> {
    let mut units = Vec::new();
    let Some((&count, tail)) = HOST_UNITS.split_first_chunk::<4>() else {
        return units;
    };
    let count = u32::from_le_bytes(count) as usize;
    let Some((lengths, tail)) = tail.split_at_checked(count.saturating_mul(8)) else {
        return units;
    };
    let Some((kind_bytes, tail)) = tail.split_at_checked(count) else {
        return units;
    };
    let mut kinds = Vec::with_capacity(count);
    for &tag in kind_bytes {
        let kind = match tag {
            0 => HostKind::TsScript,
            1 => HostKind::TsModule,
            _ => return Vec::new(),
        };
        kinds.push(kind);
    }
    let Some((&raw_count, tail)) = tail.split_first_chunk::<4>() else {
        return units;
    };
    let raw_count = u32::from_le_bytes(raw_count) as usize;
    let Some((raw_table, mut rest)) = tail.split_at_checked(raw_count.saturating_mul(36)) else {
        return units;
    };
    let mut raw_hashes: Vec<Option<[u8; 32]>> = vec![None; count];
    for entry in raw_table.as_chunks::<36>().0 {
        let index = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize;
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&entry[4..]);
        if let Some(slot) = raw_hashes.get_mut(index)
            && slot.is_none()
        {
            *slot = Some(hash);
        } else {
            return Vec::new();
        }
    }
    units.reserve_exact(count);
    for (i, &[a, b, c, d, e, f, g, h]) in lengths.as_chunks::<8>().0.iter().enumerate() {
        let source_len = u32::from_le_bytes([a, b, c, d]) as usize;
        let len = u32::from_le_bytes([e, f, g, h]) as usize;
        let Some((bytes, next)) = rest.split_at_checked(len) else {
            break;
        };
        units.push(HostUnit {
            source_len,
            kind: kinds[i],
            raw_hash: raw_hashes[i],
            bytes,
        });
        rest = next;
    }
    units
}

/// The port with no `--port` and no `PORT`.
const PORT: u16 = 3000;

/// The port of a run with no `--port`; `env` is the env var `PORT`. ASCII white space at its ends
/// does not count (cmd.exe keeps the space of `set PORT=8080 && ep9 run app.mjs`; node takes it
/// too). A value that is not a whole number from 0 to 65535 counts as not set, so a `PORT` for
/// another program stops no run.
fn default_port(env: Option<&OsStr>) -> u16 {
    env.and_then(OsStr::to_str)
        .map(str::trim_ascii)
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(PORT)
}

/// Prints the T1 diagnostic report to stderr at exit (`--tier-report`), matching `main.rs` and
/// keeping `ep9_tier::report()` as the last line. Uses fallible writes so a disconnected stderr
/// pipe cannot panic in the shutdown hook and override the program's exit status.
fn print_tier_report() {
    use std::io::Write as _;

    let mut err = std::io::stderr().lock();
    for line in [ep9_tier::steps_line(), ep9_tier::calls_line()]
        .into_iter()
        .flatten()
    {
        if writeln!(err, "ep9: {line}").is_err() {
            return;
        }
    }
    for line in ep9_tier::detail_lines() {
        if writeln!(err, "ep9: {line}").is_err() {
            return;
        }
    }
    let _ = writeln!(err, "ep9: {}", ep9_tier::report());
}

/// `ep9 run <argv>`. A program that ran ends the process ([`cli::run_opts`]).
pub fn main(argv: &[String]) -> ExitCode {
    start(None, argv)
}

/// A process with node's command line: `program` is the name that its parent gave it.
pub fn main_as_node(program: &str, argv: &[String]) -> ExitCode {
    start(Some(program), argv)
}

fn start(node: Option<&str>, argv: &[String]) -> ExitCode {
    if let Some(image) = crate::snapshot::image() {
        ep9_rt::set_snapshot(image);
    }
    let mut front = Front {
        program: "ep9 run",
        exec: ExecOptions::default(),
        default_port: Some(default_port(std::env::var_os("PORT").as_deref())),
        units: Some(crate::units::open_folder),
        addons: cfg!(feature = "napi"),
        extra_usage: args::TIER_USAGE,
        after_run: None,
    };
    let mut tier = Tier::default();
    let mut code_cache = code_cache::Flag::default();
    let own = |a: &str, it: &mut std::slice::Iter<'_, String>| {
        args::parse_tier_flag(a, it, &mut tier).or_else(|| code_cache.take(a))
    };
    let parsed = match node {
        Some(program) => match cli::parse_node(&front, program, argv, own) {
            Ok(opts) => Ok(Some(opts)),
            Err(status) => return status,
        },
        None => cli::parse_run(&front, argv, own),
    };
    let mut opts = match parsed {
        Ok(Some(o)) => o,
        Ok(None) => {
            print!("{}{}", cli::usage_text(&front), code_cache::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(msg) => {
            eprintln!("{}: {msg}\n{}", front.program, cli::usage_text(&front));
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let tier = match args::whole_tier(tier) {
        Ok(tier) => tier,
        Err(msg) => {
            eprintln!("{}: {msg}\n{}", front.program, cli::usage_text(&front));
            return ExitCode::from(EXIT_USAGE);
        }
    };
    // The process permit (doc 13 L-P), once, before the first isolate: T1 only with a T1 flag.
    if let Err(msg) = ep9_tier::set_permit(ep9_tier::Permit::of(tier.flags)) {
        eprintln!("{}: {msg}", front.program);
        return ExitCode::from(EXIT_USAGE);
    }
    opts.exec = match ep9_tier::exec_options_for(tier.preset(), tier.flags, opts.dispatch) {
        Ok(exec) => crate::needed_feedback(exec, tier, opts.facts_out.is_some()),
        Err(msg) => {
            eprintln!("{}: {msg}", front.program);
            return ExitCode::from(EXIT_USAGE);
        }
    };
    crate::run::set_exec(opts.exec); // the unit opener asks for the preset
    if tier.report {
        front.after_run = Some(print_tier_report);
    }
    ep9_rt::load::set_host_units(host_units());
    if opts.facts_out.is_some() {
        // A unit of the cache can be of a run with other flags: the facts are of the unit of the text.
        code_cache = code_cache::Flag::Off;
    }
    code_cache::set_up(code_cache, true);
    cli::run_opts(&front, opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LibKind {
        Ts,
        Mts,
    }

    fn find_host_libs(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, String, LibKind)>) {
        for entry in std::fs::read_dir(dir).expect("a source folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                find_host_libs(&path, out);
            } else if dir.ends_with("lib") {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.ends_with(".d.ts") || name.ends_with(".d.mts") {
                    continue;
                }
                let kind = match path.extension().and_then(|e| e.to_str()) {
                    Some("js" | "mjs") => {
                        panic!(
                            "unexpected JS lib file under ep9_rt/src: {}",
                            path.display()
                        )
                    }
                    Some("ts") => LibKind::Ts,
                    Some("mts") => LibKind::Mts,
                    _ => continue,
                };
                let text = std::fs::read_to_string(&path).expect("UTF-8");
                out.push((path, text, kind));
            }
        }
    }

    fn compile_host_lib(text: &str, kind: LibKind) -> ep9_bytecode::VerifiedUnit {
        match kind {
            LibKind::Mts => ep9_frontend::compile_typescript(
                text,
                ep9_frontend::Goal::Module,
                ep9_bytecode::TsFlags::DEFAULT,
                Default::default(),
            ),
            LibKind::Ts => ep9_frontend::compile_typescript_script_with_completion(
                text,
                ep9_frontend::Strictness::Strict,
                ep9_bytecode::TsFlags::DEFAULT,
            ),
        }
        .expect("compiles")
    }

    fn compile_plain_js(text: &str, is_module: bool) -> ep9_bytecode::VerifiedUnit {
        if is_module {
            ep9_frontend::compile(text, ep9_frontend::SourceOpts::module(), Default::default())
        } else {
            ep9_frontend::compile_script_with_completion(text, ep9_frontend::Strictness::Strict)
        }
        .expect("compiles")
    }

    /// Each TS file of the runtime has its unit in the binary (and zero `.js`/`.mjs` lib files
    /// remain), and the unit with its text is the one that a compile of the text gives, so
    /// `ep9 run` runs the same code as `ep9rt`.
    #[test]
    fn the_units_of_the_runtime_equal_a_compile() {
        let mut libs = Vec::new();
        let rt = concat!(env!("CARGO_MANIFEST_DIR"), "/../ep9_rt/src");
        find_host_libs(rt.as_ref(), &mut libs);
        libs.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            libs.len(),
            9,
            "expected the 9 TS/MTS runtime files, got {}",
            libs.len()
        );
        assert!(libs.iter().any(|(_, _, k)| *k == LibKind::Ts));
        assert!(libs.iter().any(|(_, _, k)| *k == LibKind::Mts));
        let units = host_units();
        assert_eq!(units.len(), libs.len());
        let raw_count = units.iter().filter(|u| u.raw_hash.is_some()).count();
        let size: usize = units.iter().map(|u| 9 + u.bytes.len()).sum();
        assert_eq!(
            4 + size + 4 + raw_count * 36,
            HOST_UNITS.len(),
            "no byte is left over"
        );
        for (path, text, kind) in &libs {
            let host_kind = match kind {
                LibKind::Ts => HostKind::TsScript,
                LibKind::Mts => HostKind::TsModule,
            };
            let want_code = match kind {
                LibKind::Ts => ep9_bytecode::CodeKind::Script,
                LibKind::Mts => ep9_bytecode::CodeKind::Module,
            };
            let want = compile_host_lib(text, *kind);
            let same = units.iter().any(|u| {
                if u.source_len != text.len() || u.kind != host_kind {
                    return false;
                }
                let mut unit = ep9_bytecode::decode_unit(u.bytes).expect("decodes");
                assert!(unit.header.typescript.is_some(), "{}", path.display());
                assert_eq!(unit.header.code_kind, want_code, "{}", path.display());
                match u.raw_hash {
                    Some(raw) => {
                        if raw != ep9_rt::load::host_ts_digest(text.as_bytes(), u.bytes) {
                            return false;
                        }
                        assert!(unit.source.is_some(), "{}", path.display());
                    }
                    None => {
                        assert!(unit.source.is_none(), "{}", path.display());
                        unit.source = Some(text.as_str().into());
                    }
                }
                ep9_bytecode::verify(unit).is_ok_and(|v| v == want)
            });
            assert!(same, "{}", path.display());
        }
    }

    /// Verifies that `blanked` equals `raw` with only type characters replaced by whitespace of
    /// identical UTF-8 length and with all line terminators preserved at identical byte offsets.
    fn assert_blanked_types_only(raw: &str, blanked: &str, label: &str) {
        assert_eq!(raw.len(), blanked.len(), "{label}: length changed");
        let is_line = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
        let is_blank_ws = |c: char| c.is_whitespace() || c == '\u{FEFF}';
        let (mut ri, mut bi) = (
            raw.char_indices().peekable(),
            blanked.char_indices().peekable(),
        );
        while let (Some(&(ro, rc)), Some(&(bo, bc))) = (ri.peek(), bi.peek()) {
            assert_eq!(ro, bo, "{label}: byte offset drift at {ro} vs {bo}");
            if rc == bc {
                ri.next();
                bi.next();
                continue;
            }
            assert!(
                !is_line(rc) && !is_line(bc),
                "{label}: line terminator changed at {ro}"
            );
            // Advance across one raw char (a 4-byte char blanks to 2 chars: space + U+FEFF).
            let r_end = ro + rc.len_utf8();
            ri.next();
            let mut b_pos = bo;
            while b_pos < r_end {
                let (_, c) = bi.next().expect("blanked covers raw char");
                assert!(
                    is_blank_ws(c) && !is_line(c),
                    "{label}: non-whitespace replacement {c:?} at {b_pos}"
                );
                b_pos += c.len_utf8();
            }
            assert_eq!(b_pos, r_end, "{label}: char byte-length mismatch at {ro}");
        }
        assert!(ri.next().is_none() && bi.next().is_none(), "{label}");
    }

    /// Proof of 0 bytes and 0 time (STD-RUST §8):
    /// 1. Every `lib/*.ts` and `lib/*.mts` file compiled as TypeScript produces the exact same
    ///    bytecode, position tables, strings, scopes, constants, handlers, feedback slots and
    ///    module records as compiling the same text with every type blanked by spaces as JS.
    /// 2. The 3 start lines (`boot.ts`, `entry.mts`, `entry_serve.mts`) produce the exact same
    ///    bytecode (and strings, scopes, constants, handlers, feedback slots, module records,
    ///    function shapes and position entry counts) as the old `.js`/`.mjs` start files.
    #[test]
    fn ts_lib_units_equal_blanked_js_and_old_start_lines() {
        let mut libs = Vec::new();
        let rt = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../ep9_rt/src"));
        find_host_libs(rt, &mut libs);
        libs.sort_by(|a, b| a.0.cmp(&b.0));

        assert_eq!(
            libs.len(),
            9,
            "expected all 9 TS/MTS runtime lib files (3 start + 6 lazy files of generators)"
        );

        for (path, text, kind) in &libs {
            let label = path.display().to_string();
            let mut typed = compile_host_lib(text, *kind).into_inner();
            assert_eq!(
                typed.header.typescript.take(),
                Some(ep9_bytecode::TsFlags::DEFAULT),
                "{label}"
            );
            let blanked = typed.source.as_deref().expect("stripped source").to_owned();
            assert_blanked_types_only(text, &blanked, &label);
            let plain = compile_plain_js(&blanked, *kind == LibKind::Mts).into_inner();
            assert_eq!(plain.header.typescript, None, "{label}");
            assert_eq!(typed.functions.len(), plain.functions.len(), "{label}");
            for (i, (tf, pf)) in typed.functions.iter().zip(&plain.functions).enumerate() {
                assert_eq!(tf.bytecode, pf.bytecode, "{label} fn {i} bytecode");
                assert_eq!(
                    ep9_bytecode::encode_positions(&tf.positions),
                    ep9_bytecode::encode_positions(&pf.positions),
                    "{label} fn {i} position table"
                );
            }
            assert_eq!(typed, plain, "{label}: whole unit must equal blanked JS");
        }

        // Compare the 3 start lines directly against the old JS/MJS units, including the full
        // encoded position tables (accounting for the exact byte-width shifts of the inserted
        // type annotations on `boot.ts` and `entry_serve.mts`).
        type OffsetMap = fn(u32, bool) -> u32;
        // `boot.ts` inserts `: string` (8 B) at offset 12 and `: Promise<object>` (17 B) at
        // offset 13, shifting every body offset (>= 13) by +25 bytes.
        let boot_map: OffsetMap = |off, _is_stmt| if off < 12 { off } else { off + 25 };
        // `entry.mts` is byte-for-byte identical to `entry.mjs`.
        let entry_map: OffsetMap = |off, _is_stmt| off;
        // `entry_serve.mts` inserts `(` (+1) at 37, ` as Ep9Global)` (+14, cum +15) at 47, and
        // ` as typeof EP9_RT_KEY` (+21, cum +36) at 68. The ExpressionStatement at 37 keeps 37
        // (starts at `(`), while expression offset 37 (`globalThis`) moves to 38.
        let serve_map: OffsetMap = |off, is_stmt| {
            if off < 37 {
                off
            } else if off == 37 {
                if is_stmt { 37 } else { 38 }
            } else if off < 47 {
                off + 1
            } else if off < 68 {
                off + 15
            } else {
                off + 36
            }
        };
        let old_start_lines: [(&str, LibKind, &str, bool, OffsetMap); 3] = [
            (
                "module/lib/boot.ts",
                LibKind::Ts,
                "(function (s) { return import(s); })\n",
                false,
                boot_map,
            ),
            (
                "module/lib/entry.mts",
                LibKind::Mts,
                "import \"[ep9rt entry]\";\n",
                true,
                entry_map,
            ),
            (
                "module/lib/entry_serve.mts",
                LibKind::Mts,
                "import * as ns from \"[ep9rt entry]\"; globalThis[Symbol.for(\"ep9.rt\")].serveMain(ns);\n",
                true,
                serve_map,
            ),
        ];
        for (rel, ts_kind, old_src, old_is_module, map_offset) in old_start_lines {
            let text = std::fs::read_to_string(rt.join(rel)).expect(rel);
            let typed = compile_host_lib(&text, ts_kind).into_inner();
            let old = compile_plain_js(old_src, old_is_module).into_inner();
            assert_eq!(typed.header.code_kind, old.header.code_kind, "{rel}");
            assert_eq!(typed.header.strict, old.header.strict, "{rel}");
            assert_eq!(typed.strings, old.strings, "{rel}");
            assert_eq!(typed.scopes, old.scopes, "{rel}");
            assert_eq!(typed.module_records, old.module_records, "{rel}");
            assert_eq!(typed.functions.len(), old.functions.len(), "{rel}");
            for (i, (tf, of)) in typed.functions.iter().zip(&old.functions).enumerate() {
                assert_eq!(tf.kind, of.kind, "{rel} fn {i}");
                assert_eq!(tf.flags, of.flags, "{rel} fn {i}");
                assert_eq!(tf.name, of.name, "{rel} fn {i}");
                assert_eq!(tf.parent, of.parent, "{rel} fn {i}");
                assert_eq!(tf.outer_scope, of.outer_scope, "{rel} fn {i}");
                assert_eq!(tf.parameter_count, of.parameter_count, "{rel} fn {i}");
                assert_eq!(tf.length, of.length, "{rel} fn {i}");
                assert_eq!(tf.register_count, of.register_count, "{rel} fn {i}");
                assert_eq!(tf.bytecode, of.bytecode, "{rel} fn {i} bytecode");
                assert_eq!(tf.constants, of.constants, "{rel} fn {i} constants");
                assert_eq!(
                    tf.feedback_slots, of.feedback_slots,
                    "{rel} fn {i} feedback"
                );
                assert_eq!(tf.handlers, of.handlers, "{rel} fn {i} handlers");
                assert_eq!(
                    tf.mapped_parameters, of.mapped_parameters,
                    "{rel} fn {i} mapped_parameters"
                );
                let expected_positions: Vec<ep9_bytecode::PositionEntry> = of
                    .positions
                    .iter()
                    .map(|p| ep9_bytecode::PositionEntry {
                        bytecode_offset: p.bytecode_offset,
                        source_offset: map_offset(p.source_offset, p.is_statement),
                        is_statement: p.is_statement,
                    })
                    .collect();
                assert_eq!(
                    ep9_bytecode::encode_positions(&tf.positions),
                    ep9_bytecode::encode_positions(&expected_positions),
                    "{rel} fn {i} encoded positions\n  actual:   {:?}\n  expected: {:?}",
                    tf.positions,
                    expected_positions
                );
            }
        }
    }

    #[test]
    fn the_default_port() {
        assert_eq!(default_port(None), 3000);
        for bad in [
            "", " ", "x", "8080x", "80 80", "65536", "+1", "-1", "1.5", "0x50",
        ] {
            assert_eq!(default_port(Some(OsStr::new(bad))), 3000, "{bad:?}");
        }
        for (v, want) in [
            ("0", 0),
            ("8080", 8080),
            ("65535", 65535),
            ("8080 ", 8080),
            (" 0\r\n", 0),
        ] {
            assert_eq!(default_port(Some(OsStr::new(v))), want, "{v:?}");
        }
    }
}
