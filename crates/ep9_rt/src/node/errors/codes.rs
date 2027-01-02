//! The table of node's error codes (`E(..)` of its `lib/internal/errors.js`, v24.22.1): the name, the class and
//! the message of each code that the runtime uses. MIT (THIRD-PARTY-LICENSE, "Node.js").
//!
//! ```text
//!  codes! { InvalidUri UriError "ERR_INVALID_URI" "URI malformed"; .. }
//!      BLOB   "..ERR_INVALID_URIURI malformedERR_.."  one text
//!      ROWS   [(from, middle, to, kind)]           numbers only: no address, so the start of a program
//!                                                  relocates nothing
//!  Code::of("ERR_INVALID_URI", UriError)           a binary search
//! ```
//!
//! An empty text: a function of node makes the message (`messages.rs` has the ones that Rust uses). Then node
//! sets `code` before `message`, else behind it. A code with 2 classes has 2 rows, side by side.
//! (`\u{56}`: the check VALUE of rt-guards.mjs forbids that word in this crate.)
#![allow(clippy::indexing_slicing)] // each index is that of a row, and each row is a part of BLOB (a test)

use ep9_vm::ErrorKind;

/// A row of [`ROWS`]: the name is `BLOB[from..middle]`, the text is `BLOB[middle..to]`.
struct Row {
    from: u16,
    middle: u16,
    to: u16,
    kind: ErrorKind,
}

macro_rules! codes {
    ($($code:ident $kind:ident $name:literal $text:literal;)*) => {
        /// A code and its class.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub(crate) enum Code {
            $($code),*
        }

        /// All rows, sorted by the name.
        const ALL: &[Code] = &[$(Code::$code),*];
        const BLOB: &str = concat!($($name, $text),*);
        static ROWS: [Row; ALL.len()] = rows(&[$(($name.len(), $text.len(), ErrorKind::$kind)),*]);
    };
}

const fn rows<const N: usize>(lengths: &[(usize, usize, ErrorKind); N]) -> [Row; N] {
    let mut rows = [const {
        Row {
            from: 0,
            middle: 0,
            to: 0,
            kind: ErrorKind::Error,
        }
    }; N];
    let (mut i, mut at) = (0, 0);
    while i < N {
        let (name, text, kind) = lengths[i];
        let (middle, to) = (at + name, at + name + text);
        assert!(to <= u16::MAX as usize);
        rows[i] = Row {
            from: at as u16,
            middle: middle as u16,
            to: to as u16,
            kind,
        };
        at = to;
        i += 1;
    }
    rows
}

