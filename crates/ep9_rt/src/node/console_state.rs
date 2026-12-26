//! The methods of `console` that keep a state (`group`, `count`, `time`), and `table` and `trace`
//! (node's `lib/internal/console/constructor.js` and `lib/internal/cli_table.js`).
//!
//! ```text
//! State (Rust data of the runtime, rule G-1)
//!   indent   the spaces of the open groups: `console::write_line` puts them before every line
//!   counts   label -> count            timers   label -> start
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Instant;

use ep9_vm::{Args, Cx, HostFn, JsResult, Local, ObjectClass};

use super::console::{STDERR, STDOUT, colored, format_with, write_line};
use super::inspect::{self, Options};
use super::shared;

/// The spaces that one group adds (node's `groupIndentation`).
const GROUP: usize = 2;

/// The state of the console of a runtime.
#[derive(Default)]
pub(crate) struct State {
    /// The spaces before each line.
    pub(super) indent: Cell<usize>,
    counts: RefCell<HashMap<String, u64>>,
    timers: RefCell<HashMap<String, Instant>>,
}

/// The methods, for `object_of`.
pub(super) const METHODS: [(&str, u32, HostFn); 12] = [
    ("time", 0, time),
    ("timeEnd", 0, time_end),
    ("timeLog", 0, time_log),
    ("trace", 0, trace),
    ("clear", 0, clear),
    ("count", 0, count),
    ("countReset", 0, count_reset),
    ("group", 0, group),
    ("groupEnd", 0, group_end),
    ("table", 0, table),
    ("groupCollapsed", 0, group),
    ("timeStamp", 0, time_stamp),
];

/// `console.group(...label)`: writes the label if there is one, then adds 2 spaces.
fn group<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !args.is_empty() {
        let opts = colored(cx, STDOUT, &args, 0, false)?;
        let text = format_with(cx, opts, &args, 0)?;
        write_line(cx, STDOUT, text)?;
    }
    crate::inspect::console(cx, &args, 0);
    let rt = shared(cx)?;
    let indent = &rt.console.indent;
    indent.set(indent.get().saturating_add(GROUP).min(1000));
    Ok(Local::undefined())
}

/// `console.groupEnd()`.
fn group_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    crate::inspect::console(cx, &args, 0);
    let rt = shared(cx)?;
    let indent = &rt.console.indent;
    indent.set(indent.get().saturating_sub(GROUP));
    Ok(Local::undefined())
}

/// `console.clear()`: clears the terminal; nothing if stdout is none.
fn clear<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    super::stdio::clear(cx)?;
    Ok(Local::undefined())
}

/// `console.timeStamp()`: for an inspector only, as in node.
fn time_stamp<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// The label argument: `default` for undefined, else its string.
fn label<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<String> {
    let v = args.get(0);
    if v.is_undefined() {
        return Ok("default".into());
    }
    cx.to_rust_string(v)
}

/// `process.emitWarning(text)`.
fn warn(cx: &mut Cx<'_>, text: &str) -> JsResult<()> {
    let g = cx.global();
    let process = cx.get(g, "process")?;
    let emit = cx.get_v(process, "emitWarning")?;
    let text = cx.new_string(text)?;
    cx.call(emit, process, &[text.into()])?;
    Ok(())
}

/// `console.count(label)`.
fn count<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    let rt = shared(cx)?;
    let n = {
        let mut counts = rt.console.counts.borrow_mut();
        let n = counts.entry(label.clone()).or_insert(0);
        *n += 1;
        *n
    };
    let text = format!("{label}: {n}");
    crate::inspect::console_text(cx, "count", &text);
    write_line(cx, STDOUT, text)?;
    Ok(Local::undefined())
}

/// `console.countReset(label)`.
fn count_reset<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    let known = shared(cx)?.console.counts.borrow_mut().remove(&label);
    if known.is_none() {
        warn(cx, &format!("Count for '{label}' does not exist"))?;
    }
    Ok(Local::undefined())
}

/// `console.time(label)`.
fn time<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    let rt = shared(cx)?;
    if rt.console.timers.borrow().contains_key(&label) {
        warn(
            cx,
            &format!("Label '{label}' already exists for console.time()"),
        )?;
        return Ok(Local::undefined());
    }
    rt.console.timers.borrow_mut().insert(label, Instant::now());
    Ok(Local::undefined())
}

