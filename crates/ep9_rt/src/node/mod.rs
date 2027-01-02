//! The `node:*` modules of stage 3 (RT-NODE-A; lane L5 design section 8) and the lazy globals
//! `process` and `console`.
//!
//! ```text
//!  require("node:x") / import "node:x" / a first read of globalThis.process or .console
//!    get(name) ─► K.mods[name] ? ─► the exports
//!               ─► else make the body now (Rust host functions; 4 lazy strict-TS async generators) ─► K.mods
//!  import "node:x" ─► the facade module (mod.rs `builtin_facade_source`): default = the
//!                     exports, one named export per name of [`exports`] (copies, not live: HH-3)
//! ```
//!
//! | Module | Form | Made |
//! |---|---|---|
//! | `node:process` (and the global `process`) | Rust (`process.rs`, `process/`, `line.rs`: what the command line changes, `signals.rs`, `sys.rs`: a port of parts of node's, MIT) on `node:events` | first use |
//! | `node:buffer` (and the global `Buffer`) | Rust (`buffer/`, a port of node's, MIT) | first use |
//! | `node:assert`, `node:assert/strict` | Rust (`assert/`, a port of node's, MIT) on `errors/`, `inspect.rs`, and `crate::flow` | first use |
//! | `node:stream`, `node:stream/consumers` | Rust (`stream.rs`, `stream/`: ports of node's, MIT) + lazy strict-TS `lib/stream_iter.ts`, `lib/stream_operators.ts` (R2) | first use; `lib/stream_operators.ts` at the first operator of a Readable that gives a stream |
//! | `node:readline`, `node:readline/promises` | Rust (`readline.rs`, `readline/`: a port of node's, MIT) | first use |
//! | `node:crypto`, the globals `crypto`, `Crypto`, `CryptoKey`, `SubtleCrypto` | Rust (`crypto.rs`, `crypto/`, a port of node's, MIT) on the crate `ep9_crypto` (aws-lc) | first use |
//! | `node:child_process` | Rust (`child.rs`, `child/`: `ep9_platform::child`, threads that wait, a handle of the loop; a port of node's, MIT) | first use |
//! | `node:cluster` | Rust (`cluster/`, on `child_process.fork` and `net/`: a port of node's, MIT) | first use; a worker of a cluster loads it at its start |
//! | `node:string_decoder` | Rust (`string_decoder.rs`, a port of node's, MIT) | first use |
//! | `node:async_hooks` | Rust (`async_hooks.rs` and its parts, a port of node's, MIT) | first use |
//! | `node:diagnostics_channel` | Rust (`diagnostics_channel.rs`, a port of node's, MIT) | first use |
//! | `node:constants`, `node:punycode` | Rust (`constants.rs`, `punycode.rs`: ports of node's, MIT) | first use |
//! | `node:perf_hooks`, `node:v8` | Rust (`perf_hooks.rs`, `perf_hooks/`, `v8.rs`, `v8/`: ports of node's, MIT), cached as `K.mods["ep9:perf_hooks" \| "ep9:v8"]` | first use |
//! | (the globals `AbortController`, `AbortSignal`) | Rust host classes (`abort.rs`: a port of node's, MIT), cached as `K.mods["ep9:abort_controller"]` | first use |
//! | `node:worker_threads` (and the globals `MessageChannel`, `MessagePort`, `BroadcastChannel`) | Rust (`worker_threads.rs`, `worker_threads/`, `worker.rs`, `worker/`, `errors/serdes.rs`, `process/worker.rs`: ports of node's, MIT) on `crate::port`, cached as `K.mods["ep9:worker_io" \| "ep9:worker" \| "ep9:worker_stdio" \| "ep9:worker_threads" \| "node:worker_threads"]` | first use |
//! | `node:events` | Rust (`events/`: a port of node's `lib/events.js`, MIT: `THIRD-PARTY-LICENSE`) | first use |
//! | (the globals `EventTarget`, `Event`, `CustomEvent`, `MessageEvent`) | Rust host classes (`event_target.rs`, `event_target/`, a port of node's, MIT; `message_event.rs`, a port of undici's, MIT), cached as `K.mods["ep9:event_target" \| "ep9:message_event"]` | first use |
//! | `node:path`, `node:path/posix`, `node:path/win32` | Rust (`path.rs`, `path_win32.rs`): `node:path` has the win32 rules on Windows, the posix rules elsewhere | first use |
//! | `node:os` | Rust (`os.rs`, `sys.rs`: a port of node's `lib/os.js`, MIT) | first use |
//! | `node:tty` (and `process.stdin`, `process.stdout`, `process.stderr`) | Rust (`tty.rs`, `stdio.rs`, `util/colors.rs`: ports of parts of node's, MIT), cached as `K.mods["ep9:stdio" \| "ep9:colors"]` | first use |
//! | (the errors of node with a code, its argument checks, `AbortError`, the errors of system calls) | Rust (`errors/`, `uv.rs`: ports of node's, MIT); internal records `K.mods["ep9:errors" \| "ep9:uv"]` | the first error of each code; the first use of a record |
//! | `node:util`, `node:util/types`, `node:sys` | Rust (`util.rs`, `util/`: `HostTable`; `inspect.rs`: `util.inspect`, cached as `K.mods["ep9:inspect"]`; `assert/compare.rs`: `isDeepStrictEqual`, cached as `K.mods["ep9:comparisons"]`): ports of node's, MIT | first use |
//! | `node:fs`, `node:fs/promises` | Rust (`fs.rs`, `fs/`: ports of parts of node's, MIT) + lazy strict-TS `lib/fs_lines.ts`, `lib/fs_watch.ts`, `lib/fs_glob.ts` (R2); `fs.watch` on `crate::watch` | first use; `lib/fs_lines.ts` at first `readLines` iteration, `lib/fs_watch.ts` at the first `promises.watch`, `lib/fs_glob.ts` at the first `promises.glob` |
//! | `node:module` | Rust (`module/`, `../module/`: ports of node's, MIT; `source_map.rs`: the class `SourceMap`, a port of V8's) | first use |
//! | (`error.stack`, `Error.captureStackTrace`, `Error.prepareStackTrace`, `Error.stackTraceLimit`) | Rust (`stack.rs`, on the frames of the VM), one per realm | the bootstrap; the class `CallSite` at its first object |
//! | (`util.parseEnv`, `process.loadEnvFile`) | Rust (`dotenv.rs`: a port of node's parser, MIT) | with their modules |
//! | `node:console` (and the global `console`) | Rust (`console.rs`, `inspect.rs`; `console_class.rs`: the class `Console`, a port of node's, MIT) | first use; the class at its first read |
//! | `node:timers` | the timer globals (`globals.rs`): Rust (`timers.rs`: the functions, the classes `Timeout` and `Immediate`; a port of node's, MIT) | the bootstrap: the 6 functions exist then; the classes at the first timer (`timers.promises`: an object at its first read, its functions at the first read of one) |
//! | `node:vm` | Rust (`vm/`: the API and node's checks, a port of node's, MIT: `THIRD-PARTY-LICENSE`; realms, their global objects on `Cx::guard_global`, compile, run) | first use |
//! | (the globals `DOMException`, `structuredClone`) | `crate::clone` (Rust, including `clone/domexception.rs`, a port of node's, MIT), cached as `K.mods["ep9:domexception"]` | first use |
//! | `node:url` | the WHATWG part (research 38 phase U4b): functions and classes of the record `K.mods["ep9:url"]` (`web/url.rs`; the bootstrap makes the globals `URL` and `URLSearchParams`), and `web/url/node_url.rs`; the older half (`url.parse`, `url.format`, `url.resolve`, `Url`, `fileURLToPathBuffer`): Rust (`url_legacy.rs`, a port of node's, MIT) | first use |
//! | `node:querystring` | Rust (`querystring.rs`, a port of node's, MIT) | first use |
//! | `node:timers/promises`, `node:stream/promises` | Rust (`timers_promises.rs`, `stream/pipeline.rs`: `HostTable`, F1 answers, F2 `crate::flow`) + lazy strict-TS `lib/timers_interval.ts` (`setInterval`) & `lib/stream_from.ts` (`fromReadable`) (R2): ports of node's, MIT | first use |
//! | `node:test`, `node:test/reporters` | Rust (`test_runner/`: a port of node's `lib/internal/test_runner/`, MIT) + lazy strict-TS `lib/test_reporters.ts` (the loops of 4 reporters, R2); `ep9 run --test` is `test_runner/runner.rs` | first use |
//! | `node:net` | Rust (`net/`: a port of node's `lib/net.js` and its internal files, MIT, on the sockets of `crate::net`) | first use |
//! | `node:dgram` | Rust (`dgram/`: a port of node's `lib/dgram.js` and `src/udp_wrap.cc`, MIT, on the sockets of `crate::net::udp`) | first use |
//! | `node:dns`, `node:dns/promises` | Rust (`dns.rs`, on the threads of `pool.rs`, and `dns/`, on the channels of `crate::net::dns`: a port of node's, MIT) | first use |
//! | `node:zlib` | Rust (`zlib/`: a port of node's `lib/zlib.js` and `src/node_zlib.cc`, MIT, on the codecs of `ep9_zlib` and the threads of `pool.rs`) | first use |
//! | `node:http`, `node:_http_common`, `node:_http_incoming`, `node:_http_outgoing`, `node:_http_server`, `node:_http_client`, `node:_http_agent` | Rust (`http/`: a port of node's, MIT, on the parser of `ep9_http::node`): the server, the client and its agent, the messages, the parser, the constants | first use |
//! | `node:tls`, `node:_tls_common`, `node:_tls_wrap` | Rust (`tls/`, on `ep9_tls`): the whole module, but no pre-shared keys, no renegotiation and no TLS below 1.2 | first use |
//! | `node:https` | Rust (`http/https/`): the whole module | first use |
//! | `node:http2` | only the names (`net_names.rs`): a program that imports it starts; a call throws an error that names the function | first use |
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
pub(crate) mod addon;
mod assert;
pub(crate) mod async_hooks;
pub(crate) mod buffer;
pub(crate) mod child;
mod cluster;
mod console;
mod console_class;
pub(crate) mod console_state;
mod constants;
pub(crate) mod crypto;
pub(crate) mod dgram;
pub(crate) mod diagnostics_channel;
pub(crate) mod dns;
pub(crate) mod dotenv;
pub(crate) mod errors;
pub(crate) mod event_target;
mod events;
pub(crate) mod fs;
pub(crate) mod http;
pub(crate) mod inspect;
mod lazy_global;
pub(crate) mod line;
mod message_event;
pub(crate) mod module;
pub(crate) mod net;
mod net_names;
mod os;
pub(crate) mod path;
mod path_win32;
pub(crate) mod perf_hooks;
mod pool;
pub(crate) mod process;
mod punycode;
mod querystring;
mod readline;
pub(crate) mod signals;
pub(crate) mod source_map;
mod stack;
pub(crate) mod stdio;
mod stream;
mod string_decoder;
mod sys;
pub(crate) mod test_runner;
pub(crate) mod timers;
mod timers_promises;
pub(crate) mod tls;
mod tty;
mod url_legacy;
mod util;
mod uv;
pub(crate) mod v8;
pub(crate) mod vm;
pub(crate) mod worker;
pub(crate) mod worker_threads;
pub(crate) mod zlib;

