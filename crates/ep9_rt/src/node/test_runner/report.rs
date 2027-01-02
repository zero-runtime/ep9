//! The texts of the reporters, and the file of `--test-rerun-failures` (node's
//! `lib/internal/test_runner/reporter/`).
//!
//! | Reporter | Form |
//! |---|---|
//! | `spec`, `lcov` | a class on `Transform`, here |
//! | `tap`, `dot`, `junit` | the loop in `lib/test_reporters.ts` ([`super::lib`]); `step_fn` gives the texts for one event |
//! | the one for a parent process | the loop there; `wire.rs` makes the bytes |

use std::fmt::Write as _;
use std::rc::Rc;

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, Local, ObjectClass};

use super::config::{Config, number_text};
use super::harness::relative;
use super::tree::{self, J, Kind, Loc, Test, why};
use super::{
    Data, Item, V, at, calls, caught, data, func, is_text, item, length, none, object, push, show,
    text_of,
};
use crate::node::inspect;

// ---- colors -----------------------------------------------------------------------------------------------

/// node's `lib/internal/util/colors.js`: all texts are empty without colors.
#[derive(Clone, Copy)]
struct Colors(bool);

impl Colors {
    /// Colors as `stream` of the process can show them.
    fn of(cx: &mut Cx<'_>, stream: &str) -> JsResult<Colors> {
        let process = item(cx, Item::Process)?;
        let stream = calls::read(cx, process, stream)?;
        crate::node::util::should_colorize(cx, process, stream).map(Colors)
    }

    fn pick(self, code: &'static str) -> &'static str {
        if self.0 { code } else { "" }
    }

    fn red(self) -> &'static str {
        self.pick("\u{1b}[31m")
    }

    fn green(self) -> &'static str {
        self.pick("\u{1b}[32m")
    }

    fn yellow(self) -> &'static str {
        self.pick("\u{1b}[33m")
    }

    fn blue(self) -> &'static str {
        self.pick("\u{1b}[34m")
    }

    fn gray(self) -> &'static str {
        self.pick("\u{1b}[90m")
    }

    fn white(self) -> &'static str {
        self.pick("\u{1b}[39m")
    }

    fn reset(self) -> &'static str {
        self.pick("\u{1b}[0m")
    }

    /// `reporterColorMap[name]`.
    fn named(self, name: &str) -> Option<&'static str> {
        Some(match name {
            "test:fail" | "error" => self.red(),
            "test:pass" => self.green(),
            "test:diagnostic" | "test:log" | "info" => self.blue(),
            "warn" => self.yellow(),
            _ => return None,
        })
    }
}

/// Whether the texts for `stdout` or `stderr` get colors (`shouldColorizeTestFiles`).
pub(super) fn colors_files(cx: &mut Cx<'_>, config: &Config) -> JsResult<bool> {
    for to in &config.destinations {
        if matches!(to.as_str(), "stdout" | "stderr") && Colors::of(cx, to)?.0 {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---- texts of all reporters -------------------------------------------------------------------------------

/// `inspectWithNoCustomRetry(v, { colors, breakLength: Infinity })`.
fn shown<'s>(cx: &mut Cx<'s>, v: V<'s>, colors: bool) -> JsResult<String> {
    let options = object(
        cx,
        &[
            ("colors", Local::boolean(colors)),
            ("breakLength", Local::number(f64::INFINITY)),
        ],
    )?;
    let first = inspect_with(cx, v, options);
    if let Ok(text) = caught(cx, first)? {
        return Ok(text);
    }
    calls::add(cx, options, "customInspect", Local::boolean(false))?;
    inspect_with(cx, v, options)
}

fn inspect_with<'s>(cx: &mut Cx<'s>, v: V<'s>, options: Local<'s, JsObject>) -> JsResult<String> {
    let mut o = inspect::Options::defaults(cx)?;
    o.apply(cx, options.into())?;
    o.finish();
    inspect::inspect_with(cx, v, &o)
}

/// `o?.name`.
fn member<'s>(cx: &mut Cx<'s>, o: V<'s>, name: &str) -> JsResult<V<'s>> {
    match o.is_undefined_or_null() {
        true => Ok(none()),
        false => calls::read(cx, o, name),
    }
}

fn nesting<'s>(cx: &mut Cx<'s>, data: V<'s>) -> JsResult<usize> {
    let n = calls::read(cx, data, "nesting")?;
    Ok(n.as_number().map_or(0, |n| n.clamp(0.0, 1e6) as usize))
}

/// `typeof v === 'string' && v.length ? v : otherwise`.
fn text_or<'s>(cx: &mut Cx<'s>, v: V<'s>, otherwise: &str) -> JsResult<String> {
    let text = text_of(cx, v)?.filter(|t| !t.is_empty());
    Ok(text.unwrap_or_else(|| otherwise.to_owned()))
}

/// The lines of a text, whose ends are `\n` or `\r\n`.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n')
        .scan(text.matches('\n').count(), |left, line| {
            let has_end = *left > 0;
            *left = left.saturating_sub(1);
            Some(if has_end {
                line.strip_suffix('\r').unwrap_or(line)
            } else {
                line
            })
        })
}

/// node's `formatError(error, indent)`.
fn error_text<'s>(cx: &mut Cx<'s>, error: V<'s>, indent: &str) -> JsResult<String> {
    let code = member(cx, error, "code")?;
    let error = match is_text(cx, code, "ERR_TEST_FAILURE")? {
        true => calls::read(cx, error, "cause")?,
        false => error,
    };
    let colors = Colors::of(cx, "stdout")?.0;
    let text = shown(cx, error, colors)?;
    let all: Vec<&str> = lines(&text).collect();
    Ok(format!(
        "\n{indent}  {}\n",
        all.join(&format!("\n{indent}  "))
    ))
}

/// node's `formatTestReport(type, data, showErrorDetails, prefix, indent)`.
fn test_text<'s>(
    cx: &mut Cx<'s>,
    colors: Colors,
    kind: &str,
    data: V<'s>,
    with_error: bool,
    (prefix, indent): (&str, &str),
) -> JsResult<String> {
    let mut color = colors.named(kind).unwrap_or(colors.white());
    let mut symbol = match kind {
        "test:fail" => "\u{2716} ",
        "test:pass" => "\u{2714} ",
        _ => " ",
    };
    let (gray, white) = (colors.gray(), colors.white());
    let name = calls::read(cx, data, "name")?;
    let mut title = show(cx, name)?;
    let details = calls::read(cx, data, "details")?;
    let time = member(cx, details, "duration_ms")?;
    if cx.to_boolean(time) {
        let time = show(cx, time)?;
        let _ = write!(title, " {gray}({time}ms){white}");
    }
    let on = member(cx, details, "passed_on_attempt")?;
    if !on.is_undefined() {
        let on = show(cx, on)?;
        let _ = write!(title, " {gray}(passed on attempt {on}){white}");
    }
    let [skip, todo, expected] = directives(cx, data)?;
    if !skip.is_undefined() {
        let _ = write!(title, " # {}", text_or(cx, skip, "SKIP")?);
        color = gray;
        symbol = "\u{fe63} ";
    } else if !todo.is_undefined() {
        let _ = write!(title, " # {}", text_or(cx, todo, "TODO")?);
        if kind == "test:fail" {
            color = colors.yellow();
            symbol = "\u{26a0} ";
        }
    } else if !expected.is_undefined() {
        title.push_str(" # EXPECTED FAILURE");
    }
    let mut error = String::new();
    if with_error {
        let e = member(cx, details, "error")?;
        if cx.to_boolean(e) {
            error = error_text(cx, e, indent)?;
        }
    }
    Ok(format!(
        "{prefix}{indent}{color}{symbol}{title}{white}{error}"
    ))
}

