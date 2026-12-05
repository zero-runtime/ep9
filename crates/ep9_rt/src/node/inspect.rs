//! The small `util.inspect` of `console` (lane L5 design section 8, stage 3: "a small inspect
//! (primitives, strings, errors, arrays and plain objects to depth 2)"), and node's `format`
//! (`%s %d %i %f %j %o %O %c %%`). Written for ep9 from node's documented output; it follows
//! node's layout rules (compact 3, break length 80, array grouping for more than 6 items).
//!
//! | Value | Form |
//! |---|---|
//! | string (nested), number, bigint, symbol | `'a'`, `-0`, `1n`, `Symbol(x)` |
//! | array, typed array | `[ 1, 2 ]`, `Foo(2) [ 1, 2 ]`, `Uint8Array(2) [ 1, 2 ]`, holes, `... n more items` |
//! | object | `{ a: 1, 'b-c': 2, Symbol(s): 3 }`, `Foo {}`, `[Object: null prototype] {}`, `[Getter]` |
//! | function, class | `[Function: f]`, `[AsyncFunction: f]`, `[class A extends B]` |
//! | Map, Set, Promise | `Map(1) { 'a' => 1 }`, `Set(1) { 1 }`, `Promise { <pending> }` |
//! | Error | its `stack` (`[Error: m]` if the stack has no frames), then its own keys |
//! | Date, RegExp | `toISOString()`, the regexp text |
//! | deeper than the depth | `[Object]`, `[Array]`, `[Foo]` |
//! | a cycle | `<ref *1> { a: [Circular *1] }` |
//!
//! Not here yet (`node:util`, stage 4): `showHidden` (so `%o` is `%O` with depth 4), boxed
//! primitives, proxies, `util.inspect.custom`, colors, and the split of long strings.
//!
//! The objects on the path (for cycles) are in one scratch list made at the start with a fixed
//! size (a scratch list takes a push only while it is the innermost one), so no `Local` goes
//! into Rust heap memory (H40 rule 3).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Cx, JsObject, JsResult, Local, ObjectClass, PromiseState, ScratchList};

/// node's `breakLength`.
const BREAK_LENGTH: usize = 80;
/// node's `maxArrayLength`.
const MAX_ARRAY: u64 = 100;
/// node's `compact`.
const COMPACT: usize = 3;
/// The most objects on the path that this inspector tracks (a deeper one prints as at the
/// depth limit).
const MAX_PATH: usize = 64;

/// The depth of `console.log` (node's default).
pub(crate) const DEFAULT_DEPTH: usize = 2;

/// How the elements of a formatted object are joined (node's `kObjectType`, `kArrayExtrasType`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Extras {
    Object,
    Array,
}

struct Inspector<'a, 's> {
    /// Slots `0..cap`: the objects on the path; slots `cap..2 * cap`: the objects that a cycle
    /// names (`*1` is slot `cap`).
    roots: &'a ScratchList<'s>,
    cap: usize,
    path_len: usize,
    circular_len: usize,
    indentation: usize,
    current_depth: usize,
    depth: usize,
}

/// `util.inspect(v, { depth })`.
pub(crate) fn inspect<'s>(cx: &mut Cx<'s>, v: Local<'s>, depth: usize) -> JsResult<String> {
    let roots = cx.scratch_list();
    let cap = depth.saturating_add(2).min(MAX_PATH);
    for _ in 0..cap * 2 {
        roots.push(Local::undefined());
    }
    let mut i = Inspector {
        roots: &roots,
        cap,
        path_len: 0,
        circular_len: 0,
        indentation: 0,
        current_depth: 0,
        depth,
    };
    i.value(cx, v, 0)
}

/// A number as node prints it (`-0` for negative zero).
fn number_text<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    if let Some(n) = v.as_number()
        && n == 0.0
        && n.is_sign_negative()
    {
        return Ok("-0".to_string());
    }
    cx.to_rust_string(v)
}