/// The children that run beside the program (`Shared::children`).
pub(crate) use child::Children;
/// The errors that node makes in its JS part, and those of a binding (`errors/`).
pub(crate) use errors::{arg_type_error, coded_error, received, string_arg, throw_code};
/// `performance.now()` of `web/performance.rs` (the clock of the Event time stamps).
pub(crate) use event_target::host_now;
/// The 3 names of a lazy global (`clone/mod.rs`).
pub(crate) use event_target::lazy_names;
/// The lazy-global steps of the EventTarget globals, for the fetch globals of `web/fetch/`.
pub(crate) use event_target::{global_value, set_lazy};
/// The open files (`Shared::files`).
#[cfg(target_os = "linux")]
pub(crate) use fs::Trees;
pub(crate) use fs::{Dirs, Files, SharedNumbers, last_calls, watched, watcher_of};
/// The define of a lazy global as a data property (also for `crate::clone`).
pub(crate) use lazy_global::settle;

pub(crate) use module::run_patched_main;
/// `path.posix.resolve` and `path.win32.resolve` for `web/url/node_url.rs`.
pub(crate) use path::resolve_one as path_resolve;
pub use test_runner::TestOptions;
/// The older half of `node:url`, for the object that `web/url.rs` makes.
pub(crate) use url_legacy::older_url;