fn directives<'s>(cx: &mut Cx<'s>, data: V<'s>) -> JsResult<[V<'s>; 3]> {
    Ok([
        calls::read(cx, data, "skip")?,
        calls::read(cx, data, "todo")?,
        calls::read(cx, data, "expectFailure")?,
    ])
}

/// `${file}:${line}:${column}` of an event.
fn place<'s>(cx: &mut Cx<'s>, data: V<'s>, file: &str) -> JsResult<String> {
    let (line, column) = (
        calls::read(cx, data, "line")?,
        calls::read(cx, data, "column")?,
    );
    Ok(format!("{file}:{}:{}", show(cx, line)?, show(cx, column)?))
}

// ---- the loops of lib/test_reporters.ts -------------------------------------------------------------------

/// The items of the state of `tap`, `dot` and `junit`.
#[derive(Clone, Copy)]
#[repr(u8)]
enum S {
    Kind,
    /// `dot`: what the line holds, and how much it can hold.
    Count,
    Columns,
    Failed,
    Notes,
    /// `junit`: the test that is open, and those at the top.
    Open,
    Roots,
    Count_,
}

fn host_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/reporters");
    t.method("begin", 1, begin);
    t.method("step", 2, step_fn);
    t.method("end", 1, end);
    t.method("message", 1, super::wire::message_fn);
}

/// The object that `lib/test_reporters.ts` gets.
pub(super) fn host<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let o = cx.new_object();
    cx.define_host_members(o, host_table, none())?;
    Ok(o.into())
}

fn begin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = Data::new::<{ S::Count_ as usize }>(cx);
    s.put(cx, S::Kind as u64, args.get(0))?;
    s.put(cx, S::Count as u64, Local::int32(0))?;
    let columns = line_length(cx)?;
    s.put(cx, S::Columns as u64, Local::number(columns))?;
    for place in [S::Failed, S::Notes, S::Roots] {
        let list = cx.new_record(&[]);
        s.put(cx, place as u64, list)?;
    }
    Ok(s.value())
}

fn state_of<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<Data<'s>> {
    Data::from(v).ok_or_else(|| super::broken(cx))
}

fn list_of<'s>(cx: &mut Cx<'s>, all: &[String]) -> JsResult<V<'s>> {
    Ok(calls::texts(cx, &mut all.iter().map(String::as_str))?.into())
}

fn step_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = state_of(cx, args.get(0))?;
    let event = args.get(1);
    let (kind, data) = (
        calls::read(cx, event, "type")?,
        calls::read(cx, event, "data")?,
    );
    let kind = show(cx, kind)?;
    let reporter = s.item(cx, S::Kind as u64);
    let texts = match show(cx, reporter)?.as_str() {
        "dot" => dot_step(cx, s, &kind, data)?,
        "junit" => {
            junit_step(cx, s, &kind, data)?;
            Vec::new()
        }
        _ => tap_step(cx, &kind, data)?,
    };
    list_of(cx, &texts)
}

fn end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = state_of(cx, args.get(0))?;
    let reporter = s.item(cx, S::Kind as u64);
    let texts = match is_text(cx, reporter, "dot")? {
        true => dot_end(cx, s)?,
        false => junit_end(cx, s)?,
    };
    list_of(cx, &texts)
}

// ---- dot --------------------------------------------------------------------------------------------------

/// `MathMax(process.stdout.columns ?? 20, 20)`.
fn line_length(cx: &mut Cx<'_>) -> JsResult<f64> {
    let process = item(cx, Item::Process)?;
    let out = calls::read(cx, process, "stdout")?;
    let n = calls::read(cx, out, "columns")?;
    Ok(n.as_number().unwrap_or(20.0).max(20.0))
}

fn dot_step<'s>(cx: &mut Cx<'s>, s: Data<'s>, kind: &str, data: V<'s>) -> JsResult<Vec<String>> {
    let mut out = Vec::new();
    match kind {
        "test:pass" | "test:fail" => {
            let c = Colors::of(cx, "stderr")?;
            let (color, sign) = match kind {
                "test:pass" => (c.green(), '.'),
                _ => {
                    let failed = s.item(cx, S::Failed as u64);
                    push(cx, failed, data)?;
                    (c.red(), 'X')
                }
            };
            out.push(format!("{color}{sign}{}", c.reset()));
            let n = s.item(cx, S::Count as u64).as_number().unwrap_or(0.0) + 1.0;
            let is_full = s.item(cx, S::Columns as u64).as_number() == Some(n);
            s.put(
                cx,
                S::Count as u64,
                Local::number(if is_full { 0.0 } else { n }),
            )?;
            if is_full {
                out.push("\n".to_owned());
                // (the terminal can have another size now)
                let columns = line_length(cx)?;
                s.put(cx, S::Columns as u64, Local::number(columns))?;
            }
        }
        "test:diagnostic" => {
            let level = calls::read(cx, data, "level")?;
            if is_text(cx, level, "error")? {
                let notes = s.item(cx, S::Notes as u64);
                push(cx, notes, data)?;
            }
        }
        _ => {}
    }
    Ok(out)
}

fn dot_end<'s>(cx: &mut Cx<'s>, s: Data<'s>) -> JsResult<Vec<String>> {
    let c = Colors::of(cx, "stderr")?;
    let mut out = vec!["\n".to_owned()];
    let notes = s.item(cx, S::Notes as u64);
    for i in 0..length(cx, notes) {
        let note = at(cx, notes, i)?;
        let message = calls::read(cx, note, "message")?;
        let message = show(cx, message)?;
        out.push(format!("{}\u{2139} {message}{}\n", c.red(), c.white()));
    }
    let failed = s.item(cx, S::Failed as u64);
    let n = length(cx, failed);
    if n > 0 {
        out.push(format!("\n{}Failed tests:{}\n\n", c.red(), c.white()));
    }
    for i in 0..n {
        let data = at(cx, failed, i)?;
        out.push(test_text(cx, c, "test:fail", data, true, ("", ""))?);
    }
    Ok(out)
}

// ---- tap --------------------------------------------------------------------------------------------------

fn tap_indent(n: usize) -> String {
    "    ".repeat(n)
}

/// node's `tapEscape`: the signs come first, so the `\` of an escape is doubled too.
fn tap_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{8}' => out.push_str("\\\\b"),
            '\u{c}' => out.push_str("\\\\f"),
            '\t' => out.push_str("\\\\t"),
            '\n' => out.push_str("\\\\n"),
            '\r' => out.push_str("\\\\r"),
            '\u{b}' => out.push_str("\\\\v"),
            '\\' => out.push_str("\\\\"),
            '#' => out.push_str("\\#"),
            c => out.push(c),
        }
    }
    out
}

