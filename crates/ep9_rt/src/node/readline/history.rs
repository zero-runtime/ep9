// Copyright Joyent, Inc. and other Node contributors. MIT, as at the head of `../readline.rs`.
// Ported for ep9 from Node.js lib/internal/repl/history.js and reverseString of
// lib/internal/readline/utils.js (v24.22.1).

//! The class `ReplHistory` of `rl.historyManager`: the lines that the user typed, the newest one first. The list is
//! an Array of the program or a new one, and `rl.history` gives it, so each step here is one on that Array.
//!
//! Not here: `initialize`, which reads and writes the history file of node's REPL.

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsResult, Local};

use super::super::errors::validate;
use super::{It, R, emit, fld, interface, invoke, length_of, read, set_fld, text, units};

const FILE: &str = "node:internal/repl/history";

/// node's default for `historySize`.
const HISTORY_SIZE: i32 = 30;

/// The fields of an object of the class, in the order of node.
const FIELDS: [It; 11] = [
    It::HPath,
    It::HContext,
    It::HTimer,
    It::HWriting,
    It::HPending,
    It::HNoDuplicates,
    It::HHandle,
    It::HFlushing,
    It::HSize,
    It::HHistory,
    It::HIndex,
];

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("ReplHistory", 2, construct);
    t.method("addHistory", 2, add_history);
    t.method("canNavigateToNext", 0, can_go_next);
    t.method("navigateToNext", 1, go_next);
    t.method("canNavigateToPrevious", 0, can_go_previous);
    t.method("navigateToPrevious", 0, go_previous);
    t.getter("size", get::<{ It::HSize as u8 }>);
    t.getter("isFlushing", get::<{ It::HFlushing as u8 }>);
    t.accessor(
        "history",
        get::<{ It::HHistory as u8 }>,
        set::<{ It::HHistory as u8 }>,
    );
    t.accessor(
        "index",
        get::<{ It::HIndex as u8 }>,
        set::<{ It::HIndex as u8 }>,
    );
}

pub(super) fn make_class<'s>(cx: &mut Cx<'s>, r: R<'s>) -> JsResult<()> {
    let class = cx.new_host_class(table, r.value(), None)?;
    r.put(cx, It::History, class)?;
    if let Some(proto) = cx.get(class, "prototype")?.as_object() {
        let mut fields = [(r.key(cx, It::HPath)?, Local::undefined()); FIELDS.len()];
        for (at, field) in fields.iter_mut().zip(FIELDS) {
            at.0 = r.key(cx, field)?;
        }
        let like = cx.new_template(proto, &fields);
        r.put(cx, It::HistoryLike, like)?;
    }
    Ok(())
}

/// Accessors of one field; `I` is its place in the record.
fn get<'s, const I: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let key = r.key_at(cx, usize::from(I))?;
    cx.read_prop(this, key)
}

fn set<'s, const I: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let key = r.key_at(cx, usize::from(I))?;
    cx.write_prop(this, key, args.get(0))?;
    Ok(Local::undefined())
}

/// The options of a history: `size`, `history`, `removeHistoryDuplicates` and `filePath`.
type HistoryOptions<'s> = [Local<'s>; 4];

/// `new ReplHistory(context, options)`.
fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let Some(nt) = nt.as_object() else {
        let text = "Class constructor ReplHistory cannot be invoked without 'new'";
        return Err(cx.throw_type_error(text));
    };
    let options = options_of(cx, r, args.get(1))?;
    let values = values(cx, r, args.get(0), options)?;
    let this = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    for (field, v) in FIELDS.into_iter().zip(values) {
        set_fld(cx, r, this.into(), field, v)?;
    }
    Ok(this.into())
}

fn options_of<'s>(cx: &mut Cx<'s>, r: R<'s>, from: Local<'s>) -> JsResult<HistoryOptions<'s>> {
    // (in the order of node, for the error of an `input` that is null)
    let history = fld(cx, r, from, It::NHistory)?;
    let size = read(cx, from, "size")?;
    let path = read(cx, from, "filePath")?;
    let no_duplicates = fld(cx, r, from, It::NNoDuplicates)?;
    Ok([size, history, no_duplicates, path])
}

