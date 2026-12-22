// Ported for ep9 from ada-url include/ada/url_pattern_regex.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The regex provider of URLPattern: ada's `regex_concept` (`url_pattern_regex.h:20-73`) as a
//! Rust trait (R38 section 7, decision 2).
//!
//! ```text
//!  ada (a C++20 concept, 3 static functions)      ep9_url (a trait, &mut self)
//!  regex_type                                     type Regex
//!  (an exception of the provider propagates)      type Error: passed out as it is (#1309)
//!  create_instance(pattern, ignore_case)          create(&mut self, pattern, ignore_case)
//!    -> optional<regex_type>                        -> Result<Option<Regex>, Error>
//!  regex_search(input, regex)                     search(&mut self, input, &regex)
//!    -> optional<vector<optional<string>>>          -> Result<Option<Vec<Option<String>>>, Error>
//!  regex_match(input, regex) -> bool              is_match(&mut self, input, &regex)
//!                                                   -> Result<bool, Error>
//! ```
//!
//! `&mut self` replaces ada's static functions: the provider of `ep9_rt` (phase U6c) holds the
//! engine context, and a `Regex` is a handle that only it reads. One pattern makes 0 to 9
//! regexes: one for each of its 8 components whose type is REGEXP, and one for the protocol
//! component that the constructor string parser compiles only for its special scheme test and
//! then drops (`parser.rs`). A component of type EMPTY, EXACT_MATCH, FULL_WILDCARD or STEPS makes
//! none (`component.rs`).
//!
//! **The error contract (ada v4.1.1, #1309).** ada's concept says that an exception of the
//! provider (an allocation failure, a limit of the engine, an internal error) propagates out of
//! the URLPattern functions. Here [`RegexProvider::Error`] is that exception: the pattern code
//! passes it out of the compile, `exec`, `test` and `match` as
//! [`UrlPatternError::Regex`](super::UrlPatternError::Regex), untouched. A pattern the engine
//! refuses is not an error of this kind: `create` gives `Ok(None)`, and the compile fails with
//! ada's type error.
//!
//! **Strings.** The pattern and the input are `&str`: the regular expression the compile makes
//! is ASCII (fixed text and affixes are escaped after a canonicalizer, which gives ASCII; a
//! regexp token is ASCII, `tokenizer.rs`), and so is every input the match code passes (the
//! getters of a parsed URL, or the canonicalized fields of a URLPatternInit).
//!
//! ada's `std_regex_provider` (`url_pattern_regex.h:75-85`, `src/url_pattern_regex.cpp`) is not
//! ported: the provider of ep9 is its own RegExp engine (R38 section 7, decision 1).

/// A regex engine for URLPattern: ada's `url_pattern_regex::regex_concept`
/// (`url_pattern_regex.h:20-73`).
///
/// **Errors.** [`RegexProvider::Error`] is an error of the engine (an allocation failure, a
/// limit, an internal error): the URLPattern code passes it out of the constructor, `exec`,
/// `test` and `match` as [`UrlPatternError::Regex`](super::UrlPatternError::Regex),
/// untouched (ada v4.1.1, #1309). A pattern the engine refuses is not such an error: `create`
/// gives `Ok(None)`, and the constructor fails with the type error.
///
/// **Strings.** The pattern and the input are ASCII on every path of the crate (a canonicalizer
/// gives ASCII, and a regexp token is ASCII), but for the inputs of
/// [`test_components`](super::UrlPattern::test_components), which pass as they are, with
/// U+FFFD for bytes that are not UTF-8.
///
/// **Flags.** They are the provider's: ada's comment asks for `v`, or `vi` with ignore case;
/// node adds `s` (`"vs"`, or `"vis"`), and so does the provider of `ep9_rt` (R38 section 7,
/// decision 3).
///
/// **Handles.** A regex is the provider's handle: the provider that made a pattern is the one
/// to pass to its `exec`, `test` and `match`, or one that reads the same handles
/// ([`UrlPattern::with_provider`](super::UrlPattern::with_provider): the provider of `ep9_rt`
/// holds the engine context of one call, so its pattern is stored under a tag type).
pub trait RegexProvider {
    /// A compiled regular expression: ada `regex_type`.
    type Regex;

    /// An error of the engine that passes out of the pattern code as it is (module docs).
    type Error;

