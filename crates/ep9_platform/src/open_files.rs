//! The limit of open files of the process.
//!
//! ```text
//!  unix: the soft limit (what counts) <= the hard limit (what the process may ask for)
//!        usual: 1,024 of 1,048,576 on Linux, 256 of "no limit" on macOS
//!  raise_open_file_limit(): soft = hard, or the largest number that the system takes
//! ```
//!
//! node does this at its start, so a program that opens 2,000 files or connections at once works
//! there. A process that this one starts gets the new limit too, as in node.

/// Raises the soft limit of open files of this process as far as the system lets it. For the start of
/// a program: the command line of `ep9` calls it, a library does not (the limit belongs to the
/// process, so its host decides). An error changes nothing. Windows has no such limit for the
/// handles that Rust opens: nothing to do.
pub fn raise_open_file_limit() {
    #[cfg(all(unix, not(miri)))]
    crate::sys::raise_open_files();
}