/// The checks of the constructor, and the values of [`FIELDS`].
fn values<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    context: Local<'s>,
    [mut size, mut history, no_duplicates, path]: HistoryOptions<'s>,
) -> JsResult<[Local<'s>; 11]> {
    if !history.is_undefined() {
        validate::array(cx, history, "history".into())?;
    }
    if !size.is_undefined() {
        validate::number(cx, size, "size".into(), Some(0.0), None)?;
    }
    let path = match path.as_string() {
        Some(s) => cx.string_trim(s, true, true).into(),
        None => path,
    };
    let no = Local::boolean(false);
    let no_duplicates = match cx.to_boolean(no_duplicates) {
        true => no_duplicates,
        false => no,
    };
    if size.is_undefined_or_null() {
        size = fld(cx, r, context, It::NHistorySize)?;
    }
    if size.is_undefined_or_null() {
        size = Local::int32(HISTORY_SIZE);
    }
    if history.is_undefined_or_null() {
        history = cx.new_array().into();
    }
    let null = Local::null();
    Ok([
        path,
        context,
        null,
        no,
        no,
        no_duplicates,
        null,
        no,
        size,
        history,
        Local::int32(-1),
    ])
}

/// `this.setupHistoryManager(historyOptions ?? input)` of the constructor. `given`: the size, the list, and
/// `removeHistoryDuplicates` of an options object.
pub(super) fn setup<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    given: Option<[Local<'s>; 3]>,
    input: Local<'s>,
) -> JsResult<()> {
    let f = fld(cx, r, this, It::NSetupHistory)?;
    let is_ours = cx.runs_host(f, interface::setup_history_manager);
    let options = match given {
        Some([size, list, no_duplicates]) => {
            if is_ours {
                return set_up(cx, r, this, [size, list, no_duplicates, Local::undefined()]);
            }
            let o = cx.new_object_with_proto(Local::null());
            for (name, v) in [
                ("size", size),
                ("history", list),
                ("removeHistoryDuplicates", no_duplicates),
            ] {
                cx.create_data_property_or_throw(o, name, v)?;
            }
            o.into()
        }
        None if is_ours => return setup_from(cx, r, this, input),
        None => input,
    };
    cx.call(f, this, &[options]).map(drop)
}

/// The steps of `setupHistoryManager(options)`.
pub(super) fn setup_from<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    options: Local<'s>,
) -> JsResult<()> {
    let options = options_of(cx, r, options)?;
    set_up(cx, r, this, options)
}

fn set_up<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    options: HistoryOptions<'s>,
) -> JsResult<()> {
    let values = values(cx, r, this, options)?;
    let made = match r.item(cx, It::HistoryLike).as_object() {
        Some(like) => cx.new_object_from(like, &values),
        None => None,
    };
    let manager = match made {
        Some(o) => o,
        None => {
            let class = r.item(cx, It::History);
            let proto = read(cx, class, "prototype")?;
            let o = cx.new_object_with_proto(proto);
            for (field, v) in FIELDS.into_iter().zip(values) {
                set_fld(cx, r, o.into(), field, v)?;
            }
            o
        }
    };
    set_fld(cx, r, this, It::NHistoryManager, manager)?;
    interface::define_accessors(cx, r, this)
}

// ---- the steps on the list -------------------------------------------------------------------------------------

/// `reverseString(line, from, to)`: the parts between `from`, the last one first, with `to` between them.
fn reversed(line: &[u16], from: u8, to: u8) -> Vec<u16> {
    let mut out = Vec::with_capacity(line.len());
    for (i, part) in line.rsplit(|&u| u == u16::from(from)).enumerate() {
        if i > 0 {
            out.push(u16::from(to));
        }
        out.extend_from_slice(part);
    }
    out
}

/// The list, and its item `i`.
fn list<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    fld(cx, r, this, It::HHistory)
}

fn line_at<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, i: f64) -> JsResult<Local<'s>> {
    let list = list(cx, r, this)?;
    let key = cx.to_property_key(Local::number(i))?;
    cx.get_v(list, key)
}

fn index<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<f64> {
    let i = fld(cx, r, this, It::HIndex)?;
    cx.to_number(i)
}

/// `this[kContext].line`.
fn typed<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let context = fld(cx, r, this, It::HContext)?;
    fld(cx, r, context, It::NLine)
}