/// node's `strEscape`: single quotes, or double quotes if the text has a single quote, or
/// backticks if it has both; control characters as `\n`, `\t`, `\xNN`.
pub(crate) fn quote(s: &str) -> String {
    let q = if !s.contains('\'') {
        '\''
    } else if !s.contains('"') {
        '"'
    } else if !s.contains('`') && !s.contains("${") {
        '`'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        match c {
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (0x7f..=0x9f).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// A key as node prints it: an identifier as is, else quoted.
fn key_text(k: &str) -> String {
    let mut chars = k.chars();
    let ident = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ident { k.to_string() } else { quote(k) }
}

/// The name of the first constructor on the prototype chain of `o` (a data property
/// `constructor` that is a function with a name); `None` for a chain with none (a null
/// prototype).
fn constructor_name<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<Option<String>> {
    let mut obj = o;
    for _ in 0..1000 {
        if let Some(d) = cx.get_own_property(obj, "constructor")?
            && let Some(f) = d
                .value
                .filter(Local::is_callable)
                .and_then(|f| f.as_object())
        {
            let name = cx.get(f, "name")?;
            if let Some(s) = name.as_string() {
                let s = cx.to_rust_string(s)?;
                if !s.is_empty() {
                    return Ok(Some(s));
                }
            }
        }
        match cx.get_prototype_of(obj)?.as_object() {
            Some(p) => obj = p,
            None => return Ok(None),
        }
    }
    Ok(None)
}

/// node's `isBelowBreakLength`.
fn below_break_length(output: &[String], start: usize, base: &str) -> bool {
    let mut total = output.len() + start;
    if total + output.len() > BREAK_LENGTH {
        return false;
    }
    for e in output {
        total += e.chars().count();
        if total > BREAK_LENGTH {
            return false;
        }
    }
    base.is_empty() || !base.contains('\n')
}

impl<'s> Inspector<'_, 's> {
    fn value(&mut self, cx: &mut Cx<'s>, v: Local<'s>, recurse: usize) -> JsResult<String> {
        match v.as_object() {
            Some(o) => self.object(cx, o, recurse),
            None => primitive(cx, v),
        }
    }

    fn object(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        recurse: usize,
    ) -> JsResult<String> {
        for i in 0..self.path_len {
            if cx.is_strictly_equal(self.roots.get(i), o) {
                let n = self.circular_index(cx, o);
                return Ok(format!("[Circular *{n}]"));
            }
        }
        self.raw(cx, o, recurse)
    }

    /// The number of the cycle target `o` (1 up), added if new.
    fn circular_index(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> usize {
        for i in 0..self.circular_len {
            if cx.is_strictly_equal(self.roots.get(self.cap + i), o) {
                return i + 1;
            }
        }
        if self.circular_len < self.cap {
            self.roots.set(self.cap + self.circular_len, o);
            self.circular_len += 1;
        }
        self.circular_len
    }

    /// The circular number of `o` if a cycle named it.
    fn circular_of(&self, cx: &Cx<'s>, o: Local<'s, JsObject>) -> Option<usize> {
        (0..self.circular_len)
            .find(|i| cx.is_strictly_equal(self.roots.get(self.cap + i), o))
            .map(|i| i + 1)
    }

    /// The own enumerable keys of `o` as `(text, key)`: strings (array indices left out if
    /// `skip_index`), then symbols. The key values stay in the key array `keys` of the caller.
    fn keys(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        skip_index: bool,
    ) -> JsResult<(Local<'s, JsObject>, Vec<u32>)> {
        let all = cx.own_property_keys(o)?;
        let n = cx.get(all, "length")?.as_number().unwrap_or(0.0) as u32;
        let mut picked: Vec<u32> = Vec::new();
        for i in 0..n {
            let k = cx.get_index(all, u64::from(i))?;
            if skip_index && let Some(s) = k.as_string() {
                let t = cx.to_rust_string(s)?;
                if t.parse::<u32>().is_ok_and(|n| n.to_string() == t) {
                    continue;
                }
            }
            let key = cx.to_property_key(k)?;
            if cx
                .get_own_property(o, key)?
                .is_some_and(|d| d.enumerable == Some(true))
            {
                picked.push(i);
            }
        }
        Ok((all.into(), picked))
    }

    /// `key: value` of the own property `keys[at]` of `o` (node's `formatProperty`).
    fn property(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        keys: Local<'s, JsObject>,
        at: u32,
        recurse: usize,
    ) -> JsResult<String> {
        let k = cx.get_index(keys, u64::from(at))?;
        let name = match k.as_symbol() {
            // node 24.22.1 prints a symbol key as `Symbol(k)` (M: tests/e2e/node/console_log).
            Some(s) => {
                let d = cx.descriptive_string(s)?;
                cx.to_rust_string(d)?
            }
            None => {
                let t = cx.to_rust_string(k)?;
                if t == "__proto__" {
                    "['__proto__']".to_string()
                } else {
                    key_text(&t)
                }
            }
        };
        let key = cx.to_property_key(k)?;
        let shown = self.slot_text(cx, o, key, recurse)?;
        Ok(format!("{name}: {shown}"))
    }

    /// The text of the own property `key` of `o`: its value, `[Getter]`, `[Setter]` or
    /// `[Getter/Setter]`.
    fn slot_text(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        key: Local<'s, ep9_vm::JsKey>,
        recurse: usize,
    ) -> JsResult<String> {
        let d = cx.get_own_property(o, key)?;
        let Some(d) = d else {
            return Ok("undefined".to_string());
        };
        match (d.value, d.get, d.set) {
            (Some(v), _, _) => {
                self.indentation += 2;
                let s = self.value(cx, v, recurse);
                self.indentation -= 2;
                s
            }
            (None, Some(g), s) if !g.is_undefined() => {
                Ok(if s.is_some_and(|s| !s.is_undefined()) {
                    "[Getter/Setter]".to_string()
                } else {
                    "[Getter]".to_string()
                })
            }
            (None, _, Some(s)) if !s.is_undefined() => Ok("[Setter]".to_string()),
            _ => Ok("undefined".to_string()),
        }
    }

    /// The elements of an array (holes as `<n empty items>`) up to 100.
    fn array_items(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        len: u64,
        recurse: usize,
        out: &mut Vec<String>,
    ) -> JsResult<()> {
        let shown = len.min(MAX_ARRAY);
        let mut i = 0u64;
        while i < shown {
            let key = cx.to_property_key(Local::number(i as f64))?;
            if cx.get_own_property(o, key)?.is_none() {
                // A run of holes is counted up to 2^20 indices (a longer one shows that many).
                let mut j = i;
                let stop = len.min(i + (1 << 20));
                while j < stop {
                    let kj = cx.to_property_key(Local::number(j as f64))?;
                    if cx.get_own_property(o, kj)?.is_some() {
                        break;
                    }
                    j += 1;
                }
                let n = j - i;
                out.push(format!("<{n} empty item{}>", if n > 1 { "s" } else { "" }));
                i = j;
                continue;
            }
            let s = self.slot_text(cx, o, key, recurse)?;
            out.push(s);
            i += 1;
        }
        if len > shown && i >= shown {
            let rest = len - i.min(len);
            if rest > 0 {
                out.push(format!(
                    "... {rest} more item{}",
                    if rest > 1 { "s" } else { "" }
                ));
            }
        }
        Ok(())
    }

    fn raw(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>, recurse: usize) -> JsResult<String> {
        let ctor = constructor_name(cx, o)?;
        let class = cx.object_class(o);
        let is_array = cx.is_array(o);
        let typed = cx.typed_array_element(o).is_some();
        let (keys, picked) = self.keys(cx, o, is_array || typed)?;
        let prefix = |fallback: &str, size: Option<u64>| -> String {
            let size = size.map(|n| format!("({n})")).unwrap_or_default();
            match &ctor {
                Some(c) => format!("{c}{size} "),
                None => format!("[{fallback}{size}: null prototype] "),
            }
        };
        let mut base = String::new();
        let mut extras = Extras::Object;
        let braces: (String, String);
        let kind;
        if is_array {
            let len = cx.get(o, "length")?.as_number().unwrap_or(0.0) as u64;
            let p = if ctor.as_deref() == Some("Array") {
                String::new()
            } else {
                prefix("Array", Some(len))
            };
            braces = (format!("{p}["), "]".to_string());
            if len == 0 && picked.is_empty() {
                return Ok(format!("{}]", braces.0));
            }
            extras = Extras::Array;
            kind = Kind::Array(len);
        } else if typed {
            let len = cx.typed_array_length(o)?.unwrap_or(0);
            braces = (
                format!("{}[", prefix("TypedArray", Some(len))),
                "]".to_string(),
            );
            if len == 0 && picked.is_empty() {
                return Ok(format!("{}]", braces.0));
            }
            extras = Extras::Array;
            kind = Kind::Typed(len);
        } else if matches!(class, Some(ObjectClass::Map | ObjectClass::Set)) {
            let c = class.unwrap_or(ObjectClass::Map);
            let size = cx.collection_size(o, c)? as u64;
            let fallback = if c == ObjectClass::Map { "Map" } else { "Set" };
            braces = (
                format!("{}{{", prefix(fallback, Some(size))),
                "}".to_string(),
            );
            if size == 0 && picked.is_empty() {
                return Ok(format!("{}}}", braces.0));
            }
            kind = if c == ObjectClass::Map {
                Kind::Map
            } else {
                Kind::Set
            };
        } else if class == Some(ObjectClass::Promise) {
            braces = (format!("{}{{", prefix("Promise", None)), "}".to_string());
            kind = Kind::Promise;
        } else {
            if o.is_callable() {
                base = function_base(cx, o, ctor.as_deref())?;
                if picked.is_empty() {
                    return Ok(base);
                }
            } else if class == Some(ObjectClass::RegExp) {
                let src = cx.get(o, "source")?;
                let src = cx.to_rust_string(src)?;
                let flags = cx.get(o, "flags")?;
                let flags = cx.to_rust_string(flags)?;
                base = format!("/{src}/{flags}");
                if picked.is_empty() {
                    return Ok(base);
                }
            } else if class == Some(ObjectClass::Date) {
                base = date_text(cx, o)?;
                if picked.is_empty() {
                    return Ok(base);
                }
            } else if cx.is_error(o) {
                base = error_text(cx, o)?;
                if picked.is_empty() {
                    return Ok(base);
                }
            }
            let p = match ctor.as_deref() {
                Some("Object") => String::new(),
                _ if !base.is_empty() => String::new(),
                _ => prefix("Object", None),
            };
            braces = (format!("{p}{{"), "}".to_string());
            if picked.is_empty() {
                return Ok(format!("{p}{{}}"));
            }
            kind = Kind::Plain;
        }
        if recurse > self.depth {
            let name = match &ctor {
                Some(c) => format!("[{c}]"),
                None => {
                    let fallback = match kind {
                        Kind::Array(_) => "Array",
                        _ => "Object",
                    };
                    format!("[{fallback}: null prototype]")
                }
            };
            return Ok(name);
        }
        if self.path_len >= self.cap {
            return Ok(match &ctor {
                Some(c) => format!("[{c}]"),
                None => "[Object: null prototype]".to_string(),
            });
        }
        let recurse = recurse + 1;
        self.roots.set(self.path_len, o);
        self.path_len += 1;
        self.current_depth = recurse;
        let r = self.entries(cx, o, kind, keys, &picked, recurse);
        self.path_len -= 1;
        let output = r?;
        if let Some(n) = self.circular_of(cx, o) {
            let reference = format!("<ref *{n}>");
            base = if base.is_empty() {
                reference
            } else {
                format!("{reference} {base}")
            };
        }
        let len_hint = match kind {
            Kind::Array(n) | Kind::Typed(n) => n,
            _ => 0,
        };
        self.reduce(cx, o, output, &base, &braces, extras, recurse, len_hint)
    }

    fn entries(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        kind: Kind,
        keys: Local<'s, JsObject>,
        picked: &[u32],
        recurse: usize,
    ) -> JsResult<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        match kind {
            Kind::Array(len) => self.array_items(cx, o, len, recurse, &mut out)?,
            Kind::Typed(len) => {
                let shown = len.min(MAX_ARRAY);
                for i in 0..shown {
                    let v = cx.get_index(o, i)?;
                    let s = primitive(cx, v)?;
                    out.push(s);
                }
                if len > shown {
                    let rest = len - shown;
                    out.push(format!(
                        "... {rest} more item{}",
                        if rest > 1 { "s" } else { "" }
                    ));
                }
            }
            Kind::Map | Kind::Set => {
                let class = if matches!(kind, Kind::Map) {
                    ObjectClass::Map
                } else {
                    ObjectClass::Set
                };
                let mut cur = cx.collection_cursor(o, class)?;
                self.indentation += 2;
                let mut n = 0u64;
                while let Some((key, value)) = cx.collection_next(&mut cur) {
                    if n >= MAX_ARRAY {
                        break;
                    }
                    let ks = self.value(cx, key, recurse)?;
                    if class == ObjectClass::Map {
                        let vs = self.value(cx, value, recurse)?;
                        out.push(format!("{ks} => {vs}"));
                    } else {
                        out.push(ks);
                    }
                    n += 1;
                }
                self.indentation -= 2;
            }
            Kind::Promise => match cx.promise_state(o)? {
                PromiseState::Pending => out.push("<pending>".to_string()),
                state => {
                    let v = cx.promise_result(o)?;
                    self.indentation += 2;
                    let s = self.value(cx, v, recurse);
                    self.indentation -= 2;
                    let s = s?;
                    out.push(if state == PromiseState::Rejected {
                        format!("<rejected> {s}")
                    } else {
                        s
                    });
                }
            },
            Kind::Plain => {}
        }
        for at in picked {
            let s = self.property(cx, o, keys, *at, recurse)?;
            out.push(s);
        }
        Ok(out)
    }

    /// node's `reduceToSingleString` (compact 3).
    #[expect(
        clippy::too_many_arguments,
        reason = "node's reduceToSingleString inputs"
    )]
    fn reduce(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        output: Vec<String>,
        base: &str,
        braces: &(String, String),
        extras: Extras,
        recurse: usize,
        len_hint: u64,
    ) -> JsResult<String> {
        let entries = output.len();
        let output = if extras == Extras::Array && entries > 6 {
            self.group(cx, o, output, len_hint)?
        } else {
            output
        };
        let base_sp = if base.is_empty() {
            String::new()
        } else {
            format!("{base} ")
        };
        if self.current_depth.saturating_sub(recurse) < COMPACT && entries == output.len() {
            let start = output.len()
                + self.indentation
                + braces.0.chars().count()
                + base.chars().count()
                + 10;
            if below_break_length(&output, start, base) {
                let joined = output.join(", ");
                if !joined.contains('\n') {
                    return Ok(format!("{base_sp}{} {joined} {}", braces.0, braces.1));
                }
            }
        }
        let ind = format!("\n{}", " ".repeat(self.indentation));
        let sep = format!(",{ind}  ");
        Ok(format!(
            "{base_sp}{}{ind}  {}{ind}{}",
            braces.0,
            output.join(&sep),
            braces.1
        ))
    }

    /// node's `groupArrayElements`: more than 6 short items go into columns.
    fn group(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        output: Vec<String>,
        len_hint: u64,
    ) -> JsResult<Vec<String>> {
        let mut total = 0usize;
        let mut max_len = 0usize;
        let more = len_hint > MAX_ARRAY && output.len() > MAX_ARRAY as usize;
        let out_len = if more { output.len() - 1 } else { output.len() };
        let sep_space = 2usize;
        let data_len: Vec<usize> = output
            .iter()
            .take(out_len)
            .map(|s| s.chars().count())
            .collect::<Vec<usize>>();
        for len in &data_len {
            total += len + sep_space;
            max_len = max_len.max(*len);
        }
        let actual_max = max_len + sep_space;
        if actual_max * 3 + self.indentation < BREAK_LENGTH
            && (total as f64 / actual_max as f64 > 5.0 || max_len <= 6)
        {
            let approx_char_heights = 2.5f64;
            let average_bias = (actual_max as f64 - total as f64 / output.len() as f64).sqrt();
            let biased_max = (actual_max as f64 - 3.0 - average_bias).max(1.0);
            let columns = ((approx_char_heights * biased_max * out_len as f64).sqrt() / biased_max)
                .round()
                .min(((BREAK_LENGTH - self.indentation) / actual_max) as f64)
                .min((COMPACT * 4) as f64)
                .min(15.0);
            let columns = if columns.is_nan() {
                0
            } else {
                columns as usize
            };
            if columns <= 1 {
                return Ok(output);
            }
            let mut max_line: Vec<usize> = Vec::with_capacity(columns);
            for i in 0..columns {
                let mut line = 0usize;
                let mut j = i;
                while j < out_len {
                    line = line.max(data_len.get(j).copied().unwrap_or(0));
                    j += columns;
                }
                max_line.push(line + sep_space);
            }
            // Numbers and bigints go to the right; any other item puts all to the left.
            let mut pad_start = true;
            for i in 0..output.len() {
                let v = cx.get_index(o, i as u64)?;
                let t = cx.type_of(v);
                if t != "number" && t != "bigint" {
                    pad_start = false;
                    break;
                }
            }
            let mut tmp: Vec<String> = Vec::new();
            let mut i = 0;
            while i < out_len {
                let max = (i + columns).min(out_len);
                let mut line = String::new();
                for j in i..max - 1 {
                    let cell = format!("{}, ", output.get(j).map_or("", String::as_str));
                    let w = max_line.get(j - i).copied().unwrap_or(0);
                    line.push_str(&pad(&cell, w, pad_start));
                }
                let last = output.get(max - 1).map_or("", String::as_str);
                if pad_start {
                    let w = max_line.get(max - 1 - i).copied().unwrap_or(0) - sep_space;
                    line.push_str(&pad(last, w, true));
                } else {
                    line.push_str(last);
                }
                tmp.push(line);
                i += columns;
            }
            if more && let Some(last) = output.last() {
                tmp.push(last.clone());
            }
            return Ok(tmp);
        }
        Ok(output)
    }
}