fn tap_step<'s>(cx: &mut Cx<'s>, kind: &str, data: V<'s>) -> JsResult<Vec<String>> {
    let mut out = Vec::new();
    match kind {
        "test:fail" | "test:pass" => {
            let n = nesting(cx, data)?;
            let failed = kind == "test:fail";
            out.push(tap_test(cx, data, n, if failed { "not ok" } else { "ok" })?);
            let file = calls::read(cx, data, "file")?;
            let place = match failed && cx.to_boolean(file) {
                true => {
                    let file = show(cx, file)?;
                    Some(place(cx, data, &file)?)
                }
                false => None,
            };
            let details = calls::read(cx, data, "details")?;
            out.push(tap_details(cx, n, details, place)?);
        }
        "test:plan" => {
            let n = nesting(cx, data)?;
            let count = calls::read(cx, data, "count")?;
            out.push(format!("{}1..{}\n", tap_indent(n), show(cx, count)?));
        }
        "test:start" => {
            let n = nesting(cx, data)?;
            let name = calls::read(cx, data, "name")?;
            let name = tap_escape(&show(cx, name)?);
            out.push(format!("{}# Subtest: {name}\n", tap_indent(n)));
        }
        "test:stderr" | "test:stdout" => {
            let message = calls::read(cx, data, "message")?;
            let message = show(cx, message)?;
            for line in lines(&message).filter(|l| !l.is_empty()) {
                out.push(format!("# {}\n", tap_escape(line)));
            }
        }
        "test:diagnostic" | "test:log" => {
            let n = nesting(cx, data)?;
            let message = calls::read(cx, data, "message")?;
            let message = tap_escape(&show(cx, message)?);
            out.push(format!("{}# {message}\n", tap_indent(n)));
        }
        "test:interrupted" => {
            let tests = calls::read(cx, data, "tests")?;
            for i in 0..length(cx, tests) {
                let test = at(cx, tests, i)?;
                let name = calls::read(cx, test, "name")?;
                let mut text = format!("Interrupted while running: {}", show(cx, name)?);
                let file = calls::read(cx, test, "file")?;
                if cx.to_boolean(file) {
                    let file = show(cx, file)?;
                    let _ = write!(text, " at {}", place(cx, test, &file)?);
                }
                out.push(format!("# {}\n", tap_escape(&text)));
            }
        }
        _ => {}
    }
    Ok(out)
}

/// node's `reportTest`.
fn tap_test<'s>(cx: &mut Cx<'s>, data: V<'s>, n: usize, status: &str) -> JsResult<String> {
    let number = calls::read(cx, data, "testNumber")?;
    let mut line = format!("{}{status} {}", tap_indent(n), show(cx, number)?);
    let name = calls::read(cx, data, "name")?;
    if cx.to_boolean(name) {
        let _ = write!(line, " - {}", tap_escape(&show(cx, name)?));
    }
    let [skip, todo, expected] = directives(cx, data)?;
    let (word, v) = if !skip.is_undefined() {
        ("SKIP", skip)
    } else if !todo.is_undefined() {
        ("TODO", todo)
    } else if !expected.is_undefined() {
        ("EXPECTED FAILURE", expected)
    } else {
        ("", none())
    };
    if !word.is_empty() {
        let _ = write!(line, " # {word}");
        if let Some(text) = text_of(cx, v)?.filter(|t| !t.is_empty() || word.len() > 4) {
            let _ = write!(line, " {}", tap_escape(&text));
        }
    }
    line.push('\n');
    Ok(line)
}

/// node's `reportDetails`.
fn tap_details<'s>(
    cx: &mut Cx<'s>,
    n: usize,
    details: V<'s>,
    place: Option<String>,
) -> JsResult<String> {
    let indent = tap_indent(n);
    let mut out = format!("{indent}  ---\n");
    let time = member(cx, details, "duration_ms")?;
    yaml(cx, &mut out, &indent, Some("duration_ms"), time, None)?;
    let kind = member(cx, details, "type")?;
    yaml(cx, &mut out, &indent, Some("type"), kind, None)?;
    if let Some(place) = place {
        let place = calls::text(cx, &place)?;
        yaml(cx, &mut out, &indent, Some("location"), place, None)?;
    }
    let error = member(cx, details, "error")?;
    let seen = cx.new_collection(Local::null(), ObjectClass::Set);
    yaml(cx, &mut out, &indent, None, error, Some(seen))?;
    let _ = writeln!(out, "{indent}  ...");
    Ok(out)
}

/// `internal/util`'s `isError`.
fn is_error<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<bool> {
    if cx.is_error(v) {
        return Ok(true);
    }
    let error = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let mut o = v.as_object();
    while let Some(now) = o {
        cx.poll_interrupt()?;
        let proto = cx.get_prototype_of(now)?;
        if proto.is_same_bits(&error) {
            return Ok(true);
        }
        o = proto.as_object();
    }
    Ok(false)
}

fn is_assertion<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<bool> {
    match v.as_object().filter(|_| !v.is_callable()) {
        Some(o) => Ok(cx.has_property(o, "expected")? && cx.has_property(o, "actual")?),
        None => Ok(false),
    }
}

/// node's `jsToYaml(indent, name, value, seen)`.
fn yaml<'s>(
    cx: &mut Cx<'s>,
    out: &mut String,
    indent: &str,
    name: Option<&str>,
    v: V<'s>,
    seen: Option<Local<'s, JsObject>>,
) -> JsResult<()> {
    cx.check_native_stack()?;
    if v.is_undefined() {
        return Ok(());
    }
    let prefix = format!("{indent}  {}:", name.unwrap_or("null"));
    if v.is_null() {
        let _ = writeln!(out, "{prefix} ~");
        return Ok(());
    }
    let Some(o) = v.as_object().filter(|_| !v.is_callable()) else {
        if let Some(text) = text_of(cx, v)?
            && text.contains('\n')
        {
            let _ = writeln!(out, "{prefix} |-");
            for line in lines(&text) {
                let _ = writeln!(out, "{indent}    {line}");
            }
            return Ok(());
        }
        let text = shown(cx, v, false)?;
        let _ = writeln!(out, "{prefix} {text}");
        return Ok(());
    };
    let Some(seen) = seen else {
        return Ok(());
    };
    cx.collection_set(seen, ObjectClass::Set, v, v)?;
    let error = is_error(cx, v)?;
    let mut inner = indent.to_owned();
    if name.is_some() {
        out.push_str(&prefix);
        if cx.object_class(o) == Some(ObjectClass::Date) {
            let proto = cx.intrinsic(IntrinsicId::DatePrototype);
            let f = cx.get(proto, "toISOString")?;
            let text = calls::call(cx, f, v, &[])?;
            let _ = write!(out, " {}", show(cx, text)?);
        }
        out.push('\n');
        inner.push_str("  ");
    }
    let (keys, values) = members(cx, o)?;
    for (i, key) in (0u64..).zip(keys) {
        if error && matches!(key.as_str(), "cause" | "code") {
            continue;
        }
        let one = at(cx, values, i)?;
        if cx.collection_has(seen, ObjectClass::Set, one)? {
            let _ = writeln!(out, "{inner}  {key}: <Circular>");
            continue;
        }
        yaml(cx, out, &inner, Some(&key), one, Some(seen))?;
    }
    match error {
        true => yaml_error(cx, out, indent, v, seen),
        false => Ok(()),
    }
}

/// `Object.entries(o)`: the keys, and a list of the values.
fn members<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<(Vec<String>, V<'s>)> {
    let keys = cx.own_property_keys(o)?;
    let list = cx.new_record(&[]);
    let mut all = Vec::new();
    for i in 0..length(cx, keys.into()) {
        let key = at(cx, keys.into(), i)?;
        let Some(name) = text_of(cx, key)? else {
            continue;
        };
        let key = cx.to_property_key(key)?;
        let own = cx.get_own_property(o, key)?;
        if own.is_some_and(|d| d.enumerable == Some(true)) {
            let v = cx.get(o, key)?;
            push(cx, list.into(), v)?;
            all.push(name);
        }
    }
    Ok((all, list.into()))
}

