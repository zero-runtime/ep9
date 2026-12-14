// Ported for ep9 from ada-url include/ada/errors.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The parse error: ada's `enum class errors { type_error }` (`errors.h:17-19`), the error half of
//! `ada::result<T>` (R38 section 4.3).
//!
//! ```text
//!  ada                                        ep9_url
//!  ada::result<url_aggregator>                Result<Url, ParseError>
//!    = tl::expected<url_aggregator, errors>
//!  errors::type_error (the one value)         ParseError::Invalid (the one value)
//! ```
//!
//! ada has one value, so the type carries no detail. It is `#[non_exhaustive]` so that a later
//! value is not a breaking change.

use core::fmt;

/// A URL the parser rejects: ada `errors::type_error` (`include/ada/errors.h:18`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseError {
    /// The input is not a valid URL (ada `type_error`, "e.g., invalid URL syntax").
    Invalid,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Invalid => f.write_str("Invalid URL"),
        }
    }
}

impl std::error::Error for ParseError {}

#[cfg(test)]
mod tests {
    use super::ParseError;

    #[test]
    fn one_value() {
        // ada: `enum class errors : uint8_t` with one value; here a one-value enum, so a
        // `Result<(), ParseError>` is one byte.
        assert!(size_of::<ParseError>() <= 1);
        assert_eq!(size_of::<Result<(), ParseError>>(), 1);
        assert_eq!(ParseError::Invalid, ParseError::Invalid);
    }

    #[test]
    fn display_and_error() {
        assert_eq!(ParseError::Invalid.to_string(), "Invalid URL");
        let e: &dyn std::error::Error = &ParseError::Invalid;
        assert!(e.source().is_none());
    }
}
