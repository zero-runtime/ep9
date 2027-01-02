//! What the system says about its name servers, where no text file has it (macOS and Windows). Linux has
//! `/etc/resolv.conf`, which needs no call.
//!
//! ```text
//!  macOS    dns_configuration_copy of libSystem: the resolvers for any name that can be reached now
//!  Windows  GetAdaptersAddresses: the servers of each adapter that is up, in the order of their routes
//! ```
//!
//! The steps are those of c-ares 1.34 (`ares_sysconfig_mac.c`, `ares_sysconfig_win.c`), which node has.

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
#[path = "dns/macos.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "dns/windows.rs"]
mod sys;

use std::net::SocketAddr;

/// The name servers of the system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Servers {
    /// In the order of the system. Port 0: the system names none. An address that is good at one interface only has
    /// the number of it as its scope.
    pub servers: Vec<SocketAddr>,
    /// The texts of the options (`timeout:2 rotate`), as in `/etc/resolv.conf`.
    pub options: Vec<String>,
}

/// The name servers that the system knows; `None`: it does not say.
pub fn servers() -> Option<Servers> {
    #[cfg(any(target_os = "macos", windows))]
    return sys::servers();
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}

/// The folder of the file `hosts` (Windows: the registry names it).
#[cfg(windows)]
pub fn hosts_folder() -> Option<String> {
    sys::hosts_folder()
}

#[cfg(test)]
mod tests {
    /// The system can have no server, so only the form of the answer is known.
    #[test]
    fn the_system_answers() {
        let found = super::servers();
        if cfg!(any(target_os = "macos", windows)) {
            let found = found.expect("the system knows its name servers");
            for s in &found.servers {
                assert!(!s.ip().is_unspecified(), "{s}");
            }
        } else {
            assert_eq!(found, None);
        }
        #[cfg(windows)]
        assert!(super::hosts_folder().is_some_and(|f| std::path::Path::new(&f).is_dir()));
    }
}
