//! The `node:*` modules of stage 3 (RT-NODE-A; lane L5 design section 8) and the lazy globals
//! `process` and `console`.
//!
//! ```text
//!  require("node:x") / import "node:x" / a first read of globalThis.process or .console
//!    get(name) ─► K.mods[name] ? ─► the exports
//!               ─► else make the body now (Rust host functions; 2 embedded JS files) ─► K.mods
//!  import "node:x" ─► the facade module (mod.rs `builtin_facade_source`): default = the
//!                     exports, one named export per name of [`exports`] (copies, not live: HH-3)
//! ```
//!
//! | Module | Form | Made |
//! |---|---|---|
//! | `node:process` (and the global `process`) | Rust host functions (`process.rs`) + `lib/process.js` on `node:events` | first use |
//! | `node:buffer` (and the global `Buffer`) | `buffer/` (Rust: the encodings, the pool, the hot functions) + `lib/buffer.js` (a port of node's, MIT) | first use |
//! | `node:assert`, `node:assert/strict` | `lib/assert.js` (a port of node's, MIT) on `lib/comparisons.js`; `assert.rs` reads the source line of a failed `assert.ok` | first use |
//! | `node:stream`, `node:stream/consumers`, `node:readline` | `lib/stream.js`, `lib/readline.js` (ports of parts of node's, MIT; `stream.rs`) | first use |
//! | `node:crypto` and the global `crypto` | Rust (`crypto.rs`, `crypto/`: hash functions, random values) + `lib/crypto.js` (a port of parts of node's, MIT) | first use |
//! | `node:child_process` | Rust (`child.rs`, `child/`: `ep9_platform::child`, threads that wait, a handle of the loop) + `lib/child_process.js` (a port of node's, MIT) | first use |
//! | `node:string_decoder` | `lib/string_decoder.js` (a port of node's, MIT) | first use |
//! | `node:perf_hooks`, `node:v8` | Rust (`perf_hooks.rs`): `performance`, `startupSnapshot.isBuildingSnapshot` | first use |
//! | (the globals `AbortController`, `AbortSignal`) | `abort.rs` + `lib/abort_controller.js` (a port of node's, MIT), cached as `K.mods["ep9:abort_controller"]` | first use |
//! | `node:worker_threads` (and the globals `MessageChannel`, `MessagePort`, `BroadcastChannel`) | `worker_threads.rs` on `crate::port` + `lib/worker_io.js`, `lib/worker_threads.js` (ports of node's, MIT), cached as `K.mods["ep9:worker_io"]`; `worker.rs` + `lib/worker.js`, `lib/error_serdes.js` (ports of node's, MIT), `lib/worker_process.js`: the class Worker, its threads and `process` in one | first use |
//! | `node:events` | embedded JS (`lib/events.js`, a port of node's `lib/events.js`, MIT: `THIRD-PARTY-LICENSE`) | first use |
//! | (the globals `EventTarget`, `Event`, `CustomEvent`, `MessageEvent`) | `event_target.rs` + `lib/errors.js`, `lib/event_target.js` (ports of node's, MIT) and `lib/message_event.js` (a port of undici's, MIT), cached as `K.mods["ep9:errors" \| "ep9:event_target" \| "ep9:message_event"]` | first use |
//! | `node:path`, `node:path/posix`, `node:path/win32` | Rust (`path.rs`, `path_win32.rs`): `node:path` has the win32 rules on Windows, the posix rules elsewhere | first use |
//! | `node:os` | `lib/os.js` (a port of node's, MIT) on the host functions of `sys.rs`, `os.rs` | first use |
//! | `node:tty` (and `process.stdin`, `process.stdout`, `process.stderr`) | `lib/tty.js`, `lib/colors.js` (ports of parts of node's, MIT) on `stdio.rs`, cached as `K.mods["ep9:stdio" \| "ep9:colors"]` | first use |
//! | (the errors of system calls; what few programs use of `process`) | `uv.rs` + `lib/uv.js`, `lib/process_more.js` (ports of parts of node's, MIT), cached as `K.mods["ep9:uv" \| "ep9:process_more"]` | first use |
//! | `node:util`, `node:util/types`, `node:sys` | Rust (`util.rs`: `util.types`, `format`; `inspect.rs`: `util.inspect`) + `lib/util.js`, `lib/inspect.js` (the options tables, cached as `K.mods["ep9:inspect"]`) and `lib/comparisons.js` (`isDeepStrictEqual`, cached as `K.mods["ep9:comparisons"]`): ports of node's, MIT | first use |
//! | `node:fs`, `node:fs/promises` | Rust (`fs.rs`, `fs/`: the file operations, and the usual calls of the sync functions) + `lib/fs*.js` (ports of parts of node's, MIT) | first use; each JS file at the first call that needs it |
//! | `node:module` | embedded JS (`lib/module*.js`, `lib/source_map.js`, ports of node's; MIT) on Rust (`module.rs`, `../module/`) | first use |
//! | (`Error.captureStackTrace`, `Error.prepareStackTrace`, `Error.stackTraceLimit`: the V8 stack API shim, map M4 W16 S1) | `stack.rs` + `lib/stack.js` (node's default prepare, MIT), one per realm | the bootstrap (the 3 properties); `lib/stack.js` at the first call |
//! | (`util.parseEnv`, `process.loadEnvFile`) | Rust (`dotenv.rs`: a port of node's parser, MIT) | with their modules |
//! | `node:console` (and the global `console`) | Rust (`console.rs`, `inspect.rs`) | first use |
//! | `node:timers` | the timer globals (`globals.rs`): Rust (`timers.rs`: the functions, the classes `Timeout` and `Immediate`; a port of node's, MIT) | the bootstrap: the 6 functions exist then; the classes at the first timer (`timers.promises`: an object at its first read, its functions at the first read of one) |
//! | `node:vm` | Rust (`vm.rs`: realms, compile, run) + `lib/vm.js` (the API, node's checks, the sandbox sync; the checks are a port of node's, MIT: `THIRD-PARTY-LICENSE`) | first use |
//! | (the globals `DOMException`, `structuredClone`) | `crate::clone` (Rust) + `lib/domexception.js` (a port of node's, MIT), cached as `K.mods["ep9:domexception"]` | first use |
//! | `node:url` | the WHATWG part (research 38 phase U4b): functions and classes of the record `K.mods["ep9:url"]` (`web/url.rs`, `web/lib/url.js`, which the bootstrap runs for the globals `URL` and `URLSearchParams`); the older half (`url.parse`): `more.rs` + `lib/url_legacy.js` (a port of node's, MIT) | first use; `lib/url_legacy.js` at the first call of an older function |
//! | `node:querystring`, `node:timers/promises`, `node:stream/promises` | `more.rs` + `lib/querystring.js`, `lib/timers_promises.js`, `lib/stream_more.js` (also `stream.pipeline` and `Readable.from`): ports of node's, MIT | first use |
//! | `node:http`, `node:https`, `node:http2`, `node:net`, `node:tls`, `node:dns`, `node:zlib` | only the names (`net_names.rs`, `lib/net_names.js`): a program that imports them starts; a call throws an error that names the function | first use |
//!
//! Rule 2 of design section 8 (made at first use) holds for all but `node:timers`, whose object
//! holds the 6 timer functions that the bootstrap makes anyway. Every other id of the built-in
//! table (`module/builtin.rs`) is known but has no body yet: a load of it throws.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod abort;
mod assert;
pub(crate) mod buffer;
pub(crate) mod child;
mod console;
pub(crate) mod console_state;
mod crypto;
mod dotenv;
mod event_target;
mod fs;
mod inspect;
mod lazy_global;
mod module;
mod more;
mod net_names;
mod os;
mod path;
mod path_win32;
mod perf_hooks;
pub(crate) mod process;
pub(crate) mod signals;
mod stack;
pub(crate) mod stdio;
mod stream;
mod sys;
pub(crate) mod timers;
mod util;
mod uv;
pub(crate) mod vm;
pub(crate) mod worker;
pub(crate) mod worker_threads;