/// `console.timeEnd(label)`.
fn time_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    let start = shared(cx)?.console.timers.borrow_mut().remove(&label);
    write_time(cx, &label, start, "timeEnd", String::new())
}

/// `console.timeLog(label, ...data)`.
fn time_log<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    let start = shared(cx)?.console.timers.borrow().get(&label).copied();
    let mut data = String::new();
    if start.is_some() && args.len() > 1 {
        data = format!(" {}", format_with(cx, None, &args, 1)?);
    }
    write_time(cx, &label, start, "timeLog", data)
}

/// `label: 1.234ms`, then `data`; a warning if the timer does not run.
fn write_time<'s>(
    cx: &mut Cx<'s>,
    label: &str,
    start: Option<Instant>,
    method: &str,
    data: String,
) -> JsResult<Local<'s>> {
    match start {
        Some(t) => {
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            let text = format!("{label}: {}{data}", time_text(ms));
            crate::inspect::console_text(cx, method, &text);
            write_line(cx, STDOUT, text)?;
        }
        None => warn(
            cx,
            &format!("No such label '{label}' for console.{method}()"),
        )?,
    }
    Ok(Local::undefined())
}

/// node's `formatTime`: `12.345ms`, `1.500s`, `1:02.345 (m:ss.mmm)`, `1:02:03.456 (h:mm:ss.mmm)`.
fn time_text(ms: f64) -> String {
    if ms < 1000.0 {
        // (`Number(ms.toFixed(3))`: no zeros at the end)
        let text = format!("{ms:.3}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        return format!("{text}ms");
    }
    let seconds = ms / 1000.0;
    if seconds < 60.0 {
        return format!("{seconds:.3}s");
    }
    let total = ms.round() as u64;
    let (h, m) = (total / 3_600_000, total / 60_000 - total / 3_600_000 * 60);
    let (s, rest) = (
        total / 1000 - total / 60_000 * 60,
        total - total / 1000 * 1000,
    );
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{rest:03} (h:mm:ss.mmm)")
    } else {
        format!("{m}:{s:02}.{rest:03} (m:ss.mmm)")
    }
}

/// `console.trace(...data)`: `Trace: data` and the frames of the caller, to stderr.
fn trace<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let opts = colored(cx, STDERR, &args, 0, false)?;
    let message = format_with(cx, opts, &args, 0)?;
    // The frames: an error made by a host function has the JS frames from its caller down (as in
    // `Error.captureStackTrace`: the prototype gives no name).
    let proto = cx.new_object_with_proto(Local::null());
    let e = cx.new_error_object(proto, None);
    let stack = cx.get(e, "stack")?;
    let stack = cx.to_rust_string(stack)?;
    let mut text = match message.is_empty() {
        true => "Trace".to_string(),
        false => format!("Trace: {message}"),
    };
    if let Some((_, frames)) = stack.split_once('\n') {
        text.push('\n');
        text.push_str(frames);
    }
    write_line(cx, STDERR, text)?;
    crate::inspect::console(cx, &args, 0);
    Ok(Local::undefined())
}

// ---- table ----------------------------------------------------------------------------------

/// A column: its head and its cells; a cell that is absent is empty.
struct Column {
    head: String,
    cells: Vec<String>,
}

impl Column {
    fn new(head: &str, cells: Vec<String>) -> Column {
        Column {
            head: head.into(),
            cells,
        }
    }

    /// Sets the cell of the row `i`; the rows before it that are absent stay empty.
    fn set(&mut self, i: usize, text: String) {
        while self.cells.len() < i {
            self.cells.push(String::new());
        }
        if self.cells.len() == i {
            self.cells.push(text);
        }
    }
}