/// The part of `jsToYaml` for an error.
fn yaml_error<'s>(
    cx: &mut Cx<'s>,
    out: &mut String,
    indent: &str,
    e: V<'s>,
    seen: Local<'s, JsObject>,
) -> JsResult<()> {
    let cause = calls::read(cx, e, "cause")?;
    let mut code = calls::read(cx, e, "code")?;
    let kind = calls::read(cx, e, "failureType")?;
    let mut message = calls::read(cx, e, "message")?;
    if message.is_undefined_or_null() {
        message = calls::text(cx, "<unknown error>")?;
    }
    let mut expected = calls::read(cx, e, "expected")?;
    let mut actual = calls::read(cx, e, "actual")?;
    let mut operator = calls::read(cx, e, "operator")?;
    let mut stack = calls::read(cx, e, "stack")?;
    let mut name = calls::read(cx, e, "name")?;
    let mut assertion = is_assertion(cx, e)?;
    let kind = text_of(cx, kind)?;
    let unwraps = [
        why::CODE,
        why::HOOK,
        "uncaughtException",
        "unhandledRejection",
    ];
    if is_text(cx, code, "ERR_TEST_FAILURE")? && kind.is_some_and(|k| unwraps.contains(&&*k)) {
        for (place, member_name) in [
            (&mut stack, "stack"),
            (&mut code, "code"),
            (&mut name, "name"),
            (&mut message, "message"),
        ] {
            let v = member(cx, cause, member_name)?;
            if !v.is_undefined_or_null() {
                *place = v;
            }
        }
        if is_assertion(cx, cause)? {
            expected = calls::read(cx, cause, "expected")?;
            actual = calls::read(cx, cause, "actual")?;
            let v = calls::read(cx, cause, "operator")?;
            if !v.is_undefined_or_null() {
                operator = v;
            }
            assertion = true;
        }
    }
    yaml(cx, out, indent, Some("error"), message, Some(seen))?;
    if cx.to_boolean(code) {
        yaml(cx, out, indent, Some("code"), code, Some(seen))?;
    }
    if cx.to_boolean(name) && !is_text(cx, name, "Error")? {
        yaml(cx, out, indent, Some("name"), name, Some(seen))?;
    }
    if assertion {
        // (copies: what one value names does not count for the other)
        for (name, v) in [("expected", expected), ("actual", actual)] {
            let copy = cx.new_collection(Local::null(), ObjectClass::Set);
            let mut cursor = cx.collection_cursor(seen, ObjectClass::Set)?;
            while let Some((key, _)) = cx.collection_next(&mut cursor) {
                cx.collection_set(copy, ObjectClass::Set, key, key)?;
            }
            yaml(cx, out, indent, Some(name), v, Some(copy))?;
        }
        if cx.to_boolean(operator) {
            yaml(cx, out, indent, Some("operator"), operator, Some(seen))?;
        }
    }
    let Some(stack) = text_of(cx, stack)? else {
        return Ok(());
    };
    let frames: Vec<&str> = lines(&stack)
        .filter_map(|l| l.strip_prefix("    at "))
        .filter(|l| !l.is_empty())
        .collect();
    if !frames.is_empty() {
        let between = format!("\n{indent}    ");
        let _ = writeln!(out, "{indent}  stack: |-{between}{}", frames.join(&between));
    }
    Ok(())
}

// ---- junit ------------------------------------------------------------------------------------------------

/// The items of the record of a test or a comment. The attributes are a list: key, value, key, value.
#[derive(Clone, Copy)]
#[repr(u8)]
enum X {
    Tag,
    Name,
    Nesting,
    Parent,
    Children,
    Attrs,
    Comment,
    /// The text in a `failure`.
    Text,
    /// The count of its failures, its skipped tests: for the suite above.
    Failures,
    Skipped,
    Count,
}

fn new_element<'s>(cx: &mut Cx<'s>, tag: &str, n: usize) -> JsResult<Data<'s>> {
    let x = Data::new::<{ X::Count as usize }>(cx);
    let tag = calls::text(cx, tag)?;
    x.put(cx, X::Tag as u64, tag)?;
    x.put(cx, X::Nesting as u64, Local::number(n as f64))?;
    for place in [X::Children, X::Attrs] {
        let list = cx.new_record(&[]);
        x.put(cx, place as u64, list)?;
    }
    Ok(x)
}

fn attr<'s>(cx: &mut Cx<'s>, x: Data<'s>, key: &str, v: V<'s>) -> JsResult<()> {
    let list = x.item(cx, X::Attrs as u64);
    let key = calls::text(cx, key)?;
    push(cx, list, key)?;
    push(cx, list, v)
}

fn junit_open<'s>(cx: &mut Cx<'s>, s: Data<'s>, name: V<'s>, n: usize) -> JsResult<Data<'s>> {
    let x = new_element(cx, "", n)?;
    x.put(cx, X::Name as u64, name)?;
    attr(cx, x, "name", name)?;
    let above = s.item(cx, S::Open as u64);
    x.put(cx, X::Parent as u64, above)?;
    let list = match Data::from(above) {
        Some(above) => above.item(cx, X::Children as u64),
        None => s.item(cx, S::Roots as u64),
    };
    push(cx, list, x.value())?;
    s.put(cx, S::Open as u64, x.value())?;
    Ok(x)
}

fn junit_step<'s>(cx: &mut Cx<'s>, s: Data<'s>, kind: &str, data: V<'s>) -> JsResult<()> {
    match kind {
        "test:start" => {
            let (name, n) = (calls::read(cx, data, "name")?, nesting(cx, data)?);
            junit_open(cx, s, name, n).map(drop)
        }
        "test:pass" | "test:fail" => junit_test(cx, s, kind == "test:fail", data),
        "test:diagnostic" | "test:log" => {
            let n = nesting(cx, data)?;
            let message = calls::read(cx, data, "message")?;
            let x = new_element(cx, "", n)?;
            x.put(cx, X::Comment as u64, message)?;
            let open = s.item(cx, S::Open as u64);
            let list = match Data::from(open) {
                Some(open) => open.item(cx, X::Children as u64),
                None => s.item(cx, S::Roots as u64),
            };
            push(cx, list, x.value())
        }
        _ => Ok(()),
    }
}