/// The children that run beside the program (`Shared::children`).
pub(crate) use child::Children;
/// `performance.now()` of `web/performance.rs` (the clock of the Event time stamps).
pub(crate) use event_target::host_now;
/// The 3 names of a lazy global (`clone/mod.rs`).
pub(crate) use event_target::lazy_names;
/// The lazy-global steps of the EventTarget globals, for the fetch globals of `web/fetch/`.
pub(crate) use event_target::{global_value, set_lazy};
/// The open files (`Shared::files`).
pub(crate) use fs::{Dirs, Files, SharedNumbers, last_calls};
/// The define of a lazy global as a data property (also for `crate::clone`).
pub(crate) use lazy_global::settle;
/// The older half of `node:url`, for the object that `web/url.rs` makes.
pub(crate) use more::older_url;
/// The builtins of `path.posix.resolve` and `path.win32.resolve` for `web/lib/url.js` (its
/// `n.resolvePosix`, `n.resolveWin32`: node's pathToFileURL resolves the path first).
pub(crate) use path::resolve as path_resolve;
/// `performance.eventLoopUtilization` of `web/performance.rs`.
pub(crate) use perf_hooks::event_loop_utilization;
/// The builtin of `util.inspect` for `web/lib/url.js` (its `n.inspect`: node's URL code calls its
/// own `inspect`, not one that a caller passes).
pub(crate) use util::util_inspect;

use std::rc::Rc;
use std::sync::LazyLock;

use ep9_frontend::Strictness;
use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local, PropertyDescriptor, Throw};

use crate::keep;
use crate::load::{self, Compile};
use crate::state::{self, Shared};

/// The exports of `node:path` (and `node:path/posix`, `node:path/win32`).
const PATH: &[&str] = &[
    "resolve",
    "normalize",
    "isAbsolute",
    "join",
    "relative",
    "toNamespacedPath",
    "dirname",
    "basename",
    "extname",
    "format",
    "parse",
    "sep",
    "delimiter",
    "posix",
    "win32",
];

/// The named exports of `node:buffer` (the own keys that `lib/buffer.js` sets).
const BUFFER: &[&str] = &[
    "Buffer",
    "kMaxLength",
    "kStringMaxLength",
    "constants",
    "INSPECT_MAX_BYTES",
];

