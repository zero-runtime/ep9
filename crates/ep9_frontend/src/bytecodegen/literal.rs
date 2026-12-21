//! Literal helpers: Smi checks, BigInt limbs, RegExp flags, strings and property names.

use ep9_bytecode::intern::IdMap;
use ep9_bytecode::{BigIntConst, ConstIndex, TextId, UnitString};
use oxc_ast::ast::{PropertyKey, RegExpFlags, TemplateElementValue};
use oxc_ast::match_expression;

use super::regopt::Emitter;

/// The name that a function or a class gets from its place: a copy costs nothing.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Name<'a> {
    /// A text of the source.
    Text(&'a str),
    /// A string of the unit under construction.
    Id(TextId),
}

/// `Some(i)` if `v` is an int32 and not -0 (the `LdaSmi` and `*Smi` forms).
pub(crate) fn as_smi(v: f64) -> Option<i32> {
    if v.fract() != 0.0 || !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v) {
        return None;
    }
    if v == 0.0 && v.is_sign_negative() {
        return None;
    }
    Some(v as i32)
}

/// A BigInt literal value (base 10, no separators, no `n`) as limbs.
pub(crate) fn bigint_from_decimal(digits: &str) -> BigIntConst {
    let mut limbs: Vec<u64> = Vec::new();
    for d in digits.bytes().filter(u8::is_ascii_digit) {
        let mut carry = u128::from(d - b'0');
        for limb in &mut limbs {
            let v = u128::from(*limb) * 10 + carry;
            *limb = v as u64;
            carry = v >> 64;
        }
        if carry != 0 {
            limbs.push(carry as u64);
        }
    }
    BigIntConst::new(false, &limbs)
}

/// `CreateRegExpLiteral` flag bits: bit i is the i-th letter of `dgimsuvy`.
pub(crate) fn regexp_flags(f: RegExpFlags) -> u16 {
    let table = [
        (RegExpFlags::D, 0),
        (RegExpFlags::G, 1),
        (RegExpFlags::I, 2),
        (RegExpFlags::M, 3),
        (RegExpFlags::S, 4),
        (RegExpFlags::U, 5),
        (RegExpFlags::V, 6),
        (RegExpFlags::Y, 7),
    ];
    table
        .iter()
        .filter(|(flag, _)| f.contains(*flag))
        .fold(0u16, |acc, &(_, bit)| acc | (1 << bit))
}

/// A JS string value from its UTF-16 code units (`JSStr::encode_utf16` keeps lone
/// surrogates).
pub(crate) fn js_string(units: impl Iterator<Item = u16>) -> UnitString {
    let units: Vec<u16> = units.collect();
    UnitString::from_utf16(&units)
}

/// [`js_string`] of an oxc `JSStr`, given as its `as_str()` (`None` when it holds a lone
/// surrogate) and its `encode_utf16()`. Text with no lone surrogate goes straight through
/// [`UnitString::new`] (no `u16` copy); the other text takes the `js_string` path. Both give
/// the same `UnitString`.
pub(crate) fn js_text(text: Option<&str>, units: impl Iterator<Item = u16>) -> UnitString {
    match text {
        Some(t) => UnitString::new(t),
        None => js_string(units),
    }
}

/// The id of [`js_text`]. A text that the unit has already needs no allocation.
pub(crate) fn js_text_id(
    b: &mut Emitter,
    text: Option<&str>,
    units: impl Iterator<Item = u16>,
) -> TextId {
    match text {
        Some(t) => b.text_id(t),
        None => b.string_id(js_string(units)),
    }
}

/// The cooked string of a template element (`None` = undefined), through [`js_text`].
pub(crate) fn template_cooked(v: &TemplateElementValue<'_>) -> Option<UnitString> {
    v.cooked.map(|c| js_text(c.as_str(), c.encode_utf16()))
}

