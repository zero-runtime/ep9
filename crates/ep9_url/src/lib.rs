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
