//! The WHATWG URL parser of ep9: a Rust port of ada-url (DL URL-ADA-PORT, URL-PORT-BASE,
//! URL-CRATE; the plan is `docs/research/38-ada-url-port.md`, R38).
//!
//! The port base is ada tag v4.1.1 (`third_party/ada-url.commit`). The port has one URL type,
//! ada's `url_aggregator`: the href as one ASCII buffer and 8 offsets into it. Bytes come in
//! (`&[u8]`, UTF-8), an owned result goes out; the crate holds no JS value type and calls no
//! engine code, so `ep9_rt` can parse a zero-copy view of a VM string (R38 section 5.1).
//!
//! ```text
//!  ep9_rt (from phase U4)    host functions parse / canParse / update; the URL class in JS
//!          | &[u8] in, owned Url out
//!          v
//!  ep9_url (this crate)      parser (state machine) | Url = href buffer + 8 x u32 + limit
//!                            host: IPv4, IPv6, opaque, IDNA (tables generated from UCD 17.0.0)
//!                            fast paths + SIMD bodies (run-time test, scalar twin each)
//!                            URLPattern (last)
//! ```
//!
//! `PORT.md` maps every file of ada's `include/` and `src/` to its Rust module and its phase
//! (U1a .. U6c, R38 section 12.1). Phase U1a is this crate, its guards and CI steps, and the
//! leaf modules; the modules land with their phases, each with the ada file header of R38
//! section 11.
//!
//! ```text
//!  module            ada source (v4.1.1)                                  phase
//!  error             include/ada/errors.h                                 U1a
//!  character_sets    include/ada/character_sets.h, -inl.h                 U1a
//!  scheme            include/ada/scheme.h, -inl.h                         U1a
//!  components        include/ada/url_components.h, -inl.h, src/url_components.cpp   U1a
//!  checkers          include/ada/checkers.h, -inl.h, src/checkers.cpp     U1a (no AVX-512 body)
//!  unicode           include/ada/unicode.h, -inl.h, src/unicode.cpp       U1a (to_ascii: host;
//!                                                                         SIMD bodies: U5b)
//!  helpers           include/ada/helpers.h, src/helpers.cpp               U1a (the state names
//!                                                                         and the opaque-path
//!                                                                         strip: U1b; SIMD: U5b)
//!  ip                include/ada/url_ip-inl.h                             U1a (no AVX-512 body)
//!  serializers       include/ada/serializers.h, src/serializers.cpp       U1a
//!  transcode         not in ada: Latin-1 and UTF-16 to UTF-8 (the VM string boundary)   U1a
//!  state             include/ada/state.h; get_state of src/helpers.cpp    U1b
//!  url               include/ada/url_base.h, -inl.h, url_aggregator.h,    U1b (host: host.rs,
//!                    -inl.h, src/url_aggregator.cpp; the opaque-path      U1b; setters: U3)
//!                    strip of include/ada/helpers.h, src/helpers.cpp
//!  host              src/url_aggregator.cpp (parse_host, parse_ipv4,      U1b (the IDNA step
//!                    parse_ipv6, parse_opaque_host); to_ascii of          of a non-ASCII host:
//!                    include/ada/unicode.h, src/unicode.cpp; its ASCII    U2)
//!                    branch of src/ada_idna.cpp
//!  idna              src/ada_idna.cpp, include/ada/ada_idna.h; tables     U2 (the tables:
//!                    generated from Unicode 17.0.0 in ada's layout        pass 1)
//! ```
//!
//! Until the callers land (the parser in U1c, the setters in U3), the crate items have no
//! user outside their unit tests, so each module with such items carries an `expect` of
//! `dead_code` outside `cfg(test)`. The expectation fails the build when a module has no
//! unused item left, so it is removed as the callers arrive. The host parser (U1b) calls the
//! leaf modules, but it has no caller before the parser either, so their items stay unused.
//!
//! The rules of every module (R38 sections 4.3, 4.4):
//!
//! - `#![forbid(unsafe_code)]` until phase U5b (SIMD). Then `deny`, with `unsafe` only in the
//!   module `simd`, for one form: the call of a `#[target_feature]` body after the run-time test
//!   of its feature.
//! - A URL is user input, and a release build aborts on a panic (H23). So the crate denies the
//!   lint set of `ep9_rt`'s `web/` (`unwrap_used`, `expect_used`, `indexing_slicing`, `panic`,
//!   `unreachable`): slices use `.get()`.
//! - The 2 workspace lints of the root `Cargo.toml` (`unsafe_op_in_unsafe_fn`,
//!   `undocumented_unsafe_blocks`) do not reach an own workspace, so they are set here.
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::undocumented_unsafe_blocks)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the users (unicode, helpers) have no caller before U1b"
    )
)]
mod character_sets;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the callers (host.rs, U1b) have no caller before the parser (U1c)"
    )
)]
mod checkers;
mod components;
mod error;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the callers land in U1b (url, host), U1c and U3"
    )
)]
mod helpers;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "U1b: the caller (the parser) lands in U1c")
)]
mod host;
pub mod idna;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the callers (parse_ipv4, parse_ipv6 in host.rs, U1b) have no caller before the parser (U1c)"
    )
)]
mod ip;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the callers land in U1b (url, host) and U1c (parser)"
    )
)]
mod scheme;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the callers (parse_ipv4, parse_ipv6 in host.rs, U1b) have no caller before the parser (U1c)"
    )
)]
mod serializers;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "U1b: the caller (the parser) lands in U1c")
)]
mod state;
pub mod transcode;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the callers land in U1b (url, host) and U1c (parser)"
    )
)]
mod unicode;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1b: the callers of the buffer edits are host.rs (no caller before U1c), the parser (U1c) and the setters (U3)"
    )
)]
mod url;

pub use components::{OMITTED, UrlComponents};
pub use error::ParseError;
pub use scheme::SchemeType;
pub use url::Url;

/// The byte tables of the crate (R38 section 4.4). The crate denies `clippy::indexing_slicing`;
/// `at` is the one helper that indexes (a `u8` index into a 256-entry table cannot fail), and
/// no other code outside the tests does. `build!` and `has` fill the `const` tables with no
/// index (a `const fn` cannot call `get_mut`).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1a: the users (the leaf tables) have no caller before U1b"
    )
)]
mod tables {
    /// `table[i]` for a 256-entry table.
    #[inline(always)]
    #[allow(
        clippy::indexing_slicing,
        reason = "a u8 index into a 256-entry array cannot fail"
    )]
    pub(crate) const fn at<T: Copy>(table: &[T; 256], i: u8) -> T {
        table[i as usize]
    }

    /// A 256-entry table whose entry `c` is `$value` (an expression of the byte `$c`), built
    /// in a `const` with no index: a slice pattern walks the entries in order.
    macro_rules! build {
        ($t:ty, $init:expr, |$c:ident| $value:expr) => {{
            let mut table: [$t; 256] = [$init; 256];
            let mut rest: &mut [$t] = &mut table;
            let mut $c: u8 = 0;
            while let [slot, tail @ ..] = rest {
                *slot = $value;
                rest = tail;
                $c = $c.wrapping_add(1);
            }
            table
        }};
    }
    pub(crate) use build;

    /// Whether `list` holds `c` (for the `const` table builders).
    pub(crate) const fn has(list: &[u8], c: u8) -> bool {
        let mut rest = list;
        while let [x, tail @ ..] = rest {
            if *x == c {
                return true;
            }
            rest = tail;
        }
        false
    }
}