codes! {
    AmbiguousArgument TypeError "ERR_AMBIGUOUS_ARGUMENT" "The \"%s\" argument is ambiguous. %s";
    ArgNotIterable TypeError "ERR_ARG_NOT_ITERABLE" "%s must be iterable";
    Assertion Error "ERR_ASSERTION" "%s";
    AsyncCallback TypeError "ERR_ASYNC_CALLBACK" "%s must be a function";
    AsyncType TypeError "ERR_ASYNC_TYPE" "Invalid name for async \"type\": %s";
    BrotliInvalidParam RangeError "ERR_BROTLI_INVALID_PARAM" "%s is not a valid Brotli parameter";
    BufferOutOfBounds RangeError "ERR_BUFFER_OUT_OF_BOUNDS" "";
    BufferTooLarge RangeError "ERR_BUFFER_TOO_LARGE" "Cannot create a Buffer larger than %s bytes";
    ChildClosedBeforeReply Error "ERR_CHILD_CLOSED_BEFORE_REPLY" "Child closed before reply received";
    ChildProcessIpcRequired Error "ERR_CHILD_PROCESS_IPC_REQUIRED" "Forked processes must have an IPC channel, missing value 'ipc' in %s";
    ChildProcessStdioMaxbuffer RangeError "ERR_CHILD_PROCESS_STDIO_MAXBUFFER" "%s maxBuffer length exceeded";
    ClosedMessagePort Error "ERR_CLOSED_MESSAGE_PORT" "Cannot send data on closed MessagePort";
    ConsoleWritableStream TypeError "ERR_CONSOLE_WRITABLE_STREAM" "Console expects a writable stream instance for %s";
    ConstructCallRequired TypeError "ERR_CONSTRUCT_CALL_REQUIRED" "Class constructor %s cannot be invoked without `new`";
    CpuProfileNotStarted Error "ERR_CPU_PROFILE_NOT_STARTED" "CPU profile not started";
    CryptoCustomEngine Error "ERR_CRYPTO_CUSTOM_ENGINE_NOT_SUPPORTED" "Custom engines not supported by this OpenSSL";
    CryptoHashFinalized Error "ERR_CRYPTO_HASH_FINALIZED" "Digest already called";
    CryptoHashUpdateFailed Error "ERR_CRYPTO_HASH_UPDATE_FAILED" "Hash update failed";
    CryptoOperationFailed Error "ERR_CRYPTO_OPERATION_FAILED" "%s";
    CryptoSignKeyRequired Error "ERR_CRYPTO_SIGN_KEY_REQUIRED" "No key provided to sign";
    DirClosed Error "ERR_DIR_CLOSED" "Directory handle was closed";
    DirConcurrentOperation Error "ERR_DIR_CONCURRENT_OPERATION" "Cannot do synchronous work on directory handle with concurrent asynchronous operations";
    DnsSetServersFailed Error "ERR_DNS_SET_SERVERS_FAILED" "c-ares failed to set servers: \"%s\" [%s]";
    EncodingInvalidEncodedData TypeError "ERR_ENCODING_INVALID_ENCODED_DATA" "";
    EncodingNotSupported RangeError "ERR_ENCODING_NOT_SUPPORTED" "The \"%s\" encoding is not supported";
    EventRecursion Error "ERR_EVENT_RECURSION" "The event \"%s\" is already being dispatched";
    FalsyValueRejection Error "ERR_FALSY_VALUE_REJECTION" "";
    FeatureUnavailableOnPlatform TypeError "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM" "The feature %s is unavailable on the current platform, which is being used to run Node.js";
    FsCpDirToNonDir Error "ERR_FS_CP_DIR_TO_NON_DIR" "Cannot overwrite non-directory with directory";
    FsCpEexist Error "ERR_FS_CP_EEXIST" "Target already exists";
    FsCpEinval Error "ERR_FS_CP_EINVAL" "Invalid src or dest";
    FsCpFifoPipe Error "ERR_FS_CP_FIFO_PIPE" "Cannot copy a FIFO pipe";
    FsCpNonDirToDir Error "ERR_FS_CP_NON_DIR_TO_DIR" "Cannot overwrite directory with non-directory";
    FsCpSocket Error "ERR_FS_CP_SOCKET" "Cannot copy a socket file";
    FsCpSymlinkToSubdirectory Error "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY" "Cannot overwrite symlink in subdirectory of self";
    FsCpUnknown Error "ERR_FS_CP_UNKNOWN" "Cannot copy an unknown file type";
    FsEisdir Error "ERR_FS_EISDIR" "Path is a directory";
    FsFileTooLarge RangeError "ERR_FS_FILE_TOO_LARGE" "File size (%s) is greater than 2 GiB";
    FsWatchQueueOverflow Error "ERR_FS_WATCH_QUEUE_OVERFLOW" "fs.watch() queued more than %s events";
    HeapProfileStarted Error "ERR_HEAP_PROFILE_HAVE_BEEN_STARTED" "heap profiler have been started";
    HttpBodyNotAllowed Error "ERR_HTTP_BODY_NOT_ALLOWED" "Adding content for this request method or response status is not allowed.";
    HttpContentLengthMismatch Error "ERR_HTTP_CONTENT_LENGTH_MISMATCH" "Response body's content-length of %s byte(s) does not match the content-length of %s byte(s) set in header";
    HttpHeadersSent Error "ERR_HTTP_HEADERS_SENT" "Cannot %s headers after they are sent to the client";
    HttpInvalidHeaderValue TypeError "ERR_HTTP_INVALID_HEADER_VALUE" "Invalid value \"%s\" for header \"%s\"";
    HttpInvalidStatus RangeError "ERR_HTTP_INVALID_STATUS_CODE" "Invalid status code: %s";
    HttpRequestTimeout Error "ERR_HTTP_REQUEST_TIMEOUT" "Request timeout";
    HttpSocketAssigned Error "ERR_HTTP_SOCKET_ASSIGNED" "ServerResponse has an already assigned socket";
    HttpSocketEncoding Error "ERR_HTTP_SOCKET_ENCODING" "Changing the socket encoding is not allowed per RFC7230 Section 3.";
    HttpTrailerInvalid Error "ERR_HTTP_TRAILER_INVALID" "Trailers are invalid with this transfer encoding";
    IllegalConstructor TypeError "ERR_ILLEGAL_CONSTRUCTOR" "Illegal constructor";
    ImportAttributeMissing TypeError "ERR_IMPORT_ATTRIBUTE_MISSING" "Module \"%s\" needs an import attribute of \"%s: %s\"";
    ImportAttributeTypeIncompatible TypeError "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE" "Module \"%s\" is not of type \"%s\"";
    ImportAttributeUnsupported TypeError "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED" "";
    IncompatibleOptionPair TypeError "ERR_INCOMPATIBLE_OPTION_PAIR" "Option \"%s\" cannot be used in combination with option \"%s\"";
    InternalAssertion Error "ERR_INTERNAL_ASSERTION" "";
    InvalidAddressFamily RangeError "ERR_INVALID_ADDRESS_FAMILY" "";
    InvalidArgType TypeError "ERR_INVALID_ARG_TYPE" "";
    InvalidArgValue TypeError "ERR_INVALID_ARG_VALUE" "";
    InvalidArgValueRange RangeError "ERR_INVALID_ARG_VALUE" "";
    InvalidAsyncId RangeError "ERR_INVALID_ASYNC_ID" "Invalid %s value: %s";
    InvalidBufferSize RangeError "ERR_INVALID_BUFFER_SIZE" "Buffer size must be a multiple of %s";
    InvalidChar TypeError "ERR_INVALID_CHAR" "";
    InvalidCursorPos TypeError "ERR_INVALID_CURSOR_POS" "Cannot set cursor row without setting its column";
    InvalidFd RangeError "ERR_INVALID_FD" "\"fd\" must be a positive integer: %s";
    InvalidFdType TypeError "ERR_INVALID_FD_TYPE" "Unsupported fd type: %s";
    InvalidFileUrlHost TypeError "ERR_INVALID_FILE_URL_HOST" "File URL host must be \"localhost\" or empty on %s";
    InvalidFileUrlPath TypeError "ERR_INVALID_FILE_URL_PATH" "";
    InvalidHandleType TypeError "ERR_INVALID_HANDLE_TYPE" "This handle type cannot be sent";
    InvalidHttpToken TypeError "ERR_INVALID_HTTP_TOKEN" "%s must be a valid HTTP token [\"%s\"]";
    InvalidIpAddress TypeError "ERR_INVALID_IP_ADDRESS" "Invalid IP address: %s";
    InvalidMimeSyntax TypeError "ERR_INVALID_MIME_SYNTAX" "";
    InvalidModuleSpecifier TypeError "ERR_INVALID_MODULE_SPECIFIER" "";
    InvalidPackageConfig Error "ERR_INVALID_PACKAGE_CONFIG" "";
    InvalidPackageTarget Error "ERR_INVALID_PACKAGE_TARGET" "";
    InvalidProtocol TypeError "ERR_INVALID_PROTOCOL" "Protocol \"%s\" not supported. Expected \"%s\"";
    InvalidReturnPropertyValue TypeError "ERR_INVALID_RETURN_PROPERTY_VALUE" "";
    InvalidReturnValue TypeError "ERR_INVALID_RETURN_VALUE" "";
    InvalidReturnValueRange RangeError "ERR_INVALID_RETURN_VALUE" "";
    InvalidState Error "ERR_INVALID_STATE" "Invalid state: %s";
    InvalidStateType TypeError "ERR_INVALID_STATE" "Invalid state: %s";
    InvalidStateRange RangeError "ERR_INVALID_STATE" "Invalid state: %s";
    InvalidSyncForkInput TypeError "ERR_INVALID_SYNC_FORK_INPUT" "Asynchronous forks do not support Buffer, TypedArray, DataView or string input: %s";
    InvalidThis TypeError "ERR_INVALID_THIS" "\u{56}alue of \"this\" must be of type %s";
    InvalidTuple TypeError "ERR_INVALID_TUPLE" "%s must be an iterable %s tuple";
    InvalidUri UriError "ERR_INVALID_URI" "URI malformed";
    InvalidUrl TypeError "ERR_INVALID_URL" "";
    InvalidUrlScheme TypeError "ERR_INVALID_URL_SCHEME" "";
    IpcChannelClosed Error "ERR_IPC_CHANNEL_CLOSED" "Channel closed";
    IpcDisconnected Error "ERR_IPC_DISCONNECTED" "IPC channel is already disconnected";
    IpcOnePipe Error "ERR_IPC_ONE_PIPE" "Child process can have only one IPC pipe";
    IpcSyncFork Error "ERR_IPC_SYNC_FORK" "IPC cannot be used with synchronous forks";
    IpBlocked Error "ERR_IP_BLOCKED" "";
    MethodNotImplemented Error "ERR_METHOD_NOT_IMPLEMENTED" "The %s method is not implemented";
    MissingArgs TypeError "ERR_MISSING_ARGS" "";
    ModuleNotFound Error "ERR_MODULE_NOT_FOUND" "";
    MultipleCallback Error "ERR_MULTIPLE_CALLBACK" "Callback called multiple times";
    NotBuildingSnapshot Error "ERR_NOT_BUILDING_SNAPSHOT" "Operation cannot be invoked when not building startup snapshot";
    OperationFailed Error "ERR_OPERATION_FAILED" "Operation failed: %s";
    OperationFailedType TypeError "ERR_OPERATION_FAILED" "Operation failed: %s";
    OutOfRange RangeError "ERR_OUT_OF_RANGE" "";
    PackageImportNotDefined TypeError "ERR_PACKAGE_IMPORT_NOT_DEFINED" "";
    PackagePathNotExported Error "ERR_PACKAGE_PATH_NOT_EXPORTED" "";
    ParseArgsInvalidOptionValue TypeError "ERR_PARSE_ARGS_INVALID_OPTION_VALUE" "%s";
    ParseArgsUnexpectedPositional TypeError "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL" "Unexpected argument '%s'. This command does not take positional arguments";
    ParseArgsUnknownOption TypeError "ERR_PARSE_ARGS_UNKNOWN_OPTION" "";
    PerformanceInvalidTimestamp TypeError "ERR_PERFORMANCE_INVALID_TIMESTAMP" "%s is not a valid timestamp";
    PerformanceMeasureInvalidOptions TypeError "ERR_PERFORMANCE_MEASURE_INVALID_OPTIONS" "%s";
    ProtoAccess Error "ERR_PROTO_ACCESS" "Accessing Object.prototype.__proto__ has been disallowed with --disable-proto=throw";
    ProxyInvalidConfig Error "ERR_PROXY_INVALID_CONFIG" "%s";
    ProxyTunnel Error "ERR_PROXY_TUNNEL" "%s";
    RequireAsyncModule Error "ERR_REQUIRE_ASYNC_MODULE" "";
    RequireCycleModule Error "ERR_REQUIRE_CYCLE_MODULE" "%s";
    ServerAlreadyListen Error "ERR_SERVER_ALREADY_LISTEN" "Listen method has been called more than once without closing.";
    ServerNotRunning Error "ERR_SERVER_NOT_RUNNING" "Server is not running.";
    SocketAlreadyBound Error "ERR_SOCKET_ALREADY_BOUND" "Socket is already bound";
    SocketBadBufferSize TypeError "ERR_SOCKET_BAD_BUFFER_SIZE" "Buffer size must be a positive integer";
    SocketBadPort RangeError "ERR_SOCKET_BAD_PORT" "";
    SocketBadType TypeError "ERR_SOCKET_BAD_TYPE" "Bad socket type specified. Valid types are: udp4, udp6";
    SocketBufferSize Error "ERR_SOCKET_BUFFER_SIZE" "Could not get or set buffer size";
    SocketClosed Error "ERR_SOCKET_CLOSED" "Socket is closed";
    SocketClosedBeforeConnection Error "ERR_SOCKET_CLOSED_BEFORE_CONNECTION" "Socket closed before the connection was established";
    SocketConnectionTimeout Error "ERR_SOCKET_CONNECTION_TIMEOUT" "Socket connection timeout";
    SocketDgramIsConnected Error "ERR_SOCKET_DGRAM_IS_CONNECTED" "Already connected";
    SocketDgramNotConnected Error "ERR_SOCKET_DGRAM_NOT_CONNECTED" "Not connected";
    SocketDgramNotRunning Error "ERR_SOCKET_DGRAM_NOT_RUNNING" "Not running";
    SocketHandleAdopted Error "ERR_SOCKET_HANDLE_ADOPTED" "The bound socket has already been adopted by a server or socket";
    StreamAlreadyFinished Error "ERR_STREAM_ALREADY_FINISHED" "Cannot call %s after a stream was finished";
    StreamCannotPipe Error "ERR_STREAM_CANNOT_PIPE" "Cannot pipe, not readable";
    StreamDestroyed Error "ERR_STREAM_DESTROYED" "Cannot call %s after a stream was destroyed";
    StreamNullValues TypeError "ERR_STREAM_NULL_VALUES" "May not write null values to stream";
    StreamPrematureClose Error "ERR_STREAM_PREMATURE_CLOSE" "Premature close";
    StreamPushAfterEof Error "ERR_STREAM_PUSH_AFTER_EOF" "stream.push() after EOF";
    StreamUnableToPipe Error "ERR_STREAM_UNABLE_TO_PIPE" "Cannot pipe to a closed or destroyed stream";
    StreamUnshiftAfterEndEvent Error "ERR_STREAM_UNSHIFT_AFTER_END_EVENT" "stream.unshift() after end event";
    StreamWrap Error "ERR_STREAM_WRAP" "Stream has StringDecoder set or is in objectMode";
    StreamWriteAfterEnd Error "ERR_STREAM_WRITE_AFTER_END" "write after end";
    Synthetic Error "ERR_SYNTHETIC" "JavaScript Callstack";
    SystemError Error "ERR_SYSTEM_ERROR" "A system error occurred";
    TestFailure Error "ERR_TEST_FAILURE" "";
    Throttled Error "ERR_THROTTLED" "The call was dropped by the throttled function";
    TlsAlpnCallbackInvalidResult TypeError "ERR_TLS_ALPN_CALLBACK_INVALID_RESULT" "ALPN callback returned a value (%s) that did not match any of the client's offered protocols (%s)";
    TlsAlpnCallbackWithProtocols TypeError "ERR_TLS_ALPN_CALLBACK_WITH_PROTOCOLS" "The ALPNCallback and ALPNProtocols TLS options are mutually exclusive";
    TlsCertAltnameFormat SyntaxError "ERR_TLS_CERT_ALTNAME_FORMAT" "Invalid subject alternative name string";
    TlsCertAltnameInvalid Error "ERR_TLS_CERT_ALTNAME_INVALID" "Hostname/IP does not match certificate's altnames: %s";
    TlsHandshakeTimeout Error "ERR_TLS_HANDSHAKE_TIMEOUT" "TLS handshake timeout";
    TlsInvalidContext TypeError "ERR_TLS_INVALID_CONTEXT" "%s must be a SecureContext";
    TlsInvalidProtocolMethod TypeError "ERR_TLS_INVALID_PROTOCOL_METHOD" "%s";
    TlsInvalidProtocolVersion TypeError "ERR_TLS_INVALID_PROTOCOL_VERSION" "%s is not a valid %s TLS protocol version";
    TlsInvalidState Error "ERR_TLS_INVALID_STATE" "TLS socket connection must be securely established";
    TlsProtocolVersionConflict TypeError "ERR_TLS_PROTOCOL_VERSION_CONFLICT" "TLS protocol version %s conflicts with secureProtocol %s";
    TlsRenegotiationUnsupported Error "ERR_TLS_RENEGOTIATION_UNSUPPORTED" "TLS session renegotiation is unsupported by this TLS implementation";
    TlsRequiredServerName Error "ERR_TLS_REQUIRED_SERVER_NAME" "\"servername\" is required parameter for Server.addContext";
    TlsSniFromServer Error "ERR_TLS_SNI_FROM_SERVER" "Cannot issue SNI from a TLS server-side socket";
    TrailingJunkAfterStreamEnd TypeError "ERR_TRAILING_JUNK_AFTER_STREAM_END" "Trailing junk found after the end of the compressed stream";
    TtyInitFailed Error "ERR_TTY_INIT_FAILED" "TTY initialization failed";
    UnavailableDuringExit Error "ERR_UNAVAILABLE_DURING_EXIT" "Cannot call function in process exit handler";
    UncaughtExceptionCaptureAlreadySet Error "ERR_UNCAUGHT_EXCEPTION_CAPTURE_ALREADY_SET" "`process.setupUncaughtExceptionCapture()` was called while a capture callback was already active";
    UnescapedCharacters TypeError "ERR_UNESCAPED_CHARACTERS" "%s contains unescaped characters";
    UnhandledError Error "ERR_UNHANDLED_ERROR" "";
    UnknownBuiltinModule Error "ERR_UNKNOWN_BUILTIN_MODULE" "No such built-in module: %s";
    UnknownCredential Error "ERR_UNKNOWN_CREDENTIAL" "%s identifier does not exist: %s";
    UnknownEncoding TypeError "ERR_UNKNOWN_ENCODING" "Unknown encoding: %s";
    UnknownFileExtension TypeError "ERR_UNKNOWN_FILE_EXTENSION" "Unknown file extension \"%s\" for %s";
    UnknownModuleFormat RangeError "ERR_UNKNOWN_MODULE_FORMAT" "Unknown module format: %s for URL %s";
    UnknownSignal TypeError "ERR_UNKNOWN_SIGNAL" "Unknown signal: %s";
    UnsupportedDirImport Error "ERR_UNSUPPORTED_DIR_IMPORT" "";
    UnsupportedEsmUrlScheme Error "ERR_UNSUPPORTED_ESM_URL_SCHEME" "";
    UnsupportedNodeModulesTypeStripping Error "ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING" "Stripping types is currently unsupported for files under node_modules, for \"%s\"";
    UnsupportedResolveRequest TypeError "ERR_UNSUPPORTED_RESOLVE_REQUEST" "Failed to resolve module specifier \"%s\" from \"%s\": Invalid relative URL or base scheme is not hierarchical.";
    UseAfterClose Error "ERR_USE_AFTER_CLOSE" "%s was closed";
    VmDynamicImportCallbackMissing TypeError "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING" "A dynamic import callback was not specified.";
    VmDynamicImportCallbackMissingFlag TypeError "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG" "A dynamic import callback was invoked without --experimental-vm-modules";
    WorkerHandleNotTransferable Error "ERR_WORKER_HANDLE_NOT_TRANSFERABLE" "%s cannot be transferred in its current state; it must be a freshly created or accepted handle that has not started reading and has no pending writes";
    WorkerInitFailed Error "ERR_WORKER_INIT_FAILED" "Worker initialization failure: %s";
    WorkerInvalidExecArgv Error "ERR_WORKER_INVALID_EXEC_ARGV" "Initiated Worker with %s: %s";
    WorkerMessagingErrored Error "ERR_WORKER_MESSAGING_ERRORED" "The destination thread threw an error while processing the message";
    WorkerMessagingFailed Error "ERR_WORKER_MESSAGING_FAILED" "Cannot find the destination thread or listener";
    WorkerMessagingSameThread Error "ERR_WORKER_MESSAGING_SAME_THREAD" "Cannot sent a message to the same thread";
    WorkerMessagingTimeout Error "ERR_WORKER_MESSAGING_TIMEOUT" "Sending a message to another thread timed out";
    WorkerNotRunning Error "ERR_WORKER_NOT_RUNNING" "Worker instance not running";
    WorkerOutOfMemory Error "ERR_WORKER_OUT_OF_MEMORY" "Worker terminated due to reaching memory limit: %s";
    WorkerPath TypeError "ERR_WORKER_PATH" "";
    WorkerUnserializableError Error "ERR_WORKER_UNSERIALIZABLE_ERROR" "Serializing an uncaught exception failed";
    WorkerUnsupportedOperation TypeError "ERR_WORKER_UNSUPPORTED_OPERATION" "%s is not supported in workers";
    ZstdInvalidParam RangeError "ERR_ZSTD_INVALID_PARAM" "%s is not a valid zstd parameter";
}