use std::rc::Rc;
use std::sync::LazyLock;

use ep9_frontend::Strictness;
use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local, PropertyDescriptor};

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
    "matchesGlob",
    "sep",
    "delimiter",
    "posix",
    "win32",
];

/// The named exports of `node:buffer` (the own keys that `buffer/class.rs` sets).
const BUFFER: &[&str] = &[
    "Buffer",
    "SlowBuffer",
    "transcode",
    "isUtf8",
    "isAscii",
    "kMaxLength",
    "kStringMaxLength",
    "btoa",
    "atob",
    "constants",
    "INSPECT_MAX_BYTES",
];

/// The named exports of `node:assert` and `node:assert/strict` (own keys of the function).
const ASSERT: &[&str] = &[
    "AssertionError",
    "CallTracker",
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
    "duplexPair",
    "addAbortSignal",
    "finished",
    "pipeline",
    "promises",
    "destroy",
    "compose",
    "setDefaultHighWaterMark",
    "getDefaultHighWaterMark",
    "Stream",
    "_isArrayBufferView",
    "_isUint8Array",
    "_uint8ArrayToBuffer",
];

/// The named exports of `node:child_process` (own keys that `child/api.rs` sets).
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

/// The named exports of `node:crypto` (own keys that `crypto.rs` sets).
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

