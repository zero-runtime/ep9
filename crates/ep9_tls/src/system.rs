//! The certificates of the system: `--use-system-ca`, `getCACertificates('system')`, `--use-openssl-ca`.

use std::env;
use std::path::{Path, PathBuf};

const ENV_CERT_FILE: &str = "SSL_CERT_FILE";
const ENV_CERT_DIR: &str = "SSL_CERT_DIR";

fn split_dirs(raw: &std::ffi::OsStr) -> Vec<PathBuf> {
    env::split_paths(raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

fn load_paths(file: Option<&Path>, dirs: &[PathBuf]) -> (Vec<Vec<u8>>, Option<String>) {
    let mut certs: Vec<Vec<u8>> = Vec::new();
    let mut why: Option<String> = None;
    let mut take = |found: rustls_native_certs::CertificateResult| {
        if why.is_none() {
            why = found.errors.first().map(ToString::to_string);
        }
        certs.extend(found.certs.iter().map(|c| c.as_ref().to_vec()));
    };
    if file.is_some() || !dirs.is_empty() {
        let first_dir = dirs.first().map(PathBuf::as_path);
        take(rustls_native_certs::load_certs_from_paths(file, first_dir));
        for dir in dirs.iter().skip(1) {
            take(rustls_native_certs::load_certs_from_paths(
                None,
                Some(dir.as_path()),
            ));
        }
    }
    certs.sort_unstable();
    certs.dedup();
    (certs, why)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn default_unix_file() -> Option<PathBuf> {
    const FILES: &[&str] = &[
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/ca-bundle.pem",
        "/etc/pki/tls/cacert.pem",
        "/etc/ssl/cert.pem",
        "/opt/etc/ssl/certs/ca-certificates.crt",
        "/etc/ssl/certs/cacert.pem",
        "/usr/local/etc/ssl/cert.pem",
    ];
    FILES
        .iter()
        .map(Path::new)
        .find(|p| p.exists())
        .map(Path::to_path_buf)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn default_unix_dirs() -> Vec<PathBuf> {
    const DIRS: &[&str] = &[
        "/etc/ssl/certs",
        "/etc/pki/tls/certs",
        "/etc/security/certificates",
        "/usr/local/share/certs",
    ];
    DIRS.iter()
        .map(Path::new)
        .filter(|p| p.exists())
        .map(Path::to_path_buf)
        .collect()
}

/// On non-macOS Unix, OpenSSL and Node's `GetOpenSSLSystemCertificates()` resolve `SSL_CERT_FILE`
/// and `SSL_CERT_DIR` independently, falling back to the OS default for whichever one is unset.
#[cfg(all(unix, not(target_os = "macos")))]
fn load_unix_openssl_paths() -> (Vec<Vec<u8>>, Option<String>) {
    let file = match env::var_os(ENV_CERT_FILE) {
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        Some(_) => None,
        None => default_unix_file(),
    };
    let dirs = match env::var_os(ENV_CERT_DIR) {
        Some(v) => split_dirs(&v),
        None => default_unix_dirs(),
    };
    load_paths(file.as_deref(), &dirs)
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn load_rustls_native() -> (Vec<Vec<u8>>, Option<String>) {
    let found = rustls_native_certs::load_native_certs();
    let certs = found
        .certs
        .iter()
        .map(|c| c.as_ref().to_vec())
        .collect::<Vec<Vec<u8>>>();
    let why = found.errors.first().map(ToString::to_string);
    (certs, why)
}

/// The trusted certificates of the system (`--use-system-ca`, `getCACertificates('system')`),
/// and what went wrong. Reads files, the keychain or the Windows store: a few milliseconds to
/// some hundred, so only if a program asks.
pub fn native() -> (Vec<Vec<u8>>, Option<String>) {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        load_unix_openssl_paths()
    }
    #[cfg(target_os = "macos")]
    {
        // `rustls_native_certs::load_native_certs()` short-circuits to `SSL_CERT_FILE`/`SSL_CERT_DIR`
        // when either is set. On macOS, `getCACertificates('system')` must not be overridden by them.
        if env::var_os(ENV_CERT_FILE).is_some() || env::var_os(ENV_CERT_DIR).is_some() {
            return load_paths(Some(Path::new("/etc/ssl/cert.pem")), &[]);
        }
        load_rustls_native()
    }
    #[cfg(all(not(unix), not(target_os = "macos")))]
    {
        load_rustls_native()
    }
}

/// The files of `--use-openssl-ca`: those of `SSL_CERT_FILE` and `SSL_CERT_DIR`, else the ones of
/// the system.
pub fn from_files() -> Vec<Vec<u8>> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        load_unix_openssl_paths().0
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let env_file = env::var_os(ENV_CERT_FILE);
        let env_dir = env::var_os(ENV_CERT_DIR);
        if env_file.is_some() || env_dir.is_some() {
            let file = env_file.filter(|v| !v.is_empty()).map(PathBuf::from);
            let dirs = env_dir.map(|v| split_dirs(&v)).unwrap_or_default();
            return load_paths(file.as_deref(), &dirs).0;
        }
        load_rustls_native().0
    }
}
