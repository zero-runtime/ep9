//! The numbers and texts of libuv's errors and the constants of `node:os`, and the form of node's system
//! errors. The tables are what node 24.22.1 prints on each system (`util.getSystemErrorMap()`,
//! `os.constants`), written by a script.
//!
//! ```text
//!  std::io::Error ─► the number of the system ─► of: (code, errno, text) ─► errors/system.rs makes the error
//! ```
//!
//! On Linux and macOS `errno` is the number of the system with a minus. On Windows libuv has numbers of
//! its own and gives each error of the system a code (`uv_translate_sys_error`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::io::{Error, ErrorKind};

use ep9_vm::Local;

/// Not a module id: the record of the classes of the system errors (`errors/system.rs`).
pub(crate) const RECORD: &str = "ep9:uv";

/// The code and the text of libuv for node's `errno`.
pub(super) fn code_and_text(errno: i32) -> (String, String) {
    match rows().find(|row| row.1 == errno) {
        Some((code, _, text)) => (code.to_owned(), text.to_owned()),
        None => {
            let unknown = format!("Unknown system error {errno}");
            (unknown.clone(), unknown)
        }
    }
}

/// The text that the system itself has for node's `errno`.
pub(super) fn text_of_system(errno: i32) -> String {
    // ("Operation not permitted (os error 1)")
    let text = Error::from_raw_os_error(errno.saturating_neg()).to_string();
    match text.rsplit_once(" (os error") {
        Some((text, _)) => text.to_owned(),
        None => text,
    }
}

/// The int32 of a validated errno argument; 0 for another value.
pub(super) fn int(v: Local<'_>) -> i32 {
    v.as_number().map_or(0, |n| n as i32)
}

/// The rows of [`ROWS`] for this system.
pub(super) fn rows() -> impl Iterator<Item = Row> {
    let column = match std::env::consts::OS {
        "windows" => 3,
        "macos" => 2,
        _ => 1,
    };
    ROWS.lines().filter_map(move |line| {
        let mut words = line.splitn(5, ' ');
        let code = words.next()?;
        let errno = words.nth(column - 1)?.parse().ok()?;
        Some((code, errno, words.nth(3 - column)?))
    })
}

fn row(code: &str) -> Row {
    let unknown: Row = ("UNKNOWN", -4094, "unknown error");
    rows().find(|r| r.0 == code).unwrap_or(unknown)
}

/// The code of an error of Windows (the part of `uv_translate_sys_error` that the calls of `ep9_os` can
/// give).
fn code_of_windows(e: &Error) -> &'static str {
    match (e.raw_os_error(), e.kind()) {
        // ERROR_ACCESS_DENIED, ERROR_PRIVILEGE_NOT_HELD
        (Some(5 | 1314), _) => "EPERM",
        // ERROR_INVALID_HANDLE
        (Some(6), _) => "EBADF",
        // ERROR_NOT_ENOUGH_MEMORY, ERROR_OUTOFMEMORY
        (Some(8 | 14), _) => "ENOMEM",
        // ERROR_INVALID_PARAMETER, ERROR_INSUFFICIENT_BUFFER
        (Some(87 | 122), _) | (None, ErrorKind::InvalidInput) => "EINVAL",
        // ERROR_BROKEN_PIPE: a write finds the other end gone while it runs
        (Some(109), _) => "EOF",
        // ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED
        (Some(232 | 233), _) => "EPIPE",
        // ERROR_DISK_FULL
        (Some(112), _) => "ENOSPC",
        // (`signal::kill` and the priority: no such process)
        (None, ErrorKind::NotFound) => "ESRCH",
        (Some(1), _) | (None, ErrorKind::Unsupported) => "ENOSYS",
        // ERROR_OPERATION_ABORTED
        (Some(995), _) => "ECANCELED",
        _ if let Some(code) = code_of_socket(e) => code,
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_INVALID_NAME
        (Some(2 | 3 | 123), _) => "ENOENT",
        (Some(267), _) => "ENOTDIR",
        _ => "UNKNOWN",
    }
}