/// The named exports of `node:process` (the own keys that `process.rs` sets).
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

const CONSOLE: &[&str] = &[
    "Console",
    "assert",
    "clear",
    "context",
    "count",
    "countReset",
    "createTask",
    "debug",
    "dir",
    "dirxml",
    "error",
    "group",
    "groupCollapsed",
    "groupEnd",
    "info",
    "log",
    "profile",
    "profileEnd",
    "table",
    "time",
    "timeEnd",
    "timeLog",
    "timeStamp",
    "trace",
    "warn",
];

const VM: &[&str] = &[
    "Script",
    "createContext",
    "createScript",
    "runInContext",
    "runInNewContext",
    "runInThisContext",
    "isContext",
    "compileFunction",
    "measureMemory",
    "constants",
];

/// The named exports of `node:util` (and `node:sys`): the keys that `util.rs` defines.
const UTIL: &[&str] = &[
    "_errnoException",
    "_exceptionWithHostPort",
    "_extend",
    "aborted",
    "callbackify",
    "convertProcessSignalToExitCode",
    "debounce",
    "diff",
    "getCallSites",
    "getSystemErrorMap",
    "getSystemErrorMessage",
    "getSystemErrorName",
    "MIMEParams",
    "MIMEType",
    "parseArgs",
    "setTraceSigInt",
    "throttle",
    "transferableAbortController",
    "transferableAbortSignal",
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
        "node:_stream_readable" => &["ReadableState", "from", "fromWeb", "toWeb", "wrap"],
        "node:_stream_writable" => &["WritableState", "fromWeb", "toWeb"],
        "node:_stream_duplex" => &["fromWeb", "toWeb", "from"],
        "node:_stream_transform" | "node:_stream_passthrough" => &[],
        "node:stream/consumers" => &["arrayBuffer", "blob", "buffer", "bytes", "text", "json"],
        "node:readline" => readline::NAMES,
        "node:readline/promises" => readline::PROMISES_NAMES,
        "node:crypto" => CRYPTO,
        "node:child_process" => CHILD_PROCESS,
        "node:cluster" => cluster::names(),
        "node:string_decoder" => &["StringDecoder"],
        "node:async_hooks" => async_hooks::EXPORTS,
        "node:constants" => &constants::NAMES,
        "node:diagnostics_channel" => diagnostics_channel::EXPORTS,
        "node:punycode" => punycode::EXPORTS,
        "node:perf_hooks" => &perf_hooks::NAMES,
        "node:v8" => v8::NAMES,
        "node:path" | "node:path/posix" | "node:path/win32" => PATH,
        "node:events" => EVENTS,
        "node:os" => OS,
        "node:tty" => TTY,
        "node:fs" => &FS,
        "node:fs/promises" => &FS_PROMISES,
        "node:module" => MODULE,
        "node:test" => test_runner::NAMES,
        "node:test/reporters" => test_runner::REPORTERS,
        "node:timers" => TIMERS,
        "node:console" => CONSOLE,
        "node:vm" => VM,
        "node:util" | "node:sys" => UTIL,
        "node:util/types" => UTIL_TYPES,
        "node:url" => crate::web::NODE_URL,
        "node:querystring" => QUERYSTRING,
        "node:net" => net::NAMES,
        id if http::names(id).is_some() => return http::names(id),
        "node:dgram" => dgram::NAMES,
        "node:tls" | "node:_tls_common" | "node:_tls_wrap" => return tls::names(name),
        "node:dns" => dns::NAMES,
        "node:dns/promises" => dns::PROMISES_NAMES,
        "node:timers/promises" => &["setTimeout", "setImmediate", "setInterval", "scheduler"],
        "node:stream/promises" => &["finished", "pipeline"],
        "node:worker_threads" => worker_threads::EXPORTS,
        "node:zlib" => zlib::NAMES,
        _ => return net_names::names(name),
    })
}