/// The named exports of `node:assert` and `node:assert/strict` (own keys of the function).
const ASSERT: &[&str] = &[
    "AssertionError",
    "ok",
    "fail",
    "equal",
    "notEqual",
    "deepEqual",
    "notDeepEqual",
    "deepStrictEqual",
    "notDeepStrictEqual",
    "strictEqual",
    "notStrictEqual",
    "partialDeepStrictEqual",
    "match",
    "doesNotMatch",
    "throws",
    "rejects",
    "doesNotThrow",
    "doesNotReject",
    "ifError",
    "strict",
    "Assert",
];

/// The named exports of `node:stream` (own keys of the function `Stream`).
const STREAM: &[&str] = &[
    "isDestroyed",
    "isDisturbed",
    "isErrored",
    "isReadable",
    "isWritable",
    "Readable",
    "Writable",
    "Duplex",
    "Transform",
    "PassThrough",
    "addAbortSignal",
    "finished",
    "pipeline",
    "promises",
    "destroy",
    "setDefaultHighWaterMark",
    "getDefaultHighWaterMark",
    "Stream",
    "_isArrayBufferView",
    "_isUint8Array",
    "_uint8ArrayToBuffer",
];

/// The named exports of `node:child_process` (own keys that `lib/child_process.js` sets).
const CHILD_PROCESS: &[&str] = &[
    "_forkChild",
    "ChildProcess",
    "exec",
    "execFile",
    "execFileSync",
    "execSync",
    "fork",
    "spawn",
    "spawnSync",
];

/// The named exports of `node:crypto` (own keys that `lib/crypto.js` sets).
const CRYPTO: &[&str] = &[
    "argon2",
    "argon2Sync",
    "checkPrime",
    "checkPrimeSync",
    "createCipheriv",
    "createDecipheriv",
    "createDiffieHellman",
    "createDiffieHellmanGroup",
    "createECDH",
    "createHash",
    "createHmac",
    "createMac",
    "createPrivateKey",
    "createPublicKey",
    "createSecretKey",
    "createSign",
    "createVerify",
    "diffieHellman",
    "generatePrime",
    "generatePrimeSync",
    "getCiphers",
    "getCipherInfo",
    "getCurves",
    "getDiffieHellman",
    "getHashes",
    "getMacs",
    "hkdf",
    "hkdfSync",
    "parsePKCS12",
    "pbkdf2",
    "pbkdf2Sync",
    "generateKeyPair",
    "generateKeyPairSync",
    "generateKey",
    "generateKeySync",
    "privateDecrypt",
    "privateEncrypt",
    "publicDecrypt",
    "publicEncrypt",
    "randomBytes",
    "randomFill",
    "randomFillSync",
    "randomInt",
    "randomUUID",
    "randomUUIDv7",
    "scrypt",
    "scryptSync",
    "sign",
    "setEngine",
    "timingSafeEqual",
    "getFips",
    "setFips",
    "verify",
    "hash",
    "encapsulate",
    "decapsulate",
    "Certificate",
    "Cipheriv",
    "Decipheriv",
    "DiffieHellman",
    "DiffieHellmanGroup",
    "ECDH",
    "Hash",
    "Hmac",
    "KeyObject",
    "Sign",
    "Verify",
    "X509Certificate",
    "secureHeapUsed",
    "constants",
    "webcrypto",
    "subtle",
    "getRandomValues",
];

/// The named exports of `node:process` (the own keys that `lib/process.js` sets).
const PROCESS: &[&str] = &[
    "title",
    "version",
    "versions",
    "arch",
    "platform",
    "release",
    "argv",
    "execArgv",
    "execPath",
    "argv0",
    "pid",
    "env",
    "exitCode",
    "cwd",
    "nextTick",
    "loadEnvFile",
    "hrtime",
    "uptime",
    "stdout",
    "stdin",
    "stderr",
    "emitWarning",
    "exit",
    "abort",
    "allowedNodeEnvironmentFlags",
    "availableMemory",
    "binding",
    "chdir",
    "config",
    "constrainedMemory",
    "cpuUsage",
    "debugPort",
    "dlopen",
    "domain",
    "execve",
    "features",
    "finalization",
    "getActiveResourcesInfo",
    "getBuiltinModule",
    "hasUncaughtExceptionCaptureCallback",
    "kill",
    "memoryUsage",
    "openStdin",
    "ppid",
    "reallyExit",
    "ref",
    "report",
    "resourceUsage",
    "setSourceMapsEnabled",
    "setUncaughtExceptionCaptureCallback",
    "sourceMapsEnabled",
    "threadCpuUsage",
    "umask",
    "unref",
    #[cfg(unix)]
    "getegid",
    #[cfg(unix)]
    "geteuid",
    #[cfg(unix)]
    "getgid",
    #[cfg(unix)]
    "getgroups",
    #[cfg(unix)]
    "getuid",
    #[cfg(unix)]
    "initgroups",
    #[cfg(unix)]
    "setegid",
    #[cfg(unix)]
    "seteuid",
    #[cfg(unix)]
    "setgid",
    #[cfg(unix)]
    "setgroups",
    #[cfg(unix)]
    "setuid",
];