/// The code of an error of Windows Sockets (WSAE..), or of a socket error that the runtime made itself, with no
/// number of the system.
fn code_of_socket(e: &Error) -> Option<&'static str> {
    Some(match (e.raw_os_error(), e.kind()) {
        (Some(10009), _) => "EBADF",
        // (a device as the path of a pipe: `ep9_os::socket::check_pipe`)
        (None, ErrorKind::IsADirectory) => "EISDIR",
        (Some(10013), _) => "EACCES",
        (Some(10014), _) => "EFAULT",
        (Some(10022), _) | (None, ErrorKind::InvalidInput) => "EINVAL",
        (Some(10024), _) => "EMFILE",
        (Some(10035), _) | (None, ErrorKind::WouldBlock) => "EAGAIN",
        (Some(10037), _) => "EALREADY",
        (Some(10038), _) => "ENOTSOCK",
        (Some(10040), _) => "EMSGSIZE",
        (Some(10042), _) => "ENOPROTOOPT",
        (Some(10045), _) | (None, ErrorKind::Unsupported) => "ENOTSUP",
        (Some(10047), _) => "EAFNOSUPPORT",
        (Some(10048), _) | (None, ErrorKind::AddrInUse) => "EADDRINUSE",
        (Some(10049), _) | (None, ErrorKind::AddrNotAvailable) => "EADDRNOTAVAIL",
        (Some(10050), _) => "ENETDOWN",
        // ERROR_NETWORK_UNREACHABLE, WSAENETUNREACH
        (Some(1231 | 10051), _) => "ENETUNREACH",
        // ERROR_CONNECTION_ABORTED, WSAECONNABORTED
        (Some(1236 | 10053), _) | (None, ErrorKind::ConnectionAborted) => "ECONNABORTED",
        // ERROR_NETNAME_DELETED, WSAECONNRESET
        (Some(64 | 10054), _) | (None, ErrorKind::ConnectionReset) => "ECONNRESET",
        (Some(10055), _) => "ENOBUFS",
        (Some(10056), _) => "EISCONN",
        (Some(10057), _) | (None, ErrorKind::NotConnected) => "ENOTCONN",
        (Some(10058), _) | (None, ErrorKind::BrokenPipe) => "EPIPE",
        // ERROR_SEM_TIMEOUT, WSAETIMEDOUT
        (Some(121 | 10060), _) | (None, ErrorKind::TimedOut) => "ETIMEDOUT",
        // ERROR_CONNECTION_REFUSED, WSAECONNREFUSED
        (Some(1225 | 10061), _) | (None, ErrorKind::ConnectionRefused) => "ECONNREFUSED",
        // ERROR_HOST_UNREACHABLE, WSAEHOSTUNREACH
        (Some(1232 | 10065), _) => "EHOSTUNREACH",
        // ERROR_PIPE_BUSY
        (Some(231), _) => "EBUSY",
        _ => return None,
    })
}

/// The code, node's `errno` and the text of an error of the system.
pub(super) fn of(e: &Error) -> Row {
    if cfg!(windows) {
        row(code_of_windows(e))
    } else if let Some(n) = e.raw_os_error() {
        rows().find(|r| r.1 == -n).unwrap_or_else(|| row("UNKNOWN"))
    } else {
        row(code_of_socket(e).unwrap_or("UNKNOWN"))
    }
}

/// node's `errno` of the code `name`.
pub(super) fn number_of(name: &str) -> i32 {
    row(name).1
}

/// One error: the code, node's `errno` on this system, the text.
pub(super) type Row = (&'static str, i32, &'static str);