/// `console.table(data, properties)`.
fn table<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, properties) = (args.get(0), args.get(1));
    if !properties.is_undefined() && !cx.is_array_or_throw(properties)? {
        return Err(super::arg_type_error(cx, "properties", "Array", properties));
    }
    let Some(o) = data.as_object().filter(|_| !data.is_callable()) else {
        let text = format_with(cx, None, &args, 0)?;
        // (only the first argument: node logs `tabularData`)
        let text = match args.len() {
            0 | 1 => text,
            _ => match data.as_string() {
                Some(s) => cx.to_rust_string(s)?,
                None => inspect::inspect(cx, data, 2)?,
            },
        };
        write_line(cx, STDOUT, text)?;
        crate::inspect::console(cx, &args, 0);
        return Ok(Local::undefined());
    };
    let class = cx.object_class(o);
    let columns = match class {
        Some(class @ (ObjectClass::Map | ObjectClass::Set)) => {
            let (mut index, mut keys, mut values) = (Vec::new(), Vec::new(), Vec::new());
            let mut cur = cx.collection_cursor(o, class)?;
            while let Some((key, value)) = cx.collection_next(&mut cur) {
                index.push(index.len().to_string());
                keys.push(cell(cx, key)?);
                if class == ObjectClass::Map {
                    values.push(cell(cx, value)?);
                }
            }
            let index = Column::new("(iteration index)", index);
            match class {
                ObjectClass::Map => vec![
                    index,
                    Column::new("Key", keys),
                    Column::new("Values", values),
                ],
                _ => vec![index, Column::new("Values", keys)],
            }
        }
        _ => rows(cx, o.into(), properties)?,
    };
    write_line(cx, STDOUT, draw(&columns))?;
    crate::inspect::console(cx, &args, 0);
    Ok(Local::undefined())
}

/// The columns of an object whose own keys are the rows.
fn rows<'s>(cx: &mut Cx<'s>, o: Local<'s>, properties: Local<'s>) -> JsResult<Vec<Column>> {
    let index = keys(cx, o)?;
    // (with no row, node reads no name)
    let picked = match properties.is_undefined() {
        true => None,
        false if index.is_empty() => None,
        false => Some(names(cx, properties)?),
    };
    let mut columns: Vec<Column> = Vec::new();
    let mut values = Column::new("Values", Vec::new());
    let mut has_values = false;
    for (i, key) in index.iter().enumerate() {
        let item = cx.get_v(o, key.as_str())?;
        let row = item.as_object();
        if row.is_none() && picked.is_none() {
            has_values = true;
            values.set(i, cell(cx, item)?);
            continue;
        }
        let fields = match &picked {
            Some(names) => names.clone(),
            None => keys(cx, item)?,
        };
        for field in fields {
            // (with `properties`, a row that is no object has empty cells)
            let text = match row {
                Some(row) if cx.get_own_property(row, field.as_str())?.is_some() => {
                    let v = cx.get(row, field.as_str())?;
                    cell(cx, v)?
                }
                _ => String::new(),
            };
            match columns.iter_mut().find(|c| c.head == field) {
                Some(c) => c.set(i, text),
                None => {
                    let mut c = Column::new(&field, Vec::new());
                    c.set(i, text);
                    columns.push(c);
                }
            }
        }
    }
    // The order of the keys of an object: the array indices first, in ascending order.
    let number = |c: &Column| {
        c.head
            .parse::<u32>()
            .ok()
            .filter(|n| *n < u32::MAX && n.to_string() == c.head)
    };
    columns.sort_by_key(|c| number(c).map_or((1, 0), |n| (0, n)));
    if has_values {
        columns.push(values);
    }
    columns.insert(0, Column::new("(index)", index));
    Ok(columns)
}

/// `Object.keys(v)`.
fn keys<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<String>> {
    let f = inspect::primordial(cx, "ObjectKeys")?;
    let list = cx.call(f, Local::undefined(), &[v])?;
    names(cx, list)
}

/// The elements of the array `list` as strings, with no symbol (node's columns are the string
/// keys of an object).
fn names<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Vec<String>> {
    let Some(list) = list.as_object() else {
        return Ok(Vec::new());
    };
    let len = cx.get(list, "length")?.as_number().unwrap_or(0.0) as u64;
    let mut out = Vec::new();
    for i in 0..len {
        let v = cx.get_index(list, i)?;
        let key: Local<'s> = cx.to_property_key(v)?.into();
        if !key.is_symbol() {
            out.push(cx.to_rust_string(key)?);
        }
    }
    Ok(out)
}