fn junit_test<'s>(cx: &mut Cx<'s>, s: Data<'s>, failed: bool, data: V<'s>) -> JsResult<()> {
    let (name, n) = (calls::read(cx, data, "name")?, nesting(cx, data)?);
    let mut open = Data::from(s.item(cx, S::Open as u64));
    if open.is_none() {
        let root = calls::text(cx, "root")?;
        open = Some(junit_open(cx, s, root, 0)?);
    }
    let Some(mut x) = open else {
        return Ok(());
    };
    let own = (x.item(cx, X::Name as u64), x.item(cx, X::Nesting as u64));
    let is_own = cx.is_strictly_equal(own.0, name) && own.1.as_number() == Some(n as f64);
    if !is_own {
        x = junit_open(cx, s, name, n)?;
    }
    let above = x.item(cx, X::Parent as u64);
    s.put(cx, S::Open as u64, above)?;
    let details = calls::read(cx, data, "details")?;
    let ms = calls::read(cx, details, "duration_ms")?;
    let ms = cx.to_number(ms)?;
    let time = fixed(cx, ms / 1000.0, 6)?;
    attr(cx, x, "time", time)?;
    let children = x.item(cx, X::Children as u64);
    let (mut tests, mut failures, mut skipped) = (0, 0, 0);
    for i in 0..length(cx, children) {
        let Some(child) = Data::from(at(cx, children, i)?) else {
            continue;
        };
        tests += u32::from(child.item(cx, X::Comment as u64).is_undefined());
        failures += u32::from(child.item(cx, X::Failures as u64).as_bool() == Some(true));
        skipped += u32::from(child.item(cx, X::Skipped as u64).as_bool() == Some(true));
    }
    let number = |n: u32| Local::number(f64::from(n));
    if tests > 0 {
        let tag = calls::text(cx, "testsuite")?;
        x.put(cx, X::Tag as u64, tag)?;
        for (key, n) in [
            ("disabled", 0),
            ("errors", 0),
            ("tests", tests),
            ("failures", failures),
            ("skipped", skipped),
        ] {
            attr(cx, x, key, number(n))?;
        }
        let at = suite_time(cx, ms)?;
        attr(cx, x, "timestamp", at)?;
        let host = super::call_of(cx, "node:os", "hostname", &[])?;
        attr(cx, x, "hostname", host)?;
        x.put(cx, X::Failures as u64, Local::boolean(failures > 0))?;
        return x.put(cx, X::Skipped as u64, Local::boolean(skipped > 0));
    }
    let tag = calls::text(cx, "testcase")?;
    x.put(cx, X::Tag as u64, tag)?;
    let mut class = calls::read(cx, data, "classname")?;
    if class.is_undefined_or_null() {
        class = calls::text(cx, "test")?;
    }
    attr(cx, x, "classname", class)?;
    let file = calls::read(cx, data, "file")?;
    if cx.to_boolean(file) {
        attr(cx, x, "file", file)?;
    }
    for (word, key) in [("skipped", "skip"), ("todo", "todo")] {
        let message = calls::read(cx, data, key)?;
        if cx.to_boolean(message) {
            let child = new_element(cx, "skipped", n + 1)?;
            let word = calls::text(cx, word)?;
            attr(cx, child, "type", word)?;
            attr(cx, child, "message", message)?;
            push(cx, children, child.value())?;
            x.put(cx, X::Skipped as u64, Local::boolean(true))?;
        }
    }
    if failed {
        let error = member(cx, details, "error")?;
        let mut kind = member(cx, error, "failureType")?;
        if !cx.to_boolean(kind) {
            kind = member(cx, error, "code")?;
        }
        let message = member(cx, error, "message")?;
        let text = match error.is_undefined_or_null() {
            true => String::new(),
            false => show(cx, message)?,
        };
        let child = new_element(cx, "failure", n + 1)?;
        attr(cx, child, "type", kind)?;
        let short = calls::text(cx, text.trim())?;
        attr(cx, child, "message", short)?;
        let all = shown(cx, error, false)?;
        let all = calls::text(cx, &all)?;
        child.put(cx, X::Text as u64, all)?;
        push(cx, children, child.value())?;
        let text = calls::text(cx, &text)?;
        attr(cx, x, "failure", text)?;
        x.put(cx, X::Failures as u64, Local::boolean(true))?;
    }
    Ok(())
}

/// `n.toFixed(digits)`.
fn fixed<'s>(cx: &mut Cx<'s>, n: f64, digits: i32) -> JsResult<V<'s>> {
    let proto = cx.intrinsic(IntrinsicId::NumberPrototype);
    let f = cx.get(proto, "toFixed")?;
    calls::call(cx, f, Local::number(n), &[Local::int32(digits)])
}

/// `new Date(DateNow() - ms).toISOString()`: a suite tells of its start when its first test is over.
fn suite_time<'s>(cx: &mut Cx<'s>, ms: f64) -> JsResult<V<'s>> {
    let class = cx.intrinsic(IntrinsicId::Date);
    let now = cx.get(class, "now")?;
    let now = calls::call(cx, now, class.into(), &[])?;
    let at = now.as_number().unwrap_or(0.0) - ms;
    let date = calls::construct(cx, class.into(), &[Local::number(at)])?;
    let proto = cx.intrinsic(IntrinsicId::DatePrototype);
    let f = cx.get(proto, "toISOString")?;
    calls::call(cx, f, date, &[])
}

/// `&` that is no `&#1;`, and `<`.
fn xml_content(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        match c {
            '&' => {
                let rest = text.get(i + 1..).unwrap_or_default();
                let digits = rest.strip_prefix('#').map(|r| {
                    let n = r.bytes().take_while(u8::is_ascii_digit).count();
                    (1..=7).contains(&n) && r.as_bytes().get(n) == Some(&b';')
                });
                out.push_str(if digits == Some(true) { "&" } else { "&amp;" });
            }
            '<' => out.push_str("&lt;"),
            c => out.push(c),
        }
    }
    out
}

fn xml_attribute(text: &str) -> String {
    xml_content(text)
        .replace('\n', "&#10;")
        .replace('"', "&quot;")
}

fn junit_end<'s>(cx: &mut Cx<'s>, s: Data<'s>) -> JsResult<Vec<String>> {
    let roots = s.item(cx, S::Roots as u64);
    let mut out = Vec::new();
    for i in 0..length(cx, roots) {
        let mut text = String::new();
        let one = at(cx, roots, i)?;
        xml(cx, &mut text, one)?;
        out.push(text);
    }
    out.push("</testsuites>\n".to_owned());
    Ok(out)
}

/// node's `treeToXML`.
fn xml<'s>(cx: &mut Cx<'s>, out: &mut String, x: V<'s>) -> JsResult<()> {
    cx.check_native_stack()?;
    let Some(x) = Data::from(x) else {
        return Ok(());
    };
    let n = x.item(cx, X::Nesting as u64).as_number().unwrap_or(0.0) as usize;
    let indent = "\t".repeat(n + 1);
    let comment = x.item(cx, X::Comment as u64);
    if !comment.is_undefined_or_null() {
        let text = show(cx, comment)?.replace("--", "&#45;&#45;");
        let _ = writeln!(out, "{indent}<!-- {text} -->");
        return Ok(());
    }
    let tag = x.item(cx, X::Tag as u64);
    // (a test that never ended has no tag in node too)
    let tag = text_of(cx, tag)?.filter(|t| !t.is_empty());
    let tag = tag.unwrap_or_else(|| "undefined".to_owned());
    let attrs = x.item(cx, X::Attrs as u64);
    let mut all = Vec::new();
    for i in (0..length(cx, attrs)).step_by(2) {
        let (key, v) = (at(cx, attrs, i)?, at(cx, attrs, i + 1)?);
        let v = match v.as_symbol() {
            Some(symbol) => cx.descriptive_string(symbol)?.into(),
            None => v,
        };
        let v = xml_attribute(&show(cx, v)?);
        all.push(format!("{}=\"{v}\"", show(cx, key)?));
    }
    let _ = write!(out, "{indent}<{tag} {}", all.join(" "));
    let children = x.item(cx, X::Children as u64);
    let text = x.item(cx, X::Text as u64);
    if length(cx, children) == 0 && text.is_undefined() {
        out.push_str("/>\n");
        return Ok(());
    }
    out.push_str(">\n");
    if !text.is_undefined() {
        let _ = writeln!(out, "{}", xml_content(&show(cx, text)?));
    }
    for i in 0..length(cx, children) {
        let child = at(cx, children, i)?;
        xml(cx, out, child)?;
    }
    let _ = writeln!(out, "{indent}</{tag}>");
    Ok(())
}

