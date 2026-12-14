// Ported for ep9 from ada-url include/ada/state.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The states of the URL parser's state machine (`state.h`), and their names (`helpers.cpp`).
//!
//! ```text
//!  ada                                       ep9_url
//!  enum class state { AUTHORITY, ... PORT }  State (20 values, ada's order)
//!  helpers::get_state(state) -> std::string  get_state(State) -> &'static str
//!  ada::to_string(state)                     impl Display for State (the same names)
//! ```
//!
//! The parser (phase U1c, `parser.rs`) is the user. ada's `get_state` has a `default` branch
//! ("unknown state"); a Rust `match` over the 20 values is total, so it has none.

use core::fmt;

/// A state of the URL parser: ada `enum class state` (`include/ada/state.h:27-128`). Each value
/// is a state of the URL Standard's basic URL parser (<https://url.spec.whatwg.org/#url-parsing>).
/// The order is ada's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum State {
    /// The authority state (`state.h:31`).
    Authority,
    /// The scheme start state (`state.h:36`).
    SchemeStart,
    /// The scheme state (`state.h:41`).
    Scheme,
    /// The host state (`state.h:46`).
    Host,
    /// The no scheme state (`state.h:51`).
    NoScheme,
    /// The fragment state (`state.h:56`).
    Fragment,
    /// The relative state (`state.h:61`).
    RelativeScheme,
    /// The relative slash state (`state.h:66`).
    RelativeSlash,
    /// The file state (`state.h:71`).
    File,
    /// The file host state (`state.h:76`).
    FileHost,
    /// The file slash state (`state.h:81`).
    FileSlash,
    /// The path or authority state (`state.h:86`).
    PathOrAuthority,
    /// The special authority ignore slashes state (`state.h:91`).
    SpecialAuthorityIgnoreSlashes,
    /// The special authority slashes state (`state.h:96`).
    SpecialAuthoritySlashes,
    /// The special relative or authority state (`state.h:101`).
    SpecialRelativeOrAuthority,
    /// The query state (`state.h:106`).
    Query,
    /// The path state (`state.h:111`).
    Path,
    /// The path start state (`state.h:116`).
    PathStart,
    /// The opaque path state, ada's name for the URL Standard's "cannot-be-a-base-URL path
    /// state" (`state.h:121`).
    OpaquePath,
    /// The port state (`state.h:126`).
    Port,
}

/// The name of a state, for debugging: ada `helpers::get_state` (`src/helpers.cpp:48-93`).
pub(crate) const fn get_state(s: State) -> &'static str {
    match s {
        State::Authority => "Authority",
        State::SchemeStart => "Scheme Start",
        State::Scheme => "Scheme",
        State::Host => "Host",
        State::NoScheme => "No Scheme",
        State::Fragment => "Fragment",
        State::RelativeScheme => "Relative Scheme",
        State::RelativeSlash => "Relative Slash",
        State::File => "File",
        State::FileHost => "File Host",
        State::FileSlash => "File Slash",
        State::PathOrAuthority => "Path or Authority",
        State::SpecialAuthorityIgnoreSlashes => "Special Authority Ignore Slashes",
        State::SpecialAuthoritySlashes => "Special Authority Slashes",
        State::SpecialRelativeOrAuthority => "Special Relative or Authority",
        State::Query => "Query",
        State::Path => "Path",
        State::PathStart => "Path Start",
        State::OpaquePath => "Opaque Path",
        State::Port => "Port",
    }
}

/// ada `to_string(ada::state)` (`src/helpers.cpp:1088-1091`, declared at
/// `include/ada/state.h:135`): the name of [`get_state`].
impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(get_state(*self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 20 states in ada's order, with ada's names (`helpers.cpp:50-89`).
    const ALL: [(State, &str); 20] = [
        (State::Authority, "Authority"),
        (State::SchemeStart, "Scheme Start"),
        (State::Scheme, "Scheme"),
        (State::Host, "Host"),
        (State::NoScheme, "No Scheme"),
        (State::Fragment, "Fragment"),
        (State::RelativeScheme, "Relative Scheme"),
        (State::RelativeSlash, "Relative Slash"),
        (State::File, "File"),
        (State::FileHost, "File Host"),
        (State::FileSlash, "File Slash"),
        (State::PathOrAuthority, "Path or Authority"),
        (
            State::SpecialAuthorityIgnoreSlashes,
            "Special Authority Ignore Slashes",
        ),
        (State::SpecialAuthoritySlashes, "Special Authority Slashes"),
        (
            State::SpecialRelativeOrAuthority,
            "Special Relative or Authority",
        ),
        (State::Query, "Query"),
        (State::Path, "Path"),
        (State::PathStart, "Path Start"),
        (State::OpaquePath, "Opaque Path"),
        (State::Port, "Port"),
    ];

    #[test]
    fn names_and_order_are_ada() {
        for (i, (s, name)) in ALL.iter().enumerate() {
            // ada's enum class starts at 0 and counts up in declaration order.
            assert_eq!(*s as usize, i, "{name}");
            assert_eq!(get_state(*s), *name);
            assert_eq!(s.to_string(), *name);
        }
        assert_eq!(size_of::<State>(), 1);
    }

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = ALL.iter().map(|(_, n)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
    }
}