/// One line per error: the code, node's `errno` on Linux, on macOS and on Windows, the text. A code that a
/// system does not have gets a number of libuv there (below -3000). (One text and no table: the loader of
/// the system has nothing to do for it at the start of ep9.)
const ROWS: &str = "\
E2BIG -7 -7 -4093 argument list too long\n\
EACCES -13 -13 -4092 permission denied\n\
EADDRINUSE -98 -48 -4091 address already in use\n\
EADDRNOTAVAIL -99 -49 -4090 address not available\n\
EAFNOSUPPORT -97 -47 -4089 address family not supported\n\
EAGAIN -11 -35 -4088 resource temporarily unavailable\n\
EAI_ADDRFAMILY -3000 -3000 -3000 address family not supported\n\
EAI_AGAIN -3001 -3001 -3001 temporary failure\n\
EAI_BADFLAGS -3002 -3002 -3002 bad ai_flags value\n\
EAI_BADHINTS -3013 -3013 -3013 invalid value for hints\n\
EAI_CANCELED -3003 -3003 -3003 request canceled\n\
EAI_FAIL -3004 -3004 -3004 permanent failure\n\
EAI_FAMILY -3005 -3005 -3005 ai_family not supported\n\
EAI_MEMORY -3006 -3006 -3006 out of memory\n\
EAI_NODATA -3007 -3007 -3007 no address\n\
EAI_NONAME -3008 -3008 -3008 unknown node or service\n\
EAI_OVERFLOW -3009 -3009 -3009 argument buffer overflow\n\
EAI_PROTOCOL -3014 -3014 -3014 resolved protocol is unknown\n\
EAI_SERVICE -3010 -3010 -3010 service not available for socket type\n\
EAI_SOCKTYPE -3011 -3011 -3011 socket type not supported\n\
EALREADY -114 -37 -4084 connection already in progress\n\
EBADF -9 -9 -4083 bad file descriptor\n\
EBUSY -16 -16 -4082 resource busy or locked\n\
ECANCELED -125 -89 -4081 operation canceled\n\
ECHARSET -4080 -4080 -4080 invalid Unicode character\n\
ECONNABORTED -103 -53 -4079 software caused connection abort\n\
ECONNREFUSED -111 -61 -4078 connection refused\n\
ECONNRESET -104 -54 -4077 connection reset by peer\n\
EDESTADDRREQ -89 -39 -4076 destination address required\n\
EEXIST -17 -17 -4075 file already exists\n\
EFAULT -14 -14 -4074 bad address in system call argument\n\
EFBIG -27 -27 -4036 file too large\n\
EHOSTUNREACH -113 -65 -4073 host is unreachable\n\
EINTR -4 -4 -4072 interrupted system call\n\
EINVAL -22 -22 -4071 invalid argument\n\
EIO -5 -5 -4070 i/o error\n\
EISCONN -106 -56 -4069 socket is already connected\n\
EISDIR -21 -21 -4068 illegal operation on a directory\n\
ELOOP -40 -62 -4067 too many symbolic links encountered\n\
EMFILE -24 -24 -4066 too many open files\n\
EMSGSIZE -90 -40 -4065 message too long\n\
ENAMETOOLONG -36 -63 -4064 name too long\n\
ENETDOWN -100 -50 -4063 network is down\n\
ENETUNREACH -101 -51 -4062 network is unreachable\n\
ENFILE -23 -23 -4061 file table overflow\n\
ENOBUFS -105 -55 -4060 no buffer space available\n\
ENODEV -19 -19 -4059 no such device\n\
ENOENT -2 -2 -4058 no such file or directory\n\
ENOMEM -12 -12 -4057 not enough memory\n\
ENONET -64 -4056 -4056 machine is not on the network\n\
ENOPROTOOPT -92 -42 -4035 protocol not available\n\
ENOSPC -28 -28 -4055 no space left on device\n\
ENOSYS -38 -78 -4054 function not implemented\n\
ENOTCONN -107 -57 -4053 socket is not connected\n\
ENOTDIR -20 -20 -4052 not a directory\n\
ENOTEMPTY -39 -66 -4051 directory not empty\n\
ENOTSOCK -88 -38 -4050 socket operation on non-socket\n\
ENOTSUP -95 -45 -4049 operation not supported on socket\n\
EOVERFLOW -75 -84 -4026 value too large for defined data type\n\
EPERM -1 -1 -4048 operation not permitted\n\
EPIPE -32 -32 -4047 broken pipe\n\
EPROTO -71 -100 -4046 protocol error\n\
EPROTONOSUPPORT -93 -43 -4045 protocol not supported\n\
EPROTOTYPE -91 -41 -4044 protocol wrong type for socket\n\
ERANGE -34 -34 -4034 result too large\n\
EROFS -30 -30 -4043 read-only file system\n\
ESHUTDOWN -108 -58 -4042 cannot send after transport endpoint shutdown\n\
ESPIPE -29 -29 -4041 invalid seek\n\
ESRCH -3 -3 -4040 no such process\n\
ETIMEDOUT -110 -60 -4039 connection timed out\n\
ETXTBSY -26 -26 -4038 text file is busy\n\
EXDEV -18 -18 -4037 cross-device link not permitted\n\
UNKNOWN -4094 -4094 -4094 unknown error\n\
EOF -4095 -4095 -4095 end of file\n\
ENXIO -6 -6 -4033 no such device or address\n\
EMLINK -31 -31 -4032 too many links\n\
EHOSTDOWN -112 -64 -4031 host is down\n\
EREMOTEIO -121 -4030 -4030 remote I/O error\n\
ENOTTY -25 -25 -4029 inappropriate ioctl for device\n\
EFTYPE -4028 -79 -4028 inappropriate file type or format\n\
EILSEQ -84 -92 -4027 illegal byte sequence\n\
ESOCKTNOSUPPORT -94 -44 -4025 socket type not supported\n\
ENODATA -61 -96 -4024 no data available\n\
EUNATCH -49 -4023 -4023 protocol driver not attached\n\
ENOEXEC -8 -8 -4022 exec format error\n\
";