pub(crate) fn shared(cx: &mut Cx<'_>) -> JsResult<Rc<Shared>> {
    match state::current() {
        Some(s) => Ok(s),
        None => Err(cx.throw_error(ErrorKind::Error, "ep9_rt: no runtime on this thread")),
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

/// Runs an embedded TypeScript file: a strict script whose completion value is a function. The
/// file name of its frames is `name`. Cache lookup and cache-miss compilation both use TypeScript
/// so syntax valid in both languages (e.g. `Array<number>(1)`) never diverges between `ep9` and
/// `ep9rt`.
pub(crate) fn run_lib_ts<'s>(cx: &mut Cx<'s>, name: &str, source: &str) -> JsResult<Local<'s>> {
    if let Some(unit) = load::host_unit(source, load::HostKind::TsScript) {
        // The build compiled this text (every file of a build gives a function).
        return cx.run_script(unit, name);
    }
    load::count(Compile::Host);
    let unit = ep9_frontend::compile_typescript_script_with_completion(
        source,
        Strictness::Strict,
        ep9_bytecode::TsFlags::DEFAULT,
    );
    let unit = match unit {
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
        "node:events" => events::make(cx, k)?,
        // Not module ids: the internal records of the EventTarget globals.
        perf_hooks::RECORD => perf_hooks::make_record(cx, k)?,
        event_target::ERRORS | event_target::EVENT_TARGET | event_target::MESSAGE_EVENT => {
            event_target::make(cx, k, name)?
        }
        "node:process" => process::make(cx, k)?,
        "node:buffer" => buffer::make(cx, k)?,
        "node:assert" | "node:assert/strict" => assert::make(cx, k, name)?,
        "node:stream" | "node:stream/consumers" => stream::make(cx, k, name)?,
        "node:readline" | "node:readline/promises" => readline::make(cx, k, name)?,
        "node:crypto" => crypto::make(cx, k)?,
        "node:child_process" => child::make(cx, k)?,
        "node:cluster" => cluster::make(cx, k)?,
        "node:string_decoder" => string_decoder::make(cx, k)?,
        "node:async_hooks" => async_hooks::make(cx, k)?,
        "node:constants" => constants::make(cx)?,
        "node:diagnostics_channel" => diagnostics_channel::make(cx)?,
        "node:punycode" => punycode::make(cx, k)?,
        "node:perf_hooks" => perf_hooks::make(cx, k)?,
        "node:v8" => v8::make(cx, k)?,
        v8::RECORD => v8::make_record(cx, k)?,
        // Not a module id: the classes AbortController and AbortSignal.
        abort::RECORD => abort::make(cx, k)?,
        "node:path" | "node:path/posix" | "node:path/win32" => {
            // The 3 ids are made together, so each keeps its own object (as in node) whatever
            // user code writes to the properties `posix` and `win32`.
            let (posix, win) = path::make(cx, k)?;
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
        // Not module ids: the standard streams, the colors, and the errors of system calls.
        stdio::RECORD => stdio::make(cx, k)?,
        stdio::COLORS => stdio::make_colors(cx, k)?,
        uv::RECORD => errors::make_system(cx)?.into(),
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
        "node:querystring" => querystring::make(cx, k)?,
        "node:net" => net::make(cx, k)?,
        id if http::names(id).is_some() => http::make(cx, k, id)?,
        "node:dgram" => dgram::make(cx, k)?,
        "node:dns" | "node:dns/promises" => dns::make(cx, k, name)?,
        "node:test" => test_runner::make(cx, k)?,
        "node:test/reporters" => test_runner::make_reporters(cx, k)?,
        "node:timers/promises" => timers_promises::timers_promises(cx, k)?,
        // Not a module id: the object `timers.promises` before its code is needed.
        timers_promises::TIMERS_PROMISES => timers_promises::make_promises(cx, k)?,
        "node:_stream_readable"
        | "node:_stream_writable"
        | "node:_stream_duplex"
        | "node:_stream_transform"
        | "node:_stream_passthrough" => {
            let class = match name {
                "node:_stream_readable" => "Readable",
                "node:_stream_writable" => "Writable",
                "node:_stream_duplex" => "Duplex",
                "node:_stream_transform" => "Transform",
                _ => "PassThrough",
            };
            let stream = get(cx, k, "node:stream")?;
            cx.get_v(stream, class)?
        }
        "node:stream/promises" => {
            let stream = get(cx, k, "node:stream")?;
            cx.get_v(stream, "promises")?
        }
        "node:worker_threads" => worker_threads::make(cx, k)?,
        "node:zlib" => zlib::make(cx, k)?,
        "node:tls" | "node:_tls_common" | "node:_tls_wrap" => tls::make(cx, k, name)?,
        // Not a module id: the classes of the message ports.
        worker_threads::RECORD => worker_threads::make_io(cx, k)?,
        // Not module ids: the class Worker, and the form of an uncaught error of a worker.
        worker::RECORD => worker::make(cx, k)?,
        worker::stdio::RECORD => worker::stdio::make(cx, k)?,
        worker::ERRORS => errors::make_serdes(cx, k)?.into(),
        // Not a module id: the record of the fetch classes (R40 W2-1), made at the first read
        // of one of their lazy globals.
        crate::web::FETCH_RECORD => crate::web::make_fetch(cx)?,
        // Not a module id: the record of `Ep9.serve` (R40 W4-4), made at the first read of `Ep9`.
        crate::serve::RECORD => crate::serve::make(cx)?,
        // Not a module id: the DOMException class of `crate::clone` (its globals and errors).
        crate::clone::DOMEXCEPTION => crate::clone::domexception::make(cx)?.into(),
        _ => {
            if let Some(names) = net_names::names(name) {
                let v = net_names::make(cx, k, name, names)?;
                keep::mods_set(cx, k, name, v)?;
                return Ok(v);
            }
            let msg = format!(
                "ep9_rt has no body for the built-in module {name} yet (it has node:process, node:assert, node:assert/strict, node:buffer, node:child_process, node:crypto, node:events, node:path, node:path/posix, node:path/win32, node:os, node:fs, node:fs/promises, node:module, node:util, node:util/types, node:sys, node:timers, node:console, node:vm, node:url, node:stream, node:stream/consumers, node:readline, node:string_decoder, node:perf_hooks, node:v8, node:querystring, node:timers/promises, node:stream/promises, node:worker_threads, node:tty, node:net, node:dgram, node:dns, node:dns/promises, node:async_hooks, node:constants, node:diagnostics_channel, node:punycode, node:zlib, node:readline/promises, node:_http_common, node:_http_incoming, node:_http_outgoing, node:_http_server, node:_http_client, node:_http_agent, node:http, node:test, node:test/reporters, node:https, node:tls, node:_tls_common, node:_tls_wrap, node:cluster; of node:http2 only the names)"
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
    let promises = cx.new_builtin_closure(timers_promises::timers_get_promises, "get", 0, k);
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
    stack::install(cx, None)?;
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