const TTY: &[&str] = &["isatty", "ReadStream", "WriteStream"];

/// The named exports of `node:events` (own keys of `EventEmitter`).
const EVENTS: &[&str] = &[
    "EventEmitter",
    "once",
    "on",
    "addAbortListener",
    "getMaxListeners",
    "setMaxListeners",
    "errorMonitor",
    "getEventListeners",
    "listenerCount",
    "defaultMaxListeners",
    "captureRejections",
    "usingDomains",
];

const OS: &[&str] = &[
    "EOL",
    "platform",
    "arch",
    "type",
    "homedir",
    "tmpdir",
    "cpus",
    "endianness",
    "availableParallelism",
    "constants",
    "devNull",
    "freemem",
    "getPriority",
    "hostname",
    "loadavg",
    "machine",
    "networkInterfaces",
    "release",
    "setPriority",
    "totalmem",
    "uptime",
    "userInfo",
    "version",
];

/// The named exports of `node:fs`, in one text: a table of pointers costs time at each start of the program.
static FS: LazyLock<Box<[&str]>> = LazyLock::new(|| {
    "\
    Dir Dirent FileReadStream FileWriteStream ReadStream Stats Utf8Stream WriteStream \
    _toUnixTimestamp access accessSync appendFile appendFileSync chmod chmodSync chown chownSync \
    close closeSync constants copyFile copyFileSync cp cpSync createReadStream createWriteStream \
    exists existsSync fchmod fchmodSync fchown fchownSync fdatasync fdatasyncSync fstat fstatSync \
    fsync fsyncSync ftruncate ftruncateSync futimes futimesSync glob globSync lchmod lchmodSync \
    lchown lchownSync link linkSync lstat lstatSync lutimes lutimesSync mkdir mkdirSync mkdtemp \
    mkdtempDisposableSync mkdtempSync open openAsBlob openSync opendir opendirSync promises read \
    readFile readFileSync readSync readdir readdirSync readlink readlinkSync readv readvSync \
    realpath realpathSync rename renameSync rm rmSync rmdir rmdirSync stat statSync statfs \
    statfsSync symlink symlinkSync truncate truncateSync unlink unlinkSync unwatchFile utimes \
    utimesSync watch watchFile write writeFile writeFileSync writeSync writev writevSync"
        .split(' ')
        .collect::<Box<[&str]>>()
});

/// The named exports of `node:fs/promises`.
static FS_PROMISES: LazyLock<Box<[&str]>> = LazyLock::new(|| {
    "\
    access appendFile chmod chown constants copyFile cp glob lchmod lchown link lstat lutimes \
    mkdir mkdtemp mkdtempDisposable open opendir readFile readdir readlink realpath rename rm \
    rmdir stat statfs symlink truncate unlink utimes watch writeFile"
        .split(' ')
        .collect::<Box<[&str]>>()
});

const MODULE: &[&str] = &[
    "Module",
    "SourceMap",
    "_cache",
    "_debug",
    "_extensions",
    "_findPath",
    "_initPaths",
    "_load",
    "_nodeModulePaths",
    "_pathCache",
    "_preloadModules",
    "_resolveFilename",
    "_resolveLookupPaths",
    "builtinModules",
    "constants",
    "createRequire",
    "enableCompileCache",
    "findPackageJSON",
    "findSourceMap",
    "flushCompileCache",
    "getCompileCacheDir",
    "getSourceMapsSupport",
    "globalPaths",
    "isBuiltin",
    "register",
    "registerHooks",
    "runMain",
    "setSourceMapsSupport",
    "stripTypeScriptTypes",
    "syncBuiltinESMExports",
];

const TIMERS: &[&str] = &[
    "setTimeout",
    "clearTimeout",
    "setImmediate",
    "clearImmediate",
    "setInterval",
    "clearInterval",
    "promises",
];

const CONSOLE: &[&str] = &["log", "info", "debug", "error", "warn", "dir", "assert"];

const VM: &[&str] = &[
    "Script",
    "createContext",
    "createScript",
    "runInContext",
    "runInNewContext",
    "runInThisContext",
    "isContext",
    "compileFunction",
    "constants",
];

/// The named exports of `node:util` (and `node:sys`): the keys that `lib/util.js` returns.
const UTIL: &[&str] = &[
    "_extend",
    "callbackify",
    "debug",
    "debuglog",
    "deprecate",
    "format",
    "styleText",
    "formatWithOptions",
    "inherits",
    "inspect",
    "isArray",
    "isDeepStrictEqual",
    "markPromiseAsHandled",
    "parseEnv",
    "promisify",
    "stripVTControlCharacters",
    "toUSVString",
    "TextDecoder",
    "TextEncoder",
    "types",
];

/// The named exports of `node:querystring`.
const QUERYSTRING: &[&str] = &[
    "unescapeBuffer",
    "unescape",
    "escape",
    "stringify",
    "encode",
    "parse",
    "decode",
];