/// The names and numbers of `os.constants` that this system has: `errno`.
#[cfg(target_os = "linux")]
pub(super) const ERRNO: &str = "\
    E2BIG 7 EACCES 13 EADDRINUSE 98 EADDRNOTAVAIL 99 EAFNOSUPPORT 97 EAGAIN 11 EALREADY 114 EBADF 9 \
    EBADMSG 74 EBUSY 16 ECANCELED 125 ECHILD 10 ECONNABORTED 103 ECONNREFUSED 111 ECONNRESET 104 \
    EDEADLK 35 EDESTADDRREQ 89 EDOM 33 EDQUOT 122 EEXIST 17 EFAULT 14 EFBIG 27 EHOSTUNREACH 113 \
    EIDRM 43 EILSEQ 84 EINPROGRESS 115 EINTR 4 EINVAL 22 EIO 5 EISCONN 106 EISDIR 21 ELOOP 40 \
    EMFILE 24 EMLINK 31 EMSGSIZE 90 EMULTIHOP 72 ENAMETOOLONG 36 ENETDOWN 100 ENETRESET 102 \
    ENETUNREACH 101 ENFILE 23 ENOBUFS 105 ENODATA 61 ENODEV 19 ENOENT 2 ENOEXEC 8 ENOLCK 37 \
    ENOLINK 67 ENOMEM 12 ENOMSG 42 ENOPROTOOPT 92 ENOSPC 28 ENOSR 63 ENOSTR 60 ENOSYS 38 \
    ENOTCONN 107 ENOTDIR 20 ENOTEMPTY 39 ENOTSOCK 88 ENOTSUP 95 ENOTTY 25 ENXIO 6 EOPNOTSUPP 95 \
    EOVERFLOW 75 EPERM 1 EPIPE 32 EPROTO 71 EPROTONOSUPPORT 93 EPROTOTYPE 91 ERANGE 34 EROFS 30 \
    ESPIPE 29 ESRCH 3 ESTALE 116 ETIME 62 ETIMEDOUT 110 ETXTBSY 26 EWOULDBLOCK 11 EXDEV 18 \
    ";