    /// Whether a component whose regular expression has one way to match (`/users/:id`,
    /// `/static/*`) runs as a list of steps, with no regex of this provider. It gives the same
    /// answers. `false` is ada's form, for the tests that compare the two. Not in ada.
    const STEPS: bool = true;

    /// Compiles `pattern`, case-insensitive when `ignore_case` is set: ada `create_instance`.
    /// `Ok(None)` when the engine refuses the pattern (the compile then fails with ada's type
    /// error).
    ///
    /// # Errors
    ///
    /// An error of the engine (module docs, the error contract).
    fn create(
        &mut self,
        pattern: &str,
        ignore_case: bool,
    ) -> Result<Option<Self::Regex>, Self::Error>;

    /// Runs `regex` on `input`: ada `regex_search`. `Ok(None)` when it does not match; else the
    /// values of the capture groups 1 to n (not the whole match), in order, with `None` for a
    /// group that took no part in the match (ada's comment: the list stays aligned with the
    /// group names).
    ///
    /// # Errors
    ///
    /// An error of the engine (module docs, the error contract).
    #[allow(
        clippy::type_complexity,
        reason = "the shape of ada's optional<vector<optional<string>>> in a Result"
    )]
    fn search(
        &mut self,
        input: &str,
        regex: &Self::Regex,
    ) -> Result<Option<Vec<Option<String>>>, Self::Error>;

    /// Whether `regex` matches `input`: ada `regex_match`.
    ///
    /// # Errors
    ///
    /// An error of the engine (module docs, the error contract).
    fn is_match(&mut self, input: &str, regex: &Self::Regex) -> Result<bool, Self::Error>;
}

/// The test providers of the crate tests (R38 section 7, decision 5): none of them runs a
/// regular expression. The real provider is `ep9_rt`'s (phase U6c).
#[cfg(test)]
pub(crate) mod test_providers {
    use super::RegexProvider;

    /// Records the source and the flag of each `create`; a regex is its index in that list.
    /// Nothing matches: `search` gives `None` and `is_match` false. `refuse` makes `create`
    /// give `Ok(None)` for a source that contains it.
    #[derive(Debug, Default)]
    pub(crate) struct Recorder {
        /// The `create` calls: the source and the ignore case flag.
        pub(crate) created: Vec<(String, bool)>,
        /// The `is_match` calls: the input and the regex index.
        pub(crate) asked: Vec<(String, usize)>,
        /// The `search` calls: the input and the regex index.
        pub(crate) searched: Vec<(String, usize)>,
        /// A part of a source that the engine refuses.
        pub(crate) refuse: Option<String>,
        /// The inputs on which `is_match` and `search` match (with no capture value).
        pub(crate) matches: Vec<String>,
    }

    impl RegexProvider for Recorder {
        type Regex = usize;
        type Error = &'static str;
        /// ada's form: these tests are about the regexes.
        const STEPS: bool = false;

        fn create(
            &mut self,
            pattern: &str,
            ignore_case: bool,
        ) -> Result<Option<usize>, Self::Error> {
            if self.refuse.as_deref().is_some_and(|r| pattern.contains(r)) {
                return Ok(None);
            }
            self.created.push((pattern.to_string(), ignore_case));
            Ok(Some(self.created.len() - 1))
        }

        fn search(
            &mut self,
            input: &str,
            regex: &usize,
        ) -> Result<Option<Vec<Option<String>>>, Self::Error> {
            self.searched.push((input.to_string(), *regex));
            Ok(self.matches.iter().any(|m| m == input).then(Vec::new))
        }

        fn is_match(&mut self, input: &str, regex: &usize) -> Result<bool, Self::Error> {
            self.asked.push((input.to_string(), *regex));
            Ok(self.matches.iter().any(|m| m == input))
        }
    }

    /// ada's `throwing_regex_provider` (`wpt_urlpattern_tests.cpp:1615-1636`): `create`
    /// succeeds, `search` and `is_match` fail with their own error.
    #[derive(Debug, Default)]
    pub(crate) struct Throwing;

    impl RegexProvider for Throwing {
        type Regex = ();
        type Error = &'static str;

        fn create(&mut self, _: &str, _: bool) -> Result<Option<()>, Self::Error> {
            Ok(Some(()))
        }

        fn search(&mut self, _: &str, (): &()) -> Result<Option<Vec<Option<String>>>, Self::Error> {
            Err("custom regex search exception")
        }

        fn is_match(&mut self, _: &str, (): &()) -> Result<bool, Self::Error> {
            Err("custom regex match exception")
        }
    }
}