// ---- spec -------------------------------------------------------------------------------------------------

/// The items of the state of a `SpecReporter`.
#[derive(Clone, Copy)]
#[repr(u8)]
enum P {
    /// The `test:start` events with no end yet, the last one first.
    Stack,
    Failed,
    Cwd,
    Colors,
    Count,
}

fn spec_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/reporter/spec");
    t.class("SpecReporter", 0, new_spec_reporter);
    t.method("_transform", 3, spec_transform);
    t.method("_flush", 1, spec_flush);
}

fn lcov_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/reporter/lcov");
    t.class("LcovReporter", 1, new_lcov_reporter);
    t.method("_transform", 3, lcov_transform);
}

fn reporter_class<'s>(cx: &mut Cx<'s>, place: Item, table: fn(&mut HostTable)) -> JsResult<V<'s>> {
    let d = data(cx)?;
    let made = d.item(cx, place);
    if !made.is_undefined() {
        return Ok(made);
    }
    let stream = super::module(cx, "node:stream")?;
    let parent = calls::read(cx, stream, "Transform")?.as_function();
    let class = cx.new_host_class(table, d.value(), parent)?;
    d.put(cx, place, class)?;
    Ok(class.into())
}

/// `new SpecReporter()`.
pub(super) fn new_spec<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let class = reporter_class(cx, Item::Spec, spec_table)?;
    calls::construct(cx, class, &[])
}

/// `new LcovReporter(options)`.
pub(super) fn new_lcov<'s>(cx: &mut Cx<'s>, options: V<'s>) -> JsResult<V<'s>> {
    let class = reporter_class(cx, Item::Lcov, lcov_table)?;
    calls::construct(cx, class, &[options])
}

fn new_spec_reporter<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let options = object(cx, &[("writableObjectMode", Local::boolean(true))])?;
    let o = cx.construct_super(args.callee(), &[options.into()], new_target)?;
    let state = Data::new::<{ P::Count as usize }>(cx);
    for place in [P::Stack, P::Failed] {
        let list = cx.new_record(&[]);
        state.put(cx, place as u64, list)?;
    }
    let cwd = super::cwd(cx)?;
    let cwd = calls::text(cx, &cwd)?;
    state.put(cx, P::Cwd as u64, cwd)?;
    let colors = Colors::of(cx, "stderr")?.0;
    state.put(cx, P::Colors as u64, Local::boolean(colors))?;
    let id = Data::of(cx, &args)?.key(cx, Item::Id)?;
    cx.private_define(o, id, state.value());
    Ok(o.into())
}

fn spec_state<'s>(cx: &mut Cx<'s>, this: V<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
    let id = Data::of(cx, args)?.key(cx, Item::Id)?;
    match cx.private_get(this, id).and_then(Data::from) {
        Some(state) => Ok(state),
        None => Err(calls::type_error(
            cx,
            "Receiver must be an instance of class SpecReporter",
        )),
    }
}

fn spec_transform<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = spec_state(cx, this, &args)?;
    let (event, callback) = (args.get(0), args.get(2));
    let (kind, data) = (
        calls::read(cx, event, "type")?,
        calls::read(cx, event, "data")?,
    );
    let kind = show(cx, kind)?;
    let text = match spec_event(cx, s, &kind, data)? {
        Some(text) => calls::text(cx, &text)?,
        None => none(),
    };
    calls::call(cx, callback, none(), &[Local::null(), text])?;
    Ok(none())
}

fn spec_flush<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = spec_state(cx, this, &args)?;
    let text = spec_failed(cx, s)?;
    let text = calls::text(cx, &text)?;
    calls::call(cx, args.get(0), none(), &[Local::null(), text])?;
    Ok(none())
}

/// node's `#handleEvent`.
fn spec_event<'s>(
    cx: &mut Cx<'s>,
    s: Data<'s>,
    kind: &str,
    data: V<'s>,
) -> JsResult<Option<String>> {
    let c = Colors(s.item(cx, P::Colors as u64).as_bool() == Some(true));
    let indent = |n: usize| "  ".repeat(n);
    Ok(Some(match kind {
        "test:fail" | "test:pass" => {
            if kind == "test:fail" {
                let details = calls::read(cx, data, "details")?;
                let error = member(cx, details, "error")?;
                let why = member(cx, error, "failureType")?;
                if !is_text(cx, why, why::SUBTESTS)? {
                    let failed = s.item(cx, P::Failed as u64);
                    push(cx, failed, data)?;
                }
            }
            // The first one of the stack is the start of this test; the others are those above it.
            let stack = s.item(cx, P::Stack as u64);
            let mut prefix = String::new();
            for i in 1..length(cx, stack) {
                let above = at(cx, stack, i)?;
                let n = nesting(cx, above)?;
                let name = calls::read(cx, above, "name")?;
                let line = format!("{}\u{25b6} {}\n", indent(n), show(cx, name)?);
                prefix.insert_str(0, &line);
            }
            let empty = cx.new_record(&[]);
            s.put(cx, P::Stack as u64, empty)?;
            let own = indent(nesting(cx, data)?);
            let mut text = test_text(cx, c, kind, data, false, (&prefix, &own))?;
            text.push('\n');
            text
        }
        "test:start" => {
            let stack = s.item(cx, P::Stack as u64);
            let new = cx.new_record(&[data]);
            for i in 0..length(cx, stack) {
                let one = at(cx, stack, i)?;
                push(cx, new.into(), one)?;
            }
            s.put(cx, P::Stack as u64, new)?;
            return Ok(None);
        }
        "test:stderr" | "test:stdout" => {
            let message = calls::read(cx, data, "message")?;
            show(cx, message)?
        }
        "test:diagnostic" | "test:log" => {
            let level = calls::read(cx, data, "level")?;
            let level = text_of(cx, level)?.unwrap_or_default();
            let color = c.named(&level).or(c.named(kind)).unwrap_or_default();
            let n = nesting(cx, data)?;
            let message = calls::read(cx, data, "message")?;
            let message = show(cx, message)?;
            format!("{color}{}\u{2139} {message}{}\n", indent(n), c.white())
        }
        "test:summary" => {
            // (the summary of a file has its name)
            if !calls::read(cx, data, "file")?.is_undefined() {
                return Ok(None);
            }
            spec_failed(cx, s)?
        }
        "test:interrupted" => {
            let tests = calls::read(cx, data, "tests")?;
            let n = length(cx, tests);
            if n == 0 {
                return Ok(Some(String::new()));
            }
            let mut all = vec![format!(
                "\n{}Interrupted while running:{}\n",
                c.yellow(),
                c.white()
            )];
            for i in 0..n {
                let test = at(cx, tests, i)?;
                let name = calls::read(cx, test, "name")?;
                let deep = indent(nesting(cx, test)?);
                let mut line = format!("{deep}\u{26a0} {}", show(cx, name)?);
                if let Some(place) = spec_place(cx, s, test)? {
                    let _ = write!(line, " {}({place}){}", c.gray(), c.white());
                }
                all.push(line);
            }
            all.join("\n") + "\n"
        }
        _ => return Ok(None),
    }))
}