/// The text of a cell: node's `inspect(v, { depth, maxArrayLength: 3, breakLength: Infinity })`,
/// where an object that is no array and has more than 2 keys shows only its type.
fn cell<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let mut depth = 0;
    let list = cx.is_array(v) || cx.typed_array_element(v).is_some();
    if v.is_object() && !v.is_callable() && !list && keys(cx, v)?.len() > 2 {
        depth = -1;
    }
    let opts = cx.new_object();
    cx.create_data_property_or_throw(opts, "depth", Local::int32(depth))?;
    cx.create_data_property_or_throw(opts, "maxArrayLength", Local::int32(3))?;
    cx.create_data_property_or_throw(opts, "breakLength", Local::number(f64::INFINITY))?;
    if super::stdio::colors(cx, STDOUT, false)? {
        cx.create_data_property_or_throw(opts, "colors", Local::boolean(true))?;
    }
    let o = Options::from_call(cx, 2, opts.into(), Local::undefined(), Local::undefined())?;
    inspect::inspect_with(cx, v, &o)
}

/// The box of `columns`.
fn draw(columns: &[Column]) -> String {
    let widths: Vec<usize> = columns
        .iter()
        .map(|c| {
            let cells = c.cells.iter().map(|t| width(t));
            cells.chain([width(&c.head)]).max().unwrap_or(0) + 2
        })
        .collect();
    let line = |left: &str, middle: &str, right: &str| {
        let parts: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
        format!("{left}{}{right}", parts.join(middle))
    };
    let row = |text: &dyn Fn(&Column) -> &str| {
        let mut out = String::from("│");
        for (c, w) in columns.iter().zip(&widths) {
            let t = text(c);
            let pad = w.saturating_sub(width(t) + 1);
            out.push_str(&format!(" {t}{}│", " ".repeat(pad)));
        }
        out
    };
    let mut lines = vec![
        line("┌", "┬", "┐"),
        row(&|c| c.head.as_str()),
        line("├", "┼", "┤"),
    ];
    let count = columns.iter().map(|c| c.cells.len()).max().unwrap_or(0);
    for i in 0..count {
        lines.push(row(&|c| c.cells.get(i).map_or("", String::as_str)));
    }
    lines.push(line("└", "┴", "┘"));
    lines.join("\n")
}

/// The columns that `text` takes in a terminal (node's `getStringWidth`: 2 for a wide character,
/// 0 for a combining one).
fn width(text: &str) -> usize {
    // (a color, `ESC [ 33 m`, has no width)
    let mut color = false;
    let seen = text.chars().filter(|c| {
        let hidden = color || *c == '\u{1b}';
        color = hidden && *c != 'm';
        !hidden
    });
    seen.map(|c| char_width(u32::from(c))).sum()
}

fn char_width(c: u32) -> usize {
    match c {
        0..=0x1f | 0x7f..=0x9f | 0x300..=0x36f | 0x200b..=0x200f | 0x20d0..=0x20ff => 0,
        0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0xe0100..=0xe01ef => 0,
        0x1100..=0x115f | 0x2329 | 0x232a | 0x2e80..=0x3247 if c != 0x303f => 2,
        0x3250..=0x4dbf | 0x4e00..=0xa4c6 | 0xa960..=0xa97c | 0xac00..=0xd7a3 => 2,
        0xf900..=0xfaff | 0xfe10..=0xfe19 | 0xfe30..=0xfe6b | 0xff01..=0xff60 => 2,
        0xffe0..=0xffe6 | 0x1b000..=0x1b001 | 0x1f200..=0x1f251 => 2,
        0x1f300..=0x1f64f | 0x1f900..=0x1f9ff | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::time_text;

    #[test]
    fn times_are_written_as_node_writes_them() {
        for (ms, text) in [
            (0.1234, "0.123ms"),
            (5.0, "5ms"),
            (999.5, "999.5ms"),
            (1500.0, "1.500s"),
            (62_345.0, "1:02.345 (m:ss.mmm)"),
            (3_723_456.0, "1:02:03.456 (h:mm:ss.mmm)"),
        ] {
            assert_eq!(time_text(ms), text);
        }
    }

    #[test]
    fn a_color_has_no_width() {
        assert_eq!(super::width("\u{1b}[33m1200\u{1b}[39m"), 4);
        assert_eq!(super::width("m\u{4e00}"), 3);
    }
}