/// `s` padded with spaces to `width` characters, at the start or the end.
fn pad(s: &str, width: usize, start: bool) -> String {
    let n = s.chars().count();
    if n >= width {
        return s.to_string();
    }
    let fill = " ".repeat(width - n);
    if start {
        format!("{fill}{s}")
    } else {
        format!("{s}{fill}")
    }
}

/// What [`Inspector::entries`] lists before the own keys.
#[derive(Clone, Copy)]
enum Kind {
    Array(u64),
    Typed(u64),
    Map,
    Set,
    Promise,
    Plain,
}

/// A primitive as node prints it inside an object.
fn primitive<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    if let Some(s) = v.as_string() {
        let t = cx.to_rust_string(s)?;
        return Ok(quote(&t));
    }
    if let Some(s) = v.as_symbol() {
        let d = cx.descriptive_string(s)?;
        return cx.to_rust_string(d);
    }
    if v.is_number() {
        return number_text(cx, v);
    }
    if cx.type_of(v) == "bigint" {
        return Ok(format!("{}n", cx.to_rust_string(v)?));
    }
    cx.to_rust_string(v)
}

/// node's `getFunctionBase`: `[Function: f]`, `[AsyncFunction: f]`, `[class A extends B]`.
fn function_base<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s, JsObject>,
    ctor: Option<&str>,
) -> JsResult<String> {
    let name = cx.get(f, "name")?;
    let name = match name.as_string() {
        Some(s) => cx.to_rust_string(s)?,
        None => String::new(),
    };
    let src = match cx.function_source_text(f)? {
        Some(s) => cx.to_rust_string(s)?,
        None => String::new(),
    };
    if src.starts_with("class") && src.ends_with('}') {
        let mut base = if name.is_empty() {
            "[class (anonymous)".to_string()
        } else {
            format!("[class {name}")
        };
        if let Some(p) = cx.get_prototype_of(f)?.as_object() {
            let sup = cx.get(p, "name")?;
            if let Some(s) = sup.as_string() {
                let s = cx.to_rust_string(s)?;
                if !s.is_empty() {
                    base.push_str(&format!(" extends {s}"));
                }
            }
        }
        base.push(']');
        return Ok(base);
    }
    let ty = ctor
        .filter(|c| {
            matches!(
                *c,
                "AsyncFunction" | "GeneratorFunction" | "AsyncGeneratorFunction"
            )
        })
        .unwrap_or("Function");
    let mut base = format!("[{ty}");
    if ctor.is_none() {
        base.push_str(" (null prototype)");
    }
    if name.is_empty() {
        base.push_str(" (anonymous)");
    } else {
        base.push_str(&format!(": {name}"));
    }
    base.push(']');
    if let Some(c) = ctor
        && c != ty
    {
        base.push_str(&format!(" {c}"));
    }
    Ok(base)
}