/// The place of a test, seen from the directory of the start.
fn spec_place<'s>(cx: &mut Cx<'s>, s: Data<'s>, test: V<'s>) -> JsResult<Option<String>> {
    let file = calls::read(cx, test, "file")?;
    if !cx.to_boolean(file) {
        return Ok(None);
    }
    let cwd = s.item(cx, P::Cwd as u64);
    let (cwd, file) = (show(cx, cwd)?, show(cx, file)?);
    let file = relative(cx, &cwd, &file)?;
    place(cx, test, &file).map(Some)
}

/// node's `#formatFailedTestResults`.
fn spec_failed<'s>(cx: &mut Cx<'s>, s: Data<'s>) -> JsResult<String> {
    let c = Colors(s.item(cx, P::Colors as u64).as_bool() == Some(true));
    let failed = s.item(cx, P::Failed as u64);
    let n = length(cx, failed);
    if n == 0 {
        return Ok(String::new());
    }
    let mut all = vec![format!(
        "\n{}\u{2716} failing tests:{}\n",
        c.red(),
        c.white()
    )];
    for i in 0..n {
        let test = at(cx, failed, i)?;
        let text = test_text(cx, c, "test:fail", test, true, ("", ""))?;
        if let Some(place) = spec_place(cx, s, test)? {
            all.push(format!("test at {place}"));
        }
        all.push(text);
    }
    let empty = cx.new_record(&[]);
    s.put(cx, P::Failed as u64, empty)?;
    Ok(all.join("\n"))
}

// ---- lcov -------------------------------------------------------------------------------------------------

fn new_lcov_reporter<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let options = object(cx, &[])?;
    if let Some(given) = args.get(0).as_object() {
        inspect::copy_data_properties(cx, options, given)?;
    }
    calls::add(cx, options, "writableObjectMode", Local::boolean(true))?;
    let o = cx.construct_super(args.callee(), &[options.into()], new_target)?;
    Ok(o.into())
}

fn lcov_transform<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (event, callback) = (args.get(0), args.get(2));
    let kind = calls::read(cx, event, "type")?;
    if !is_text(cx, kind, "test:coverage")? {
        return calls::call(cx, callback, none(), &[Local::null()]);
    }
    let text = lcov_text(cx, event);
    match caught(cx, text)? {
        Ok(text) => {
            let text = calls::text(cx, &text)?;
            calls::call(cx, callback, none(), &[Local::null(), text])
        }
        Err(e) => calls::call(cx, callback, none(), &[e]),
    }
}

/// The LCOV form of a coverage event. (ep9 makes no such event; a program can write one.)
fn lcov_text<'s>(cx: &mut Cx<'s>, event: V<'s>) -> JsResult<String> {
    let data = calls::read(cx, event, "data")?;
    let summary = calls::read(cx, data, "summary")?;
    let dir = calls::read(cx, summary, "workingDirectory")?;
    let dir = show(cx, dir)?;
    let files = calls::read(cx, summary, "files")?;
    let mut out = String::from("TN:\n");
    let text = |cx: &mut Cx<'s>, o: V<'s>, name: &str| -> JsResult<String> {
        let v = calls::read(cx, o, name)?;
        show(cx, v)
    };
    for i in 0..length(cx, files) {
        let file = at(cx, files, i)?;
        let path = text(cx, file, "path")?;
        let _ = writeln!(out, "SF:{}", relative(cx, &dir, &path)?);
        let functions = calls::read(cx, file, "functions")?;
        let mut counts = String::new();
        for j in 0..length(cx, functions) {
            let f = at(cx, functions, j)?;
            let name = calls::read(cx, f, "name")?;
            let name = match cx.to_boolean(name) {
                true => show(cx, name)?,
                false => format!("anonymous_{j}"),
            };
            let _ = writeln!(out, "FN:{},{name}", text(cx, f, "line")?);
            let _ = writeln!(counts, "FNDA:{},{name}", text(cx, f, "count")?);
        }
        out.push_str(&counts);
        let _ = writeln!(out, "FNF:{}", text(cx, file, "totalFunctionCount")?);
        let _ = writeln!(out, "FNH:{}", text(cx, file, "coveredFunctionCount")?);
        let branches = calls::read(cx, file, "branches")?;
        for j in 0..length(cx, branches) {
            let b = at(cx, branches, j)?;
            let (line, count) = (text(cx, b, "line")?, text(cx, b, "count")?);
            let _ = writeln!(out, "BRDA:{line},{j},0,{count}");
        }
        let _ = writeln!(out, "BRF:{}", text(cx, file, "totalBranchCount")?);
        let _ = writeln!(out, "BRH:{}", text(cx, file, "coveredBranchCount")?);
        let lines = calls::read(cx, file, "lines")?;
        let mut all = Vec::new();
        for j in 0..length(cx, lines) {
            let line = at(cx, lines, j)?;
            let n = calls::read(cx, line, "line")?;
            all.push((n.as_number().unwrap_or(0.0), text(cx, line, "count")?));
        }
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (line, count) in all {
            let _ = writeln!(out, "DA:{},{count}", number_text(cx, line)?);
        }
        let _ = writeln!(out, "LH:{}", text(cx, file, "coveredLineCount")?);
        let _ = writeln!(out, "LF:{}", text(cx, file, "totalLineCount")?);
        out.push_str("end_of_record\n");
    }
    Ok(out)
}

// ---- --test-rerun-failures --------------------------------------------------------------------------------

/// The items of the state of the file ([`J::Reruns`]): what passed, the count of each place, the test that is open.
#[derive(Clone, Copy)]
#[repr(u8)]
enum R {
    Passed,
    Places,
    Open,
    Count,
}

pub(super) fn json<'s>(cx: &mut Cx<'s>, name: &str, args: &[V<'s>]) -> JsResult<V<'s>> {
    let json = cx.intrinsic(IntrinsicId::Json);
    let f = cx.get(json, name)?;
    calls::call(cx, f, json.into(), args)
}

/// `setupFailureStateFile(rootTest, globalOptions)`.
pub(super) fn begin_reruns(cx: &mut Cx<'_>, root: Test, config: &Rc<Config>) -> JsResult<()> {
    let Some(path) = &config.rerun else {
        return Ok(());
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => calls::text(cx, &text)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => calls::text(cx, "[]")?,
        // (node's `readFileSync` has the words for it)
        Err(_) => {
            let args = [calls::text(cx, path)?, calls::text(cx, "utf8")?];
            super::call_of(cx, "node:fs", "readFileSync", &args)?
        }
    };
    let runs = json(cx, "parse", &[text])?;
    if runs.is_null() {
        let text = format!(
            "Warning: The rerun failures file at {path} is not a valid rerun file. The test runner \
             will not be able to rerun failed tests."
        );
        return super::harness::not_ready(cx, root, &text);
    }
    root.set(cx, J::PreviousRuns, runs)?;
    let context = super::config::env_text(cx, "NODE_TEST_CONTEXT")?;
    if context.is_none_or(|c| c.is_empty()) {
        let r = Data::new::<{ R::Count as usize }>(cx);
        for place in [R::Passed, R::Places] {
            let o = object(cx, &[])?;
            r.put(cx, place as u64, o)?;
        }
        root.set(cx, J::Reruns, r.value())?;
    }
    Ok(())
}

/// `data`, its parent, and the data of the tests in it.
fn open_rerun<'s>(cx: &mut Cx<'s>, r: Data<'s>, data: V<'s>) -> JsResult<Data<'s>> {
    let above = r.item(cx, R::Open as u64);
    let children = cx.new_array();
    let one = cx.new_record(&[data, above, children.into()]);
    if let Some(above) = Data::from(above) {
        let list = above.item(cx, 2_u64);
        push(cx, list, data)?;
    }
    r.put(cx, R::Open as u64, one)?;
    Data::from(one.into()).ok_or_else(|| super::broken(cx))
}