/// The TRV of a template element: line terminators CR LF and CR become LF.
pub(crate) fn template_raw(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

pub(crate) fn is_proto_key(key: &UnitString) -> bool {
    // "__proto__" is Latin-1, so its canonical form is always `Latin1` (no allocation here).
    matches!(key, UnitString::Latin1(b) if **b == *b"__proto__")
}

/// The keys of one object literal so far, for the duplicate check. The number of properties picks
/// the form. Nearly all literals are small: up to [`SeenKeys::FEW`] properties a key is new if the
/// function has no constant for it, or if no entry of the boilerplate has that constant. A longer
/// literal has a map, so N keys cost N lookups and not N * N / 2 compares. The map is only asked,
/// never walked: its order cannot reach the bytecode (H01 B5).
pub(crate) struct SeenKeys {
    many: Option<Box<IdMap>>,
}

impl SeenKeys {
    /// The most properties of a literal without a map.
    const FEW: usize = 32;

    /// No keys, for a literal with `len` properties (at most `len` calls of `insert`).
    pub(crate) fn new(len: usize) -> Self {
        Self {
            many: (len > Self::FEW).then(Box::default),
        }
    }

    /// Adds `key`. False if it was there already. `constant`: the constant of `key`, if the
    /// function has one. `entries`: one entry for each earlier key of the literal.
    pub(crate) fn insert(
        &mut self,
        key: TextId,
        constant: Option<ConstIndex>,
        entries: &[(ConstIndex, Option<ConstIndex>)],
    ) -> bool {
        match &mut self.many {
            None => constant.is_none_or(|k| entries.iter().all(|&(e, _)| e != k)),
            Some(many) => {
                let new = many.get(u64::from(key.number())).is_none();
                if new {
                    many.insert(u64::from(key.number()), 0);
                }
                new
            }
        }
    }
}

/// `prefix + key` (the name of an accessor function).
pub(crate) fn prefixed(prefix: &str, key: &UnitString) -> UnitString {
    let mut units: Vec<u16> = prefix.encode_utf16().collect();
    units.extend(key.to_utf16());
    UnitString::from_utf16(&units)
}

/// ToString of an integer Number below 2^53 (exact digits, as Number::toString gives).
fn small_integer_name(v: f64) -> Option<String> {
    const LIMIT: f64 = 9_007_199_254_740_992.0;
    if v.fract() != 0.0 || !(0.0..LIMIT).contains(&v) {
        return None;
    }
    // -0 is "0" too.
    Some((v as u64).to_string())
}

/// The property name of a key, if it is known at compile time: an identifier, a string, or a
/// small non-negative integer, non-computed (`a`, `"a"`, `1`) or computed (`["a"]`, `[1]`:
/// `ToPropertyKey` of a primitive literal gives the same string). Other numeric keys (`1.5`,
/// `1e21`), BigInt keys (`1n`) and every other computed key are left to `ToName` at run time.
///
/// Since oxc 0.160.0 (the same at 0.163.0): a non-computed literal key is its own variant
/// (`StaticStringLiteral`, `StaticNumericLiteral`, `StaticBigIntLiteral`), a computed key an
/// `Expression` variant. The match names every variant (no `_` arm), so a new key form fails the
/// build here.
pub(crate) fn property_name(key: &PropertyKey<'_>, b: &mut Emitter) -> Option<TextId> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(b.text_id(id.name.as_str())),
        PropertyKey::StaticStringLiteral(s) => {
            Some(js_text_id(b, s.value.as_str(), s.value.encode_utf16()))
        }
        PropertyKey::StaticNumericLiteral(n) => small_integer_name(n.value).map(|s| b.text_id(&s)),
        PropertyKey::StaticBigIntLiteral(_) | PropertyKey::PrivateIdentifier(_) => None,
        match_expression!(PropertyKey) => {
            if let PropertyKey::StringLiteral(s) = key {
                Some(js_text_id(b, s.value.as_str(), s.value.encode_utf16()))
            } else if let PropertyKey::NumericLiteral(n) = key {
                small_integer_name(n.value).map(|s| b.text_id(&s))
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smi() {
        assert_eq!(as_smi(0.0), Some(0));
        assert_eq!(as_smi(-0.0), None);
        assert_eq!(as_smi(1.5), None);
        assert_eq!(as_smi(2_147_483_647.0), Some(i32::MAX));
        assert_eq!(as_smi(2_147_483_648.0), None);
        assert_eq!(as_smi(-2_147_483_648.0), Some(i32::MIN));
        assert_eq!(as_smi(f64::NAN), None);
        assert_eq!(as_smi(f64::INFINITY), None);
    }

    #[test]
    fn bigint() {
        assert_eq!(bigint_from_decimal("0"), BigIntConst::new(false, &[]));
        assert_eq!(bigint_from_decimal("42"), BigIntConst::new(false, &[42]));
        assert_eq!(
            bigint_from_decimal("18446744073709551616"),
            BigIntConst::new(false, &[0, 1])
        );
        assert_eq!(
            bigint_from_decimal("340282366920938463463374607431768211457"),
            BigIntConst::new(false, &[1, 0, 1])
        );
    }

    #[test]
    fn flags() {
        assert_eq!(regexp_flags(RegExpFlags::D), 1);
        assert_eq!(regexp_flags(RegExpFlags::G | RegExpFlags::Y), 0b1000_0010);
        assert_eq!(regexp_flags(RegExpFlags::empty()), 0);
    }

    #[test]
    fn js_text_equals_js_string() {
        // PREALLOC K4: the `as_str` path gives the `UnitString` of the `u16` path, for ASCII,
        // Latin-1, BMP, astral and lone-surrogate literals and template cooked strings.
        use oxc_allocator::Allocator;
        use oxc_ast::ast::{Expression, Statement};
        use oxc_parser::Parser;
        use oxc_span::SourceType;
        // `0;` first: a string statement at the start would be a directive, not a literal.
        let src = r#"0; "abc"; ""; "caf\xe9"; "\u20ac"; "\u{1F600}"; "a\uD800"; "\uDC00\xff";
            `t\u00e9${0}\u{1F600}${1}\uD83D`; `plain`;"#;
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, src, SourceType::script()).parse();
        assert!(!parsed.diagnostics.has_errors(), "{src}");
        let (mut n, mut lone) = (0, 0);
        let mut check = |text: Option<&str>, units: &mut dyn Iterator<Item = u16>| {
            let units: Vec<u16> = units.collect();
            let new = js_text(text, units.iter().copied());
            assert_eq!(new, js_string(units.iter().copied()), "{units:x?}");
            assert_eq!(new, UnitString::from_utf16(&units), "{units:x?}");
            n += 1;
            lone += usize::from(text.is_none());
        };
        for st in &parsed.program.body {
            let Statement::ExpressionStatement(es) = st else {
                panic!("an expression statement");
            };
            match &es.expression {
                Expression::StringLiteral(s) => {
                    check(s.value.as_str(), &mut s.value.encode_utf16())
                }
                Expression::TemplateLiteral(t) => {
                    for q in &t.quasis {
                        let c = q.value.cooked.expect("a cooked string");
                        check(c.as_str(), &mut c.encode_utf16());
                    }
                }
                Expression::NumericLiteral(_) => {}
                e => panic!("unexpected {e:?}"),
            }
        }
        assert_eq!((n, lone), (11, 3));
    }

    #[test]
    fn proto_key() {
        assert!(is_proto_key(&UnitString::new("__proto__")));
        assert!(is_proto_key(&UnitString::from_utf16(
            &"__proto__".encode_utf16().collect::<Vec<_>>()
        )));
        assert!(!is_proto_key(&UnitString::new("__proto_")));
        assert!(!is_proto_key(&UnitString::new("__proto__x")));
        assert!(!is_proto_key(&UnitString::new("__pro\u{20ac}__")));
        assert!(!is_proto_key(&UnitString::new("")));
    }

    #[test]
    fn names() {
        assert_eq!(small_integer_name(1.0), Some("1".to_owned()));
        assert_eq!(small_integer_name(-0.0), Some("0".to_owned()));
        assert_eq!(small_integer_name(1.5), None);
        assert_eq!(small_integer_name(-1.0), None);
        assert_eq!(small_integer_name(1e300), None);
        assert_eq!(template_raw("a\r\nb\rc"), "a\nb\nc");
        assert_eq!(
            prefixed("get ", &UnitString::new("x")),
            UnitString::new("get x")
        );
    }

    /// A builder with the strings of a unit.
    fn emitter() -> Emitter {
        let meta = ep9_bytecode::FunctionMeta::entry(ep9_bytecode::CodeKind::Script, false, 0);
        Emitter::new(meta, 0, super::super::regopt::DEFAULT)
    }

    /// Each key of `keys` goes through [`SeenKeys::insert`] of a literal with `len` properties, as
    /// `object` of expr.rs calls it, and through the check of before (a list and `contains`): the
    /// same answers. `len` alone picks the form. Gives the number of distinct keys.
    fn check(b: &mut Emitter, keys: &[UnitString], len: usize) -> usize {
        let mut seen = SeenKeys::new(len);
        assert_eq!(seen.many.is_some(), len > SeenKeys::FEW);
        let mut list: Vec<UnitString> = Vec::new();
        let mut entries = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let new = !list.contains(key);
            let id = b.string_id(key.clone());
            let constant = b.known_constant(id);
            let got = seen.insert(id, constant, &entries);
            assert_eq!(got, new, "key {i} of {}: {key:?}", keys.len());
            if new {
                list.push(key.clone());
                entries.push((b.id_constant(id), None));
            }
        }
        list.len()
    }

    fn key(i: usize) -> UnitString {
        // Latin-1, two-byte and ASCII texts with long equal starts.
        match i % 3 {
            0 => UnitString::new(&format!("a long common start caf\u{e9}{i}")),
            1 => UnitString::new(&format!("a long common start caf\u{20ac}{i}")),
            _ => UnitString::new(&format!("a long common start {i}")),
        }
    }

    /// The entries and the map give the answers of one list.
    #[test]
    fn seen_keys_equal_the_list() {
        for n in [0, 1, 2, 8, 16, 17, 31, 32, 33, 34, 80, 300] {
            // Distinct keys; each key twice in a row; all keys, two times; a repeat after each
            // new key, of a key from the start, the middle and the end of the keys so far.
            let distinct: Vec<UnitString> = (0..n).map(key).collect();
            let twice: Vec<UnitString> = (0..2 * n).map(|i| key(i / 2)).collect();
            let again: Vec<UnitString> = (0..2 * n).map(|i| key(i % n)).collect();
            let mixed: Vec<UnitString> = (0..n)
                .flat_map(|i| [key(i), key([0, i / 2, i][i % 3])])
                .collect();
            // One function, so a later literal meets the constants of the earlier ones.
            let mut b = emitter();
            for keys in [&distinct, &twice, &again, &mixed] {
                // All properties have a key; then 33 more that the check does not reach (a spread
                // or a computed key ends it), so few keys are in a map too.
                assert_eq!(check(&mut b, keys, keys.len()), n);
                assert_eq!(check(&mut b, keys, keys.len() + 33), n);
            }
        }
    }

    /// One text has one id, so a key from UTF-8 text equals the key from UTF-16 code units; a
    /// Latin-1 text and a two-byte text with the same start differ. Lone surrogates are texts too.
    #[test]
    fn seen_keys_compare_texts() {
        let keys = [
            (UnitString::new("caf\u{e9}"), true),
            (UnitString::new("caf\u{20ac}"), true),
            (UnitString::from_utf16(&[0x63, 0x61, 0x66, 0xe9]), false),
            (UnitString::from_utf16(&[0x63, 0x61, 0x66, 0x20ac]), false),
            (UnitString::new("cafe"), true),
            (UnitString::from_utf16(&[0xd800]), true),
            (UnitString::from_utf16(&[0xdc00]), true),
            (UnitString::from_utf16(&[0xd800]), false),
        ];
        for len in [8, 80] {
            let mut b = emitter();
            let mut seen = SeenKeys::new(len);
            let mut entries = Vec::new();
            for (key, new) in &keys {
                let id = b.string_id(key.clone());
                let constant = b.known_constant(id);
                assert_eq!(seen.insert(id, constant, &entries), *new, "{key:?}");
                if *new {
                    entries.push((b.id_constant(id), None));
                }
            }
        }
    }

    /// A long literal never compares a key with the entries: the map answers, also when the
    /// function has every key as a constant already.
    #[test]
    fn seen_keys_of_a_long_literal_are_in_the_map() {
        const N: usize = 100_000;
        let mut b = emitter();
        for _ in 0..2 {
            let mut seen = SeenKeys::new(N);
            // An entry that has every key would say "seen" for all of them.
            let mut wrong = Vec::new();
            for i in 0..N {
                let id = b.string_id(key(i));
                let k = b.id_constant(id);
                wrong.clear();
                wrong.push((k, None));
                assert!(seen.insert(id, Some(k), &wrong), "key {i}");
            }
            for i in [0, 31, 32, 33, N / 2, N - 1] {
                let id = b.string_id(key(i));
                assert!(!seen.insert(id, None, &[]), "key {i} again");
            }
        }
    }
}