/// The named exports of `node:util/types` (`util.rs` TYPES).
const UTIL_TYPES: &[&str] = &[
    "isArgumentsObject",
    "isArrayBuffer",
    "isAsyncFunction",
    "isBigIntObject",
    "isBooleanObject",
    "isDate",
    "isExternal",
    "isGeneratorFunction",
    "isGeneratorObject",
    "isMap",
    "isMapIterator",
    "isModuleNamespaceObject",
    "isNativeError",
    "isNumberObject",
    "isPromise",
    "isProxy",
    "isRegExp",
    "isSet",
    "isSetIterator",
    "isSharedArrayBuffer",
    "isStringObject",
    "isSymbolObject",
    "isWeakMap",
    "isWeakSet",
    "isAnyArrayBuffer",
    "isBoxedPrimitive",
    "isArrayBufferView",
    "isDataView",
    "isTypedArray",
    "isUint8Array",
    "isUint8ClampedArray",
    "isUint16Array",
    "isUint32Array",
    "isInt8Array",
    "isInt16Array",
    "isInt32Array",
    "isFloat16Array",
    "isFloat32Array",
    "isFloat64Array",
    "isBigInt64Array",
    "isBigUint64Array",
    "isKeyObject",
    "isCryptoKey",
];

/// The named exports of the built-in module `name` (a canonical `node:` id), or `None` if
/// stage 3 has no body for it. The facade of `import` exports each, beside `default`.
pub(crate) fn exports(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "node:process" => PROCESS,
        "node:buffer" => BUFFER,
        "node:assert" | "node:assert/strict" => ASSERT,
        "node:stream" => STREAM,
        "node:stream/consumers" => &["text"],
        "node:readline" => &["clearLine", "clearScreenDown", "cursorTo", "moveCursor"],
        "node:crypto" => CRYPTO,
        "node:child_process" => CHILD_PROCESS,
        "node:string_decoder" => &["StringDecoder"],
        "node:perf_hooks" => &["performance"],
        "node:v8" => &["startupSnapshot"],
        "node:path" | "node:path/posix" | "node:path/win32" => PATH,
        "node:events" => EVENTS,
        "node:os" => OS,
        "node:tty" => TTY,
        "node:fs" => &FS,
        "node:fs/promises" => &FS_PROMISES,
        "node:module" => MODULE,
        "node:timers" => TIMERS,
        "node:console" => CONSOLE,
        "node:vm" => VM,
        "node:util" | "node:sys" => UTIL,
        "node:util/types" => UTIL_TYPES,
        "node:url" => crate::web::NODE_URL,
        "node:querystring" => QUERYSTRING,
        "node:timers/promises" => &["setTimeout", "setImmediate", "setInterval", "scheduler"],
        "node:stream/promises" => &["finished", "pipeline"],
        "node:worker_threads" => worker_threads::EXPORTS,
        _ => return net_names::names(name),
    })
}

pub(crate) fn shared(cx: &mut Cx<'_>) -> JsResult<Rc<Shared>> {
    match state::current() {
        Some(s) => Ok(s),
        None => Err(cx.throw_error(ErrorKind::Error, "ep9_rt: no runtime on this thread")),
    }
}

/// Throws an error of `kind` with `message` and a `code` property (node's form). The property is
/// defined and not assigned, as in node: a setter for `code` on `Error.prototype` does not run.
pub(crate) fn throw_code(cx: &mut Cx<'_>, kind: ErrorKind, message: &str, code: &str) -> Throw {
    let t = cx.throw_error(kind, message);
    let e = match cx.catch_exception(t) {
        Ok(e) => e,
        // A termination: it cannot be caught; it goes on.
        Err(t) => return t,
    };
    if let Some(o) = e.as_object()
        && let Ok(c) = cx.new_string(code)
    {
        let _ = cx.create_data_property_or_throw(o, "code", c);
    }
    cx.throw(e)
}

/// Throws an error that node makes in its JS part (`makeNodeErrorWithCode`): [`throw_code`] with
/// the code also in the head of the stack and in `toString`, `TypeError [ERR_X]: message`.
/// (An error of a node binding has the plain head: [`throw_code`].)
pub(crate) fn coded_error(
    cx: &mut Cx<'_>,
    kind: ErrorKind,
    message: &str,
    code: &'static str,
) -> Throw {
    let t = throw_code(cx, kind, message, code);
    let e = match cx.catch_exception(t) {
        Ok(e) => e,
        Err(t) => return t,
    };
    match show_code(cx, e, code) {
        Ok(()) => cx.throw(e),
        Err(t) => t,
    }
}

fn show_code<'s>(cx: &mut Cx<'s>, e: Local<'s>, code: &str) -> JsResult<()> {
    let Some(o) = e.as_object() else {
        return Ok(());
    };
    let code = cx.new_string(code)?;
    let f = cx.new_builtin_closure(coded_text, "toString", 0, code);
    let hidden = PropertyDescriptor::data(f.into(), true, false, true);
    cx.define_property_or_throw(o, "toString", hidden)?;
    let stack = cx.get(o, "stack")?;
    if let Some(stack) = stack.as_string() {
        let stack = cx.to_rust_string(stack)?;
        if let Some((name, rest)) = stack.split_once(": ") {
            let code = cx.to_rust_string(code)?;
            let text = cx.new_string(&format!("{name} [{code}]: {rest}"))?;
            cx.set(o, "stack", text, false)?;
        }
    }
    Ok(())
}