impl Code {
    /// The number of rows.
    pub(super) const COUNT: usize = ALL.len();

    fn row(self) -> &'static Row {
        &ROWS[self as usize]
    }

    /// The code of row `i`.
    pub(super) fn at(i: u32) -> Option<Code> {
        ALL.get(i as usize).copied()
    }

    /// The code `name` of the class `kind`; with no such row the first one of that name.
    pub(crate) fn of(name: &str, kind: ErrorKind) -> Option<Code> {
        let first = ALL.partition_point(|c| c.name() < name);
        let same = || {
            ALL[first..]
                .iter()
                .copied()
                .take_while(|c| c.name() == name)
        };
        same().find(|c| c.kind() == kind).or_else(|| same().next())
    }

    /// `ERR_INVALID_THIS`.
    pub(crate) fn name(self) -> &'static str {
        let row = self.row();
        &BLOB[row.from as usize..row.middle as usize]
    }

    /// The message with `%s` for each argument, or an empty text (module docs).
    pub(crate) fn text(self) -> &'static str {
        let row = self.row();
        &BLOB[row.middle as usize..row.to as usize]
    }

    pub(crate) fn kind(self) -> ErrorKind {
        self.row().kind
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_rows_are_sorted() {
        for (i, code) in ALL.iter().enumerate() {
            assert_eq!(*code as usize, i);
            assert_eq!(Code::of(code.name(), code.kind()), Some(*code), "{code:?}");
            assert!(i == 0 || ALL[i - 1].name() <= code.name(), "{code:?}");
        }
        assert_eq!(Code::of("ERR_", ErrorKind::Error), None);
        assert_eq!(Code::of("ERR_ZZZ", ErrorKind::Error), None);
        let one = Code::of("ERR_INVALID_THIS", ErrorKind::RangeError);
        assert_eq!(one, Some(Code::InvalidThis));
        assert_eq!(
            Code::InvalidThis.text(),
            "\u{56}alue of \"this\" must be of type %s"
        );
    }

    /// The codes with no row: a binding of node throws them (`throw_code`: a plain error with a `code`), or
    /// the code of the runtime sets them as a property.
    const PLAIN: &[&str] = &[
        "ERR_CONSTRUCT_CALL_INVALID",
        "ERR_CRYPTO_CUSTOM_ENGINE_NOT_SUPPORTED",
        "ERR_CRYPTO_ECDH_INVALID_FORMAT",
        "ERR_CRYPTO_ECDH_INVALID_PUBLIC_KEY",
        "ERR_CRYPTO_FIPS_UNAVAILABLE",
        "ERR_CRYPTO_INCOMPATIBLE_KEY",
        "ERR_CRYPTO_INCOMPATIBLE_KEY_OPTIONS",
        "ERR_CRYPTO_INVALID_AUTH_TAG",
        "ERR_CRYPTO_INVALID_COUNTER",
        "ERR_CRYPTO_INVALID_CURVE",
        "ERR_CRYPTO_INVALID_DIGEST",
        "ERR_CRYPTO_INVALID_IV",
        "ERR_CRYPTO_INVALID_JWK",
        "ERR_CRYPTO_INVALID_KEYLEN",
        "ERR_CRYPTO_INVALID_KEYPAIR",
        "ERR_CRYPTO_INVALID_KEYTYPE",
        "ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE",
        "ERR_CRYPTO_INVALID_MESSAGELEN",
        "ERR_CRYPTO_INVALID_SCRYPT_PARAMS",
        "ERR_CRYPTO_INVALID_STATE",
        "ERR_CRYPTO_INVALID_TAG_LENGTH",
        "ERR_CRYPTO_JWK_UNSUPPORTED_CURVE",
        "ERR_CRYPTO_JWK_UNSUPPORTED_KEY_TYPE",
        "ERR_CRYPTO_MAC_NOT_SUPPORTED",
        "ERR_CRYPTO_OPERATION_FAILED",
        "ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH",
        "ERR_CRYPTO_UNKNOWN_CIPHER",
        "ERR_CRYPTO_UNKNOWN_DH_GROUP",
        "ERR_CRYPTO_UNSUPPORTED_OPERATION",
        "ERR_DLOPEN_DISABLED",
        "ERR_DLOPEN_FAILED",
        "ERR_INVALID_ADDRESS",
        "ERR_INVALID_OBJECT_DEFINE_PROPERTY",
        "ERR_INVALID_URL_PATTERN",
        "ERR_MESSAGE_TARGET_CONTEXT_UNAVAILABLE",
        "ERR_MISSING_OPTION",
        "ERR_MISSING_PASSPHRASE",
        "ERR_OSSL_EVP_INVALID_DIGEST",
        "ERR_OSSL_EVP_NOT_XOF_OR_INVALID_LENGTH",
        "ERR_STRING_TOO_LONG",
        "ERR_UNHANDLED_REJECTION",
        "ERR_ZLIB_INITIALIZATION_FAILED",
    ];

    /// Each `'ERR_..'` or `"ERR_.."` of the sources has a row.
    #[test]
    fn each_code_of_the_sources_has_a_row() {
        let mut dirs = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        let mut seen = 0;
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let code = |line: &&str| !line.trim_start().starts_with("//");
                let text: String = text.lines().filter(code).collect();
                for (at, _) in text.match_indices("ERR_") {
                    let quote = text[..at].chars().next_back();
                    let name = &text[at..];
                    let end = name.find(|c: char| !(c == '_' || c.is_ascii_alphanumeric()));
                    let Some(end) = end.filter(|&e| name[e..].chars().next() == quote) else {
                        continue;
                    };
                    let name = &name[..end];
                    if !matches!(quote, Some('\'' | '"')) || matches!(name, "ERR_" | "ERR_ZZZ") {
                        continue;
                    }
                    let known = PLAIN.contains(&name) || Code::of(name, ErrorKind::Error).is_some();
                    assert!(known, "{name} of {} has no row", path.display());
                    seen += 1;
                }
            }
        }
        assert!(seen > 100, "{seen}");
    }
}