/// A date as `toISOString()`, or `Invalid Date`.
fn date_text<'s>(cx: &mut Cx<'s>, d: Local<'s, JsObject>) -> JsResult<String> {
    let f = cx.get(d, "getTime")?;
    let t = if f.is_callable() {
        cx.call(f, d, &[])?.as_number().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    };
    if t.is_nan() {
        return Ok("Invalid Date".to_string());
    }
    let iso = cx.get(d, "toISOString")?;
    let s = cx.call(iso, d, &[])?;
    cx.to_rust_string(s)
}

/// An error: its `stack` (as a string), or `[Name: message]` if it has no frames.
fn error_text<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<String> {
    let stack = cx.get(e, "stack")?;
    let text = match stack.as_string() {
        Some(s) if !cx.to_rust_string(s)?.is_empty() => cx.to_rust_string(s)?,
        _ => {
            let name = cx.get(e, "name")?;
            let name = if name.is_undefined() {
                "Error".to_string()
            } else {
                cx.to_rust_string(name)?
            };
            let msg = cx.get(e, "message")?;
            let msg = if msg.is_undefined() {
                String::new()
            } else {
                cx.to_rust_string(msg)?
            };
            if msg.is_empty() {
                name
            } else {
                format!("{name}: {msg}")
            }
        }
    };
    Ok(if text.contains("\n    at") {
        text
    } else {
        format!("[{text}]")
    })
}