/// The `toString` of an error of [`coded_error`]; the closure data is the code.
fn coded_text<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = [String::new(), String::new(), String::new()];
    let code = cx.closure_data(args.callee());
    let (name, message) = (cx.get_v(this, "name")?, cx.get_v(this, "message")?);
    for (part, v) in parts.iter_mut().zip([name, code, message]) {
        *part = cx.to_rust_string(v)?;
    }
    let [name, code, message] = parts;
    Ok(cx
        .new_string(&format!("{name} [{code}]: {message}"))?
        .into())
}

/// The name of the constructor of an object, or of a function (empty if there is none).
fn name_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> String {
    let name = match cx.get_v(v, "name") {
        Ok(name) => name.as_string(),
        Err(t) => {
            let _ = cx.catch_exception(t);
            None
        }
    };
    name.and_then(|s| cx.to_rust_string(s).ok())
        .unwrap_or_default()
}

/// node's text of the type of a value that an argument check refused (`determineSpecificType`).
pub(crate) fn received<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> String {
    if v.is_null() {
        return "null".to_string();
    }
    if v.is_undefined() {
        return "undefined".to_string();
    }
    let ty = cx.type_of(v);
    match ty {
        "string" => {
            let s = v
                .as_string()
                .and_then(|s| cx.to_rust_string(s).ok())
                .unwrap_or_default();
            // (28 UTF-16 units fit)
            let s = match s.encode_utf16().count() > 28 {
                true => {
                    let head = s.encode_utf16().take(25).collect::<Vec<u16>>();
                    format!("{}...", String::from_utf16_lossy(&head))
                }
                false => s,
            };
            match s.contains('\'') {
                // (node: JSON.stringify)
                true => format!("type string ({s:?})"),
                false => format!("type string ('{s}')"),
            }
        }
        "function" => format!("function {}", name_of(cx, v)),
        "object" => {
            let name = match cx.get_v(v, "constructor") {
                Ok(c) if !c.is_undefined_or_null() => name_of(cx, c),
                Ok(_) => String::new(),
                Err(t) => {
                    let _ = cx.catch_exception(t);
                    String::new()
                }
            };
            match name.is_empty() {
                false => format!("an instance of {name}"),
                true => inspect::inspect(cx, v, -1).unwrap_or_else(|_| "an object".into()),
            }
        }
        _ => {
            let s = match (v.as_number(), v.as_symbol()) {
                (Some(n), _) if n == 0.0 && n.is_sign_negative() => "-0".to_string(),
                (_, Some(_)) => inspect::inspect(cx, v, -1).unwrap_or_default(),
                _ => cx.to_rust_string(v).unwrap_or_default(),
            };
            let end = if ty == "bigint" { "n" } else { "" };
            format!("type {ty} ({s}{end})")
        }
    }
}

/// `ERR_INVALID_ARG_TYPE` for the argument `name` that must be a `want`.
pub(crate) fn arg_type_error<'s>(cx: &mut Cx<'s>, name: &str, want: &str, v: Local<'s>) -> Throw {
    let got = received(cx, v);
    // (a class name has a capital)
    let of = match want.starts_with(|c: char| c.is_ascii_uppercase()) {
        true => "an instance of",
        false => "of type",
    };
    let msg = format!("The \"{name}\" argument must be {of} {want}. Received {got}");
    coded_error(cx, ErrorKind::TypeError, &msg, "ERR_INVALID_ARG_TYPE")
}

/// The string argument `name` (node's check: a string, else `ERR_INVALID_ARG_TYPE`).
pub(crate) fn string_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<String> {
    match v.as_string() {
        Some(s) => cx.to_rust_string(s),
        None => Err(arg_type_error(cx, name, "string", v)),
    }
}

/// A new object with one host function per row of `table`; each function's closure data is
/// `data`.
pub(crate) fn object_of<'s>(
    cx: &mut Cx<'s>,
    table: &[(&str, u32, HostFn)],
    data: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for (name, length, f) in table {
        let func = cx.new_builtin_closure(*f, name, *length, data);
        cx.create_data_property_or_throw(o, *name, func)?;
    }
    Ok(o)
}

/// Runs an embedded JS file: a strict script whose completion value is a function. The file
/// name of its frames is `name`.
pub(crate) fn run_lib<'s>(cx: &mut Cx<'s>, name: &str, source: &str) -> JsResult<Local<'s>> {
    if let Some(unit) = load::host_unit(source) {
        // The build compiled this text (every file of a build gives a function).
        return cx.run_script(unit, name);
    }
    load::count(Compile::Host);
    let unit = match ep9_frontend::compile_script_with_completion(source, Strictness::Strict) {
        Ok(u) => u,
        Err(e) => {
            return Err(cx.throw_error(
                ErrorKind::Error,
                &format!("ep9_rt: the embedded file {name} does not compile: {e:?}"),
            ));
        }
    };
    let f = cx.run_script(unit, name)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!(
            "ep9_rt: the embedded file {name} gives no function"
        )));
    }
    Ok(f)
}