#[cfg(target_os = "macos")]
pub(super) const ERRNO: &str = "\
    E2BIG 7 EACCES 13 EADDRINUSE 48 EADDRNOTAVAIL 49 EAFNOSUPPORT 47 EAGAIN 35 EALREADY 37 EBADF 9 \
    EBADMSG 94 EBUSY 16 ECANCELED 89 ECHILD 10 ECONNABORTED 53 ECONNREFUSED 61 ECONNRESET 54 \
    EDEADLK 11 EDESTADDRREQ 39 EDOM 33 EDQUOT 69 EEXIST 17 EFAULT 14 EFBIG 27 EHOSTUNREACH 65 \
    EIDRM 90 EILSEQ 92 EINPROGRESS 36 EINTR 4 EINVAL 22 EIO 5 EISCONN 56 EISDIR 21 ELOOP 62 \
    EMFILE 24 EMLINK 31 EMSGSIZE 40 EMULTIHOP 95 ENAMETOOLONG 63 ENETDOWN 50 ENETRESET 52 \
    ENETUNREACH 51 ENFILE 23 ENOBUFS 55 ENODATA 96 ENODEV 19 ENOENT 2 ENOEXEC 8 ENOLCK 77 \
    ENOLINK 97 ENOMEM 12 ENOMSG 91 ENOPROTOOPT 42 ENOSPC 28 ENOSR 98 ENOSTR 99 ENOSYS 78 \
    ENOTCONN 57 ENOTDIR 20 ENOTEMPTY 66 ENOTSOCK 38 ENOTSUP 45 ENOTTY 25 ENXIO 6 EOPNOTSUPP 102 \
    EOVERFLOW 84 EPERM 1 EPIPE 32 EPROTO 100 EPROTONOSUPPORT 43 EPROTOTYPE 41 ERANGE 34 EROFS 30 \
    ESPIPE 29 ESRCH 3 ESTALE 70 ETIME 101 ETIMEDOUT 60 ETXTBSY 26 EWOULDBLOCK 35 EXDEV 18 \
    ";