/// `addHistory(isMultiline, lastCommandErrored)`: the line of the Interface goes into the list. Gives the line.
fn add_history<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let line = typed(cx, r, this)?;
    let line_units = units(cx, line)?;
    if line_units.is_empty() {
        return Ok(cx.new_string("")?.into());
    }
    let size = fld(cx, r, this, It::HSize)?;
    if size.as_number() == Some(0.0) || line_units.iter().all(|&u| super::edit::is_space(u)) {
        return Ok(line);
    }
    let many = cx.to_boolean(args.get(0));
    let failed = cx.to_boolean(args.get(1));
    // A line of many lines was in the list with each line of it; one that failed goes when the user repairs it.
    if (many && index(cx, r, this)? == -1.0) || failed {
        let list = list(cx, r, this)?;
        r.array(cx, It::ArrayShift, list, &[])?;
    }
    let normal = text(cx, &reversed(&line_units, b'\n', b'\r'))?;
    let all = list(cx, r, this)?;
    let first = line_at(cx, r, this, 0.0)?;
    if length_of(cx, all)? == 0.0 || !cx.is_strictly_equal(first, normal) {
        let no_duplicates = fld(cx, r, this, It::HNoDuplicates)?;
        if cx.to_boolean(no_duplicates) {
            let at = r.array(cx, It::ArrayIndexOf, all, &[normal])?;
            if at.as_number() != Some(-1.0) {
                r.array(cx, It::ArraySplice, all, &[at, Local::int32(1)])?;
            }
        }
        r.array(cx, It::ArrayUnshift, all, &[normal])?;
        let most = cx.to_number(size)?;
        if length_of(cx, all)? > most {
            r.array(cx, It::ArrayPop, all, &[])?;
        }
    }
    set_fld(cx, r, this, It::HIndex, Local::int32(-1))?;
    let mut out = line_at(cx, r, this, 0.0)?;
    if many {
        let first = units(cx, out)?;
        out = text(cx, &reversed(&first, b'\r', b'\r'))?;
    }
    // (a listener can take the line out again: a password)
    let context = fld(cx, r, this, It::HContext)?;
    let all = list(cx, r, this)?;
    emit(cx, r, context, It::NEventHistory, &[all])?;
    Ok(out)
}

fn can_go_next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let list = list(cx, r, this)?;
    let can = index(cx, r, this)? > -1.0 && length_of(cx, list)? > 0.0;
    Ok(Local::boolean(can))
}

fn can_go_previous<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let all = list(cx, r, this)?;
    let n = length_of(cx, all)?;
    let can = n != index(cx, r, this)? && n > 0.0;
    Ok(Local::boolean(can))
}

fn go_next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    go(cx, r, this, args.get(0), "canNavigateToNext", -1.0)
}

fn go_previous<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    go(cx, r, this, args.get(0), "canNavigateToPrevious", 1.0)
}

/// The next line in the direction `step` that begins with `search` and is not the one on the screen; at the end of
/// the list `search` itself.
fn go<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    search: Local<'s>,
    can: &str,
    step: f64,
) -> JsResult<Local<'s>> {
    let can = invoke(cx, this, can, &[])?;
    if !cx.to_boolean(can) {
        return Ok(Local::null());
    }
    let search: Local<'s> = match cx.to_boolean(search) {
        true => search,
        false => cx.new_string("")?.into(),
    };
    let head = units(cx, search)?;
    let mut i = index(cx, r, this)? + step;
    loop {
        cx.poll_interrupt()?;
        let all = list(cx, r, this)?;
        if i < 0.0 || i >= length_of(cx, all)? {
            break;
        }
        let line = line_at(cx, r, this, i)?;
        let shown = typed(cx, r, this)?;
        if units(cx, line)?.starts_with(&head) && !cx.is_strictly_equal(line, shown) {
            break;
        }
        i += step;
    }
    set_fld(cx, r, this, It::HIndex, Local::number(i))?;
    let all = list(cx, r, this)?;
    if i == -1.0 || i == length_of(cx, all)? {
        return Ok(search);
    }
    let line = line_at(cx, r, this, i)?;
    let line = units(cx, line)?;
    text(cx, &reversed(&line, b'\r', b'\n'))
}

#[cfg(test)]
mod tests {
    use super::reversed;

    #[test]
    fn a_line_of_many_lines_is_kept_from_its_end() {
        let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(reversed(&u("a\nbc\n"), b'\n', b'\r'), u("\rbc\ra"));
        assert_eq!(reversed(&u("abc"), b'\n', b'\r'), u("abc"));
        assert_eq!(reversed(&u(""), b'\n', b'\r'), u(""));
    }
}