/// The exports of the built-in module `name` (a canonical `node:` id): `K.mods[name]`, or made
/// now. An id with no stage 3 body throws.
pub(crate) fn get<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    if let Some(v) = keep::mods_get(cx, k, name)? {
        return Ok(v);
    }
    let v: Local<'s> = match name {
        "node:events" => {
            let f = run_lib(cx, "node:events", include_str!("lib/events.js"))?;
            let n = event_target::events_host(cx, k)?;
            cx.call(f, Local::undefined(), &[n.into()])?
        }
        // Not module ids: the internal records of the EventTarget globals.
        event_target::ERRORS | event_target::EVENT_TARGET | event_target::MESSAGE_EVENT => {
            event_target::make(cx, k, name)?
        }
        "node:process" => process::make(cx, k)?,
        "node:buffer" => buffer::make(cx, k)?,
        "node:assert" | "node:assert/strict" => assert::make(cx, k, name)?,
        "node:stream" | "node:stream/consumers" => stream::make(cx, k, name)?,
        "node:readline" => stream::make_readline(cx, k)?,
        "node:crypto" => crypto::make(cx, k)?,
        "node:child_process" => child::make(cx, k)?,
        "node:string_decoder" => {
            let f = run_lib(cx, name, include_str!("lib/string_decoder.js"))?;
            let table: [(&str, u32, HostFn); 2] = [
                ("errors", 0, event_target::host_errors),
                ("load", 1, host_load),
            ];
            let n = object_of(cx, &table, k.into())?;
            cx.call(f, Local::undefined(), &[n.into()])?
        }
        "node:perf_hooks" => perf_hooks::make(cx, k)?,
        "node:v8" => perf_hooks::make_v8(cx)?,
        // Not a module id: the classes AbortController and AbortSignal.
        abort::RECORD => abort::make(cx, k)?,
        "node:path" | "node:path/posix" | "node:path/win32" => {
            // The 3 ids are made together, so each keeps its own object (as in node) whatever
            // user code writes to the properties `posix` and `win32`.
            let (posix, win) = path::make(cx)?;
            let main = if cfg!(windows) { win } else { posix };
            keep::mods_set(cx, k, "node:path", main.into())?;
            keep::mods_set(cx, k, "node:path/posix", posix.into())?;
            keep::mods_set(cx, k, "node:path/win32", win.into())?;
            match name {
                "node:path/posix" => posix.into(),
                "node:path/win32" => win.into(),
                _ => main.into(),
            }
        }
        "node:os" => os::make(cx, k)?,
        "node:tty" => {
            let streams = get(cx, k, stdio::RECORD)?;
            cx.get_v(streams, "tty")?
        }
        // Not module ids: the standard streams, the colors, the errors of system calls, and what few
        // programs use of `process`.
        stdio::RECORD => stdio::make(cx, k)?,
        stdio::COLORS => stdio::make_colors(cx, k)?,
        uv::RECORD => uv::make(cx, k)?,
        process::MORE => process::make_more(cx, k)?,
        "node:fs" | "node:fs/promises" => fs::make(cx, k, name)?,
        "node:module" => module::make(cx, k)?,
        "node:util" => util::make_util(cx, k)?,
        "node:util/types" => util::types_object(cx)?.into(),
        "node:sys" => util::make_sys(cx, k)?,
        inspect::RECORD => util::make_inspect_record(cx)?,
        util::COMPARISONS => util::make_comparisons(cx)?,
        "node:console" => console::make(cx, k)?.into(),
        "node:vm" => vm::make(cx, k)?,
        "node:url" => crate::web::make_node_url(cx, k)?.into(),
        "node:querystring" => more::querystring(cx, k)?,
        "node:timers/promises" => more::timers_promises(cx, k)?,
        // Not a module id: the object `timers.promises` before its code is needed.
        more::TIMERS_PROMISES => more::make_promises(cx, k)?,
        "node:stream/promises" => more::stream_promises(cx, k)?,
        // Not a module id: the exports of node:querystring with the parts that node:url uses.
        more::QUERYSTRING => more::make_querystring(cx, k)?,
        "node:worker_threads" => worker_threads::make(cx, k)?,
        // Not a module id: the classes of the message ports.
        worker_threads::RECORD => worker_threads::make_io(cx, k)?,
        // Not module ids: the class Worker, and the form of an uncaught error of a worker.
        worker::RECORD => worker::make(cx, k)?,
        worker::ERRORS => worker::make_errors(cx, k)?,
        // Not a module id: the record of the fetch classes (R40 W2-1), made at the first read
        // of one of their lazy globals.
        crate::web::FETCH_RECORD => crate::web::make_fetch(cx, k)?,
        // Not a module id: the record of `Ep9.serve` (R40 W4-4), made at the first read of `Ep9`.
        crate::serve::RECORD => crate::serve::make(cx, k)?,
        // Not a module id: the DOMException class of `crate::clone` (its globals and errors).
        crate::clone::DOMEXCEPTION => {
            let f = run_lib(
                cx,
                "node:internal/per_context/domexception",
                include_str!("lib/domexception.js"),
            )?;
            cx.call(f, Local::undefined(), &[])?
        }
        _ => {
            if let Some(names) = net_names::names(name) {
                let v = net_names::make(cx, k, name, names)?;
                keep::mods_set(cx, k, name, v)?;
                return Ok(v);
            }
            let msg = format!(
                "ep9_rt has no body for the built-in module {name} yet (it has node:process, node:assert, node:assert/strict, node:buffer, node:child_process, node:crypto, node:events, node:path, node:path/posix, node:path/win32, node:os, node:fs, node:fs/promises, node:module, node:util, node:util/types, node:sys, node:timers, node:console, node:vm, node:url, node:stream, node:stream/consumers, node:readline, node:string_decoder, node:perf_hooks, node:v8, node:querystring, node:timers/promises, node:stream/promises, node:worker_threads, node:tty; of node:http, node:https, node:http2, node:net, node:tls, node:dns and node:zlib only the names)"
            );
            return Err(throw_code(
                cx,
                ErrorKind::Error,
                &msg,
                "ERR_UNKNOWN_BUILTIN_MODULE",
            ));
        }
    };
    keep::mods_set(cx, k, name, v)?;
    Ok(v)
}