/// An event of the run, for the file.
pub(super) fn note_rerun<'s>(
    cx: &mut Cx<'s>,
    root: Test,
    kind: V<'s>,
    data: V<'s>,
) -> JsResult<()> {
    let Some(r) = Data::from(root.js(cx, J::Reruns)?) else {
        return Ok(());
    };
    let passed = is_text(cx, kind, "test:pass")?;
    if is_text(cx, kind, "test:start")? {
        return open_rerun(cx, r, data).map(drop);
    }
    if !passed && !is_text(cx, kind, "test:fail")? {
        return Ok(());
    }
    let mut open = Data::from(r.item(cx, R::Open as u64));
    if open.is_none() {
        let name = calls::text(cx, "root")?;
        let fields = [("name", name), ("nesting", Local::int32(0))];
        let base = object(cx, &fields)?;
        open = Some(open_rerun(cx, r, base.into())?);
    }
    let Some(mut one) = open else {
        return Ok(());
    };
    let own = one.item(cx, 0_u64);
    let mut is_own = true;
    for name in ["name", "nesting"] {
        let (a, b) = (calls::read(cx, own, name)?, calls::read(cx, data, name)?);
        is_own &= cx.is_strictly_equal(a, b);
    }
    if !is_own {
        one = open_rerun(cx, r, data)?;
    }
    let above = one.item(cx, 1_u64);
    r.put(cx, R::Open as u64, above)?;
    let file = calls::read(cx, data, "file")?;
    let file = show(cx, file)?;
    let config = root.config().unwrap_or_default();
    let file = relative(cx, &config.cwd, &file)?;
    let base = place(cx, data, &file)?;
    let places = r.object(cx, R::Places as u64)?;
    let n = cx.get(places, base.as_str())?;
    let mut id = base.clone();
    let mut next = 1.0;
    if let Some(n) = n.as_number() {
        let _ = write!(id, ":({n})");
        next = n + 1.0;
    }
    calls::add(cx, places, &base, Local::number(next))?;
    if !passed {
        return Ok(());
    }
    let details = calls::read(cx, data, "details")?;
    let mut on = calls::read(cx, details, "passed_on_attempt")?;
    if on.is_undefined_or_null() {
        on = calls::read(cx, details, "attempt")?;
    }
    let name = calls::read(cx, data, "name")?;
    let time = calls::read(cx, details, "duration_ms")?;
    let row = object(
        cx,
        &[
            ("name", name),
            ("children", one.item(cx, 2_u64)),
            ("passed_on_attempt", on),
            ("duration_ms", time),
        ],
    )?;
    let all = r.object(cx, R::Passed as u64)?;
    calls::add(cx, all, &id, row.into())
}

/// Writes the file at the end of the run.
pub(super) fn end_reruns(cx: &mut Cx<'_>, root: Test) -> JsResult<()> {
    let Some(r) = Data::from(root.js(cx, J::Reruns)?) else {
        return Ok(());
    };
    root.set(cx, J::Reruns, none())?;
    let runs = root.js(cx, J::PreviousRuns)?;
    let passed = r.item(cx, R::Passed as u64);
    push(cx, runs, passed)?;
    let text = json(cx, "stringify", &[runs, Local::null(), Local::int32(2)])?;
    let config = root.config().unwrap_or_default();
    let path = calls::text(cx, config.rerun.as_deref().unwrap_or_default())?;
    let utf8 = calls::text(cx, "utf8")?;
    super::call_of(cx, "node:fs", "writeFileSync", &[path, text, utf8])?;
    Ok(())
}

/// The part of node's `Test` that looks into the runs before: a test that passed there runs no more.
pub(super) fn previous_run(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let root = test.root();
    let runs = root.js(cx, J::PreviousRuns)?;
    let Some(loc) = test.get(|n| n.loc.clone()).filter(|_| runs.is_object()) else {
        return Ok(());
    };
    let config = root.config().unwrap_or_default();
    let file = relative(cx, &config.cwd, &loc.file)?;
    let base = format!("{file}:{}:{}", loc.line, loc.column);
    let before = root.harness(|h| {
        let n = h.places.entry(base.clone()).or_insert(0);
        *n += 1;
        *n - 1
    });
    let id = match before {
        0 => base,
        n => format!("{base}:({n})"),
    };
    let attempt = length(cx, runs);
    test.edit(|n| n.attempt = u32::try_from(attempt).ok());
    let Some(last) = attempt.checked_sub(1) else {
        return Ok(());
    };
    let last = at(cx, runs, last)?;
    let old = member(cx, last, &id)?;
    if old.is_undefined_or_null() {
        return Ok(());
    }
    let on = calls::read(cx, old, "passed_on_attempt")?.as_number();
    let ms = calls::read(cx, old, "duration_ms")?.as_number();
    test.edit(|n| {
        n.passed_attempt = on;
        n.replay = ms.map(|ms| (ms * 1_000_000.0).round().max(0.0) as u64);
    });
    let children = calls::read(cx, old, "children")?;
    let parts = cx.new_record(&[test.value(), children]);
    let f = func(cx, replay, parts.into());
    test.set(cx, J::Fn, f)
}

/// The function of such a test: it makes the tests in it again, with their times of before.
fn replay<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    let test = Test::of(parts.item(cx, 0_u64));
    let children = parts.item(cx, 1_u64);
    let is_suite = test.get(|n| n.kind == Kind::Suite);
    let again = |n: &mut tree::Node| {
        let now = tree::now();
        n.start = Some(now);
        n.end = Some(now + n.replay.unwrap_or(0));
    };
    if !is_suite {
        test.edit(again);
    }
    for i in 0..length(cx, children) {
        let child = at(cx, children, i)?;
        let name = calls::read(cx, child, "name")?;
        let file = calls::read(cx, child, "file")?;
        let number = |cx: &mut Cx<'s>, name: &str| -> JsResult<u32> {
            Ok(calls::read(cx, child, name)?.as_number().unwrap_or(0.0) as u32)
        };
        let loc = Loc {
            line: number(cx, "line")?,
            column: number(cx, "column")?,
            file: text_of(cx, file)?.unwrap_or_default(),
        };
        let given = [name, none(), none()];
        let loc = Some(Rc::new(loc));
        let sub = tree::create_subtest(cx, test, Kind::Test, given, None, loc)?;
        sub.edit(again);
        if !is_suite {
            tree::start(cx, sub)?;
        }
    }
    Ok(none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_in_both_ways() {
        let all: Vec<&str> = lines("a\r\nb\n\nc\r").collect();
        assert_eq!(all, ["a", "b", "", "c\r"]);
        assert_eq!(lines("").count(), 1);
    }

    #[test]
    fn xml_keeps_the_numbers_of_signs() {
        assert_eq!(
            xml_content("a&b &#10; &#x1; <"),
            "a&amp;b &#10; &amp;#x1; &lt;"
        );
        assert_eq!(xml_attribute("\"a\n\""), "&quot;a&#10;&quot;");
    }

    #[test]
    fn tap_doubles_the_sign_of_an_escape() {
        assert_eq!(tap_escape("a\tb#\\"), "a\\\\tb\\#\\\\");
    }
}
