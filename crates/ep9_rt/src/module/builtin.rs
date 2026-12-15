//! The built-in module ids (rule R1 of lane L5 design 7.2). Stage 1 knows the ids only: a
//! load of one fails with "not built yet". The bodies come in stage 3.

/// The ids that also work with no `node:` prefix (node's `module.builtinModules`; G: the node
/// 24 list, read from node's documentation, not from a local file).
pub(crate) const BARE: &[&str] = &[
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

/// The ids that need the `node:` prefix (G: node 24).
pub(crate) const PREFIXED: &[&str] = &["sea", "sqlite", "test", "test/reporters"];

/// What a specifier names in the built-in table.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Builtin {
    /// A built-in module, by its canonical name `node:<id>`.
    Known(String),
    /// A `node:` specifier that names no built-in module (`ERR_UNKNOWN_BUILTIN_MODULE`).
    Unknown,
    /// Not a built-in id: a path or a package name.
    No,
}

/// Rule R1: a `node:` id, or a bare name of the table.
pub(crate) fn lookup(specifier: &str) -> Builtin {
    match specifier.strip_prefix("node:") {
        Some(id) if BARE.contains(&id) || PREFIXED.contains(&id) => {
            Builtin::Known(specifier.to_string())
        }
        Some(_) => Builtin::Unknown,
        None if BARE.contains(&specifier) => Builtin::Known(format!("node:{specifier}")),
        None => Builtin::No,
    }
}