/// node's `globalThis[Symbol.toStringTag]`: `String(globalThis)` is "[object global]". It comes
/// before the lazy globals: [`settle`] takes off the keys behind one, and it sees no symbols.
pub(crate) fn name_global(cx: &mut Cx<'_>) -> JsResult<()> {
    let g = cx.global();
    let tag = inspect::sym_well_known(cx, "toStringTag")?;
    let name = cx.new_string("global")?;
    cx.define_property_or_throw(
        g,
        tag,
        PropertyDescriptor::data(name.into(), false, false, true),
    )
}

/// The bootstrap part of this module: `node:timers` (the 6 timer functions, made by
/// `globals.rs`), the global `global` (a data property, as node's), and the lazy globals
/// `process` (an accessor, as node's) and `console` (an accessor that becomes a data property
/// at its first read; node's is a data property), then the lazy globals `structuredClone` and
/// `DOMException` of `crate::clone`.
pub(crate) fn install<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    timers: Local<'s, JsObject>,
) -> JsResult<()> {
    let promises = cx.new_builtin_closure(more::timers_get_promises, "get", 0, k);
    cx.define_property_or_throw(
        timers,
        "promises",
        PropertyDescriptor {
            value: None,
            get: Some(promises.into()),
            set: None,
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )?;
    keep::mods_set(cx, k, "node:timers", timers.into())?;
    let g = cx.global();
    // The lazy globals EventTarget, Event, CustomEvent and MessageEvent (map M4 W6 piece P2).
    event_target::install(cx, k)?;
    // `global` (R40 W2-2): node's data property (writable, enumerable, configurable) with the
    // global object as its value.
    cx.define_property_or_throw(
        g,
        "global",
        PropertyDescriptor::data(g.into(), true, true, true),
    )?;
    let get_process = cx.new_builtin_closure(global_process, "get process", 0, k);
    let set_process = cx.new_builtin_closure(set_global, "set process", 1, Local::undefined());
    cx.define_property_or_throw(
        g,
        "process",
        PropertyDescriptor {
            value: None,
            get: Some(get_process.into()),
            set: Some(set_process.into()),
            writable: None,
            enumerable: Some(false),
            configurable: Some(true),
        },
    )?;
    buffer::install(cx, k)?;
    crypto::install(cx, k)?;
    // Error.captureStackTrace, Error.prepareStackTrace, Error.stackTraceLimit (map M4 W16 S1).
    stack::install(cx, true)?;
    let get_console = cx.new_builtin_closure(global_console, "get console", 0, k);
    let set_console = cx.new_builtin_closure(set_global, "set console", 1, Local::undefined());
    cx.define_property_or_throw(
        g,
        "console",
        PropertyDescriptor {
            value: None,
            get: Some(get_console.into()),
            set: Some(set_console.into()),
            writable: None,
            enumerable: Some(false),
            configurable: Some(true),
        },
    )?;
    crate::clone::install(cx, k)
}

/// The name of a lazy global from the name of its accessor function (`get process`).
fn accessor_name<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<String> {
    let f = args.callee();
    let n = cx.get(f, "name")?;
    let n = cx.to_rust_string(n)?;
    Ok(n.split(' ').nth(1).unwrap_or_default().to_string())
}

/// `n.load(id)`: the exports of the built-in module `id`, for an embedded JS file.
fn host_load<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let id = string_arg(cx, args.get(0), "id")?;
    get(cx, k, &id)
}

/// `K` from the closure data of a host function.
pub(crate) fn k_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsObject>> {
    keep::of_callee(cx, args)
}

/// The getter of `globalThis.process`.
fn global_process<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    get(cx, k, "node:process")
}

/// The getter of `globalThis.console`: makes the console, then makes the global a data property.
fn global_console<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let c = get(cx, k, "node:console")?;
    settle(
        cx,
        "console",
        PropertyDescriptor::data(c, true, false, true),
    )?;
    Ok(c)
}

/// The setter of a lazy global: the global becomes a data property with the value.
fn set_global<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = accessor_name(cx, &args)?;
    settle(
        cx,
        name.as_str(),
        PropertyDescriptor::data(args.get(0), true, false, true),
    )?;
    Ok(Local::undefined())
}