#[cfg(target_os = "windows")]
pub(super) const ERRNO: &str = "\
    E2BIG 7 EACCES 13 EADDRINUSE 100 EADDRNOTAVAIL 101 EAFNOSUPPORT 102 EAGAIN 11 EALREADY 103 \
    EBADF 9 EBADMSG 104 EBUSY 16 ECANCELED 105 ECHILD 10 ECONNABORTED 106 ECONNREFUSED 107 \
    ECONNRESET 108 EDEADLK 36 EDESTADDRREQ 109 EDOM 33 EEXIST 17 EFAULT 14 EFBIG 27 \
    EHOSTUNREACH 110 EIDRM 111 EILSEQ 42 EINPROGRESS 112 EINTR 4 EINVAL 22 EIO 5 EISCONN 113 \
    EISDIR 21 ELOOP 114 EMFILE 24 EMLINK 31 EMSGSIZE 115 ENAMETOOLONG 38 ENETDOWN 116 ENETRESET 117 \
    ENETUNREACH 118 ENFILE 23 ENOBUFS 119 ENODATA 120 ENODEV 19 ENOENT 2 ENOEXEC 8 ENOLCK 39 \
    ENOLINK 121 ENOMEM 12 ENOMSG 122 ENOPROTOOPT 123 ENOSPC 28 ENOSR 124 ENOSTR 125 ENOSYS 40 \
    ENOTCONN 126 ENOTDIR 20 ENOTEMPTY 41 ENOTSOCK 128 ENOTSUP 129 ENOTTY 25 ENXIO 6 EOPNOTSUPP 130 \
    EOVERFLOW 132 EPERM 1 EPIPE 32 EPROTO 134 EPROTONOSUPPORT 135 EPROTOTYPE 136 ERANGE 34 EROFS 30 \
    ESPIPE 29 ESRCH 3 ETIME 137 ETIMEDOUT 138 ETXTBSY 139 EWOULDBLOCK 140 EXDEV 18 WSAEINTR 10004 \
    WSAEBADF 10009 WSAEACCES 10013 WSAEFAULT 10014 WSAEINVAL 10022 WSAEMFILE 10024 \
    WSAEWOULDBLOCK 10035 WSAEINPROGRESS 10036 WSAEALREADY 10037 WSAENOTSOCK 10038 \
    WSAEDESTADDRREQ 10039 WSAEMSGSIZE 10040 WSAEPROTOTYPE 10041 WSAENOPROTOOPT 10042 \
    WSAEPROTONOSUPPORT 10043 WSAESOCKTNOSUPPORT 10044 WSAEOPNOTSUPP 10045 WSAEPFNOSUPPORT 10046 \
    WSAEAFNOSUPPORT 10047 WSAEADDRINUSE 10048 WSAEADDRNOTAVAIL 10049 WSAENETDOWN 10050 \
    WSAENETUNREACH 10051 WSAENETRESET 10052 WSAECONNABORTED 10053 WSAECONNRESET 10054 \
    WSAENOBUFS 10055 WSAEISCONN 10056 WSAENOTCONN 10057 WSAESHUTDOWN 10058 WSAETOOMANYREFS 10059 \
    WSAETIMEDOUT 10060 WSAECONNREFUSED 10061 WSAELOOP 10062 WSAENAMETOOLONG 10063 \
    WSAEHOSTDOWN 10064 WSAEHOSTUNREACH 10065 WSAENOTEMPTY 10066 WSAEPROCLIM 10067 WSAEUSERS 10068 \
    WSAEDQUOT 10069 WSAESTALE 10070 WSAEREMOTE 10071 WSASYSNOTREADY 10091 WSAVERNOTSUPPORTED 10092 \
    WSANOTINITIALISED 10093 WSAEDISCON 10101 WSAENOMORE 10102 WSAECANCELLED 10103 \
    WSAEINVALIDPROCTABLE 10104 WSAEINVALIDPROVIDER 10105 WSAEPROVIDERFAILEDINIT 10106 \
    WSASYSCALLFAILURE 10107 WSASERVICE_NOT_FOUND 10108 WSATYPE_NOT_FOUND 10109 WSA_E_NO_MORE 10110 \
    WSA_E_CANCELLED 10111 WSAEREFUSED 10112 \
    ";
/// `os.constants.dlopen`.
#[cfg(target_os = "linux")]
pub(super) const DLOPEN: &str = "\
    RTLD_LAZY 1 RTLD_NOW 2 RTLD_GLOBAL 256 RTLD_LOCAL 0 RTLD_DEEPBIND 8 \
    ";
#[cfg(target_os = "macos")]
pub(super) const DLOPEN: &str = "\
    RTLD_LAZY 1 RTLD_NOW 2 RTLD_GLOBAL 8 RTLD_LOCAL 4 \
    ";
#[cfg(target_os = "windows")]
pub(super) const DLOPEN: &str = "\
    ";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_of_this_system() {
        let raw = Error::from_raw_os_error;
        if cfg!(windows) {
            assert_eq!(of(&raw(5)).0, "EPERM");
            assert_eq!(
                of(&Error::from(ErrorKind::NotFound)),
                ("ESRCH", -4040, "no such process")
            );
        } else {
            assert_eq!(of(&raw(3)), ("ESRCH", -3, "no such process"));
            assert_eq!(of(&raw(22)), ("EINVAL", -22, "invalid argument"));
            // (one that no system has)
            assert_eq!(of(&raw(9999)).0, "UNKNOWN");
        }
        let mut seen: Vec<i32> = rows().map(|r| r.1).collect::<Vec<i32>>();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!((seen.len(), ROWS.lines().count()), (85, 85));
        assert_eq!(number_of("EOF"), super::super::net::EOF);
        for table in [ERRNO, DLOPEN] {
            let words: Vec<&str> = table.split_ascii_whitespace().collect::<Vec<&str>>();
            assert!(
                words
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .all(|[_, n]| n.parse::<i32>().is_ok())
            );
            assert_eq!(words.len() % 2, 0);
        }
    }
}
