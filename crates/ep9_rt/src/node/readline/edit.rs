// Copyright Joyent, Inc. and other Node contributors. MIT, as at the head of `../readline.rs`.
// Ported for ep9 from Node.js lib/internal/readline/interface.js and lib/internal/readline/utils.js (v24.22.1).

//! The line of an Interface on a terminal: the keys, the cursor, the words, the kill ring, undo, the history, the
//! completion.
//!
//! The state is in the properties `line`, `cursor`, `prevRows` and in those with a symbol: each step reads them,
//! works on UTF-16 units in Rust and writes them back. A cursor counts units, as in node.

use ep9_vm::{Args, Cx, JsObject, JsResult, Local};

use super::super::inspect;
use super::super::util::{strip_vt, width};
use super::callbacks::{clear_down, move_by, to_column};
use super::{
    It, M, R, abort_error, call_k, emit_name, fld, interface, invoke, is_true, length_of, now,
    plus, read, set_fld, text, units, write,
};
use crate::flow::{self, Flow, FlowState, Got, Next};

/// The most entries of the undo and redo lists, and of the kill ring.
const MOST_UNDO: f64 = 2048.0;
const MOST_KILLED: f64 = 32.0;

/// What stands before each line but the first one of a line with many lines.
const MULTILINE: &str = "| ";

type Two<'s> = [Local<'s>; 2];

// ---- units ---------------------------------------------------------------------------------------------------------

/// `\s` of a regular expression.
pub(super) fn is_space(u: u16) -> bool {
    matches!(
        u,
        0x09..=0x0d
            | 0x20
            | 0xa0
            | 0x1680
            | 0x2000..=0x200a
            | 0x2028
            | 0x2029
            | 0x202f
            | 0x205f
            | 0x3000
            | 0xfeff
    )
}

/// `\w`.
fn is_word(u: u16) -> bool {
    u8::try_from(u).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// How many units `is` holds for at the start of `units`.
fn run(units: impl Iterator<Item = u16>, is: impl Fn(u16) -> bool) -> usize {
    units.take_while(|&u| is(u)).count()
}

/// The units of the spaces and the word (or the signs) behind the end of `before`: `/^\s*(?:[^\w\s]+|\w+)?/` on the
/// text from its end.
fn word_before(before: &[u16]) -> usize {
    let back = |from: usize| before.iter().rev().skip(from).copied();
    let spaces = run(back(0), is_space);
    let Some(next) = back(spaces).next() else {
        return spaces;
    };
    let word = is_word(next);
    spaces + run(back(spaces), |u| !is_space(u) && is_word(u) == word)
}

/// `/^(?:\s+|[^\w\s]+|\w+)\s*/`; with `signs` the second part is `\W+`, which takes spaces too.
fn word_after(after: &[u16], signs: bool) -> usize {
    let on = |from: usize| after.iter().skip(from).copied();
    let Some(first) = on(0).next() else {
        return 0;
    };
    let n = if is_space(first) {
        run(on(0), is_space)
    } else if is_word(first) {
        run(on(0), is_word)
    } else if signs {
        run(on(0), |u| !is_word(u))
    } else {
        run(on(0), |u| !is_word(u) && !is_space(u))
    };
    n + run(on(n), is_space)
}

/// Whether a pair of surrogates, one character, starts at `i`.
fn is_pair(units: &[u16], i: usize) -> bool {
    let is = |i: usize, high: u16| units.get(i).is_some_and(|u| u & 0xfc00 == high);
    is(i, 0xd800) && is(i + 1, 0xdc00)
}

/// `charLengthLeft(str, i)`: the units of the character before `i`.
fn char_before(units: &[u16], i: f64) -> usize {
    if i <= 0.0 {
        return 0;
    }
    let i = i as usize;
    let at = |back: usize| i.checked_sub(back).is_some_and(|i| is_pair(units, i));
    if (i > 1 && at(2)) || at(1) { 2 } else { 1 }
}

/// `charLengthAt(str, i)`: the units of the character at `i`; behind the end 1, so the cursor can go on there for a
/// completion.
pub(super) fn char_at(units: &[u16], i: f64) -> usize {
    if units.len() as f64 <= i || !is_pair(units, i as usize) {
        1
    } else {
        2
    }
}

/// `units.slice(from, to)`: a place below 0 counts from the end, and NaN is 0.
fn place(at: f64, len: usize) -> usize {
    let at = if at.is_nan() { 0.0 } else { at.trunc() };
    let at = if at < 0.0 { at + len as f64 } else { at };
    at.clamp(0.0, len as f64) as usize
}

/// The units before and behind the cursor.
fn split_at(units: &[u16], cursor: f64) -> (&[u16], &[u16]) {
    units
        .split_at_checked(place(cursor, units.len()))
        .unwrap_or((units, &[]))
}

// ---- the state -----------------------------------------------------------------------------------------------------

/// `this.line`.
fn line_of<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<Vec<u16>> {
    let line = fld(cx, r, this, It::NLine)?;
    units(cx, line)
}

/// `this.cursor`; NaN if it has none, so each comparison is false.
fn cursor_of<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<f64> {
    let cursor = fld(cx, r, this, It::NCursor)?;
    match cursor.as_number() {
        Some(n) => Ok(n),
        None => cx.to_number(cursor),
    }
}

fn set_cursor<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, to: f64) -> JsResult<()> {
    set_fld(cx, r, this, It::NCursor, Local::number(to))
}

/// `this.line = line`, with no look for a second line.
fn put_line<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, line: &[u16]) -> JsResult<()> {
    let line = text(cx, line)?;
    set_fld(cx, r, this, It::NLine, line)
}

/// `this[kSetLine](line)`.
pub(super) fn set_line<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    line: Local<'s>,
) -> JsResult<()> {
    set_fld(cx, r, this, It::NLine, line)?;
    let many = units(cx, line)?.contains(&0x0a);
    set_fld(cx, r, this, It::KIsMultiline, Local::boolean(many))
}

fn set_line_units<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, line: &[u16]) -> JsResult<()> {
    let line = text(cx, line)?;
    set_line(cx, r, this, line)
}

pub(super) fn set_line_method<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [line, _]: Two<'s>,
) -> JsResult<Local<'s>> {
    let line = match line.is_undefined() {
        true => cx.new_string("")?.into(),
        false => line,
    };
    set_line(cx, r, this, line)?;
    Ok(Local::undefined())
}

fn is_multiline<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<bool> {
    let many = fld(cx, r, this, It::KIsMultiline)?;
    Ok(cx.to_boolean(many))
}

fn refresh<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<()> {
    call_k(cx, r, this, M::RefreshLine, &[]).map(drop)
}

fn output<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    read(cx, this, "output")
}

/// `this[kWriteToOutput](text)`.
fn put_out<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, text: Local<'s>) -> JsResult<()> {
    call_k(cx, r, this, M::WriteToOutput, &[text]).map(drop)
}

fn put_out_str<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, text: &str) -> JsResult<()> {
    let text = cx.new_string(text)?.into();
    put_out(cx, r, this, text)
}

/// `this[kPrompt] + line`.
fn with_prompt<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    line: &[u16],
) -> JsResult<Local<'s>> {
    let prompt = fld(cx, r, this, It::KPrompt)?;
    let line = text(cx, line)?;
    Ok(plus(cx, prompt, line)?.into())
}

// ---- places on the screen ------------------------------------------------------------------------------------------

/// A place on the screen, counted from the start of the prompt.
#[derive(Clone, Copy, Debug)]
struct Pos {
    rows: f64,
    cols: f64,
}

impl Pos {
    /// `{ cols, rows }`.
    fn object<'s>(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        let o = cx.new_object();
        cx.create_data_property_or_throw(o, "cols", Local::number(self.cols))?;
        cx.create_data_property_or_throw(o, "rows", Local::number(self.rows))?;
        Ok(o)
    }

    fn of<'s>(cx: &mut Cx<'s>, o: Local<'s>) -> JsResult<Pos> {
        let (cols, rows) = (read(cx, o, "cols")?, read(cx, o, "rows")?);
        Ok(Pos {
            cols: cx.to_number(cols)?,
            rows: cx.to_number(rows)?,
        })
    }
}

/// `x % y` for whole numbers below 2^26, more than a terminal has columns. (`%` on `f64` is a call of the C library: H36.)
fn rest_of(x: f64, y: f64) -> f64 {
    match y.is_infinite() {
        true => x,
        false => x - y * f64::trunc(x / y),
    }
}

/// The place behind the last character of `text` on a screen of `columns`, which can be Infinity.
fn display_pos(text: &[u16], columns: f64, tab_size: f64, indent: f64) -> Pos {
    let (mut offset, mut rows) = (0.0, 0.0);
    let plain = strip_vt(text);
    for c in char::decode_utf16(plain.iter().copied()) {
        let c = c.map_or(0xd800, u32::from);
        if c == 0x0a {
            // (one row more, also with nothing on the line or with columns without end)
            let more = f64::ceil(offset / columns);
            rows += if more > 0.0 { more } else { 1.0 };
            offset = indent;
        } else if c == 0x09 {
            offset += tab_size - rest_of(offset, tab_size);
        } else {
            let wide = width::of_single(c);
            if wide > 1 && rest_of(offset + 1.0, columns) == 0.0 {
                offset += 1.0;
            }
            offset += if wide > 1 { 2.0 } else { wide as f64 };
        }
    }
    let cols = rest_of(offset, columns);
    Pos {
        rows: rows + (offset - cols) / columns,
        cols,
    }
}

/// The steps of `this[kGetDisplayPos](text)`.
fn native_pos<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, text: Local<'s>) -> JsResult<Pos> {
    let columns = read(cx, this, "columns")?;
    let columns = cx.to_number(columns)?;
    let text = units(cx, text)?;
    let tab_size = read(cx, this, "tabSize")?;
    let tab_size = cx.to_number(tab_size)?;
    // Only behind a line of the user there is a prefix, not in the prompt.
    let indent = match is_multiline(cx, r, this)? {
        true => MULTILINE.len() as f64,
        false => 0.0,
    };
    Ok(display_pos(&text, columns, tab_size, indent))
}

pub(super) fn get_display_pos<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [text, _]: Two<'s>,
) -> JsResult<Local<'s>> {
    let pos = native_pos(cx, r, this, text)?;
    Ok(pos.object(cx)?.into())
}

/// `this[kGetDisplayPos](text)`.
fn pos_of<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, text: Local<'s>) -> JsResult<Pos> {
    let f = super::method_of(cx, r, this, M::GetDisplayPos)?;
    if cx.runs_host(f, M::GetDisplayPos.host()) {
        return native_pos(cx, r, this, text);
    }
    let pos = cx.call(f, this, &[text])?;
    Pos::of(cx, pos)
}

/// The steps of `getCursorPos()`.
fn native_cursor_pos<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<Pos> {
    let line = line_of(cx, r, this)?;
    let cursor = fld(cx, r, this, It::NCursor)?;
    let before = match cursor.is_undefined() {
        true => line.as_slice(),
        false => split_at(&line, cx.to_number(cursor)?).0,
    };
    let text = with_prompt(cx, r, this, before)?;
    pos_of(cx, r, this, text)
}

/// `rl.getCursorPos()`.
pub(super) fn get_cursor_pos<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let pos = native_cursor_pos(cx, r, this)?;
    Ok(pos.object(cx)?.into())
}

/// `this.getCursorPos()`.
fn cursor_pos<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<Pos> {
    let f = read(cx, this, "getCursorPos")?;
    if cx.runs_host(f, get_cursor_pos) {
        return native_cursor_pos(cx, r, this);
    }
    let pos = invoke(cx, this, "getCursorPos", &[])?;
    Pos::of(cx, pos)
}

/// `this[kRefreshLine]()`: writes the prompt and the line again.
pub(super) fn refresh_line<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let line = line_of(cx, r, this)?;
    let shown = with_prompt(cx, r, this, &line)?;
    let end = pos_of(cx, r, this, shown)?;
    let cursor = cursor_pos(cx, r, this)?;
    // To the first row of the prompt, to its left edge; from there on all goes away.
    let rows = read(cx, this, "prevRows")?;
    let rows = match cx.to_boolean(rows) {
        true => cx.to_number(rows)?,
        false => 0.0,
    };
    if rows > 0.0 {
        let to = output(cx, this)?;
        move_by(cx, to, 0.0, -rows)?;
    }
    let to = output(cx, this)?;
    to_column(cx, to, 0.0)?;
    let to = output(cx, this)?;
    clear_down(cx, to)?;
    if is_multiline(cx, r, this)? {
        let mut parts = line.split(|&u| u == 0x0a);
        let first = with_prompt(cx, r, this, parts.next().unwrap_or_default())?;
        put_out(cx, r, this, first)?;
        for part in parts {
            let mut row: Vec<u16> = "\n"
                .encode_utf16()
                .chain(MULTILINE.encode_utf16())
                .collect();
            row.extend_from_slice(part);
            let row = text(cx, &row)?;
            put_out(cx, r, this, row)?;
        }
    } else {
        put_out(cx, r, this, shown)?;
    }
    if end.cols == 0.0 {
        // (the terminal makes a new row only for a character)
        put_out_str(cx, r, this, " ")?;
    }
    let to = output(cx, this)?;
    to_column(cx, to, cursor.cols)?;
    let up = end.rows - cursor.rows;
    if up > 0.0 {
        let to = output(cx, this)?;
        move_by(cx, to, 0.0, -up)?;
    }
    write(cx, this, "prevRows", Local::number(cursor.rows))?;
    Ok(Local::undefined())
}

/// `this[kMoveCursor](dx)`.
fn go<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, dx: f64) -> JsResult<()> {
    call_k(cx, r, this, M::MoveCursor, &[Local::number(dx)]).map(drop)
}

pub(super) fn move_cursor<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [dx, _]: Two<'s>,
) -> JsResult<Local<'s>> {
    if dx.as_number() == Some(0.0) {
        return Ok(Local::undefined());
    }
    let old = cursor_pos(cx, r, this)?;
    let dx = cx.to_number(dx)?;
    let mut cursor = cursor_of(cx, r, this)? + dx;
    let line = fld(cx, r, this, It::NLine)?;
    let end = length_of(cx, line)?;
    if cursor < 0.0 {
        cursor = 0.0;
    } else if cursor > end {
        cursor = end;
    }
    set_cursor(cx, r, this, cursor)?;
    let new = cursor_pos(cx, r, this)?;
    if old.rows == new.rows {
        let to = output(cx, this)?;
        move_by(cx, to, new.cols - old.cols, 0.0)?;
    } else {
        refresh(cx, r, this)?;
    }
    Ok(Local::undefined())
}

// ---- the text ------------------------------------------------------------------------------------------------------

/// Keeps the line and the cursor for undo: `this[kBeforeEdit](line, cursor)`.
fn keep_for_undo<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<()> {
    let line = fld(cx, r, this, It::NLine)?;
    let cursor = fld(cx, r, this, It::NCursor)?;
    before_edit(cx, r, this, [line, cursor]).map(drop)
}

/// Appends `{ text, cursor }` to a list.
fn push_state<'s>(cx: &mut Cx<'s>, list: Local<'s>, [line, cursor]: Two<'s>) -> JsResult<f64> {
    let entry = cx.new_object();
    cx.create_data_property_or_throw(entry, "text", line)?;
    cx.create_data_property_or_throw(entry, "cursor", cursor)?;
    let n = length_of(cx, list)?;
    let Some(list) = list.as_object() else {
        return Ok(n);
    };
    cx.create_data_property_index_or_throw(list, n as u64, entry)?;
    Ok(n + 1.0)
}

pub(super) fn before_edit<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    state: Two<'s>,
) -> JsResult<Local<'s>> {
    let list = fld(cx, r, this, It::KUndoStack)?;
    if push_state(cx, list, state)? > MOST_UNDO {
        r.array(cx, It::ArrayShift, list, &[])?;
    }
    Ok(Local::undefined())
}

/// One step back or on: the last state of the list `from` is the one of the line, whose state now goes to `to`.
fn step_state<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    from: It,
    to: It,
) -> JsResult<Local<'s>> {
    let from = fld(cx, r, this, from)?;
    if length_of(cx, from)? <= 0.0 {
        return Ok(Local::undefined());
    }
    let to = fld(cx, r, this, to)?;
    let line = fld(cx, r, this, It::NLine)?;
    let cursor = fld(cx, r, this, It::NCursor)?;
    push_state(cx, to, [line, cursor])?;
    let entry = r.array(cx, It::ArrayPop, from, &[])?;
    let line = read(cx, entry, "text")?;
    set_line(cx, r, this, line)?;
    let cursor = read(cx, entry, "cursor")?;
    set_fld(cx, r, this, It::NCursor, cursor)?;
    refresh(cx, r, this)?;
    Ok(Local::undefined())
}

pub(super) fn undo<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    step_state(cx, r, this, It::KUndoStack, It::KRedoStack)
}

pub(super) fn redo<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    step_state(cx, r, this, It::KRedoStack, It::KUndoStack)
}

/// `this[kInsertString](c)`.
pub(super) fn insert_string<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [c, _]: Two<'s>,
) -> JsResult<Local<'s>> {
    keep_for_undo(cx, r, this)?;
    if !is_true(cx, this, "isCompletionEnabled")? {
        insert_pasted(cx, r, this, c)?;
        return Ok(Local::undefined());
    }
    let new = units(cx, c)?;
    let mut line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    let behind = cursor + new.len() as f64;
    if cursor < line.len() as f64 {
        let at = place(cursor, line.len());
        line.splice(at..at, new);
        set_line_units(cx, r, this, &line)?;
        set_cursor(cx, r, this, behind)?;
        refresh(cx, r, this)?;
        return Ok(Local::undefined());
    }
    line.extend_from_slice(&new);
    let before = cursor_pos(cx, r, this)?;
    put_line(cx, r, this, &line)?;
    set_cursor(cx, r, this, behind)?;
    let after = cursor_pos(cx, r, this)?;
    if before.rows < after.rows {
        refresh(cx, r, this)?;
    } else {
        put_out(cx, r, this, c)?;
    }
    Ok(Local::undefined())
}

/// `c` while the rest of a pasted text is on its way: there is no completion, and the line is not written again. The
/// line grows as a pair of texts, as in node: a copy of it for each character would make a paste of 100 KB slow, and
/// each of the 2,048 states for undo as long as the line.
fn insert_pasted<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, c: Local<'s>) -> JsResult<()> {
    let line = fld(cx, r, this, It::NLine)?;
    let line = cx.to_string(line)?;
    let new = cx.to_string(c)?;
    let cursor = cursor_of(cx, r, this)?;
    let end = cx.string_len(line);
    let line = if cursor < end as f64 {
        let at = place(cursor, end);
        let (left, right) = (cx.substring(line, 0, at)?, cx.substring(line, at, end)?);
        let left = cx.string_concat(left, new)?;
        cx.string_concat(left, right)?
    } else {
        cx.string_concat(line, new)?
    };
    set_fld(cx, r, this, It::NLine, line)?;
    set_cursor(cx, r, this, cursor + cx.string_len(new) as f64)?;
    put_out(cx, r, this, c)
}

pub(super) fn word_left<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let cursor = cursor_of(cx, r, this)?;
    if cursor > 0.0 {
        let line = line_of(cx, r, this)?;
        let n = word_before(split_at(&line, cursor).0);
        go(cx, r, this, -(n as f64))?;
    }
    Ok(Local::undefined())
}

pub(super) fn word_right<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    if cursor < line.len() as f64 {
        let n = word_after(split_at(&line, cursor).1, false);
        go(cx, r, this, n as f64)?;
    }
    Ok(Local::undefined())
}

/// Takes `before` units in front of the cursor away and `behind` units behind it.
fn cut<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    line: &[u16],
    cursor: f64,
    [before, behind]: [usize; 2],
) -> JsResult<()> {
    let (left, right) = split_at(line, cursor);
    let left = left
        .get(..left.len().saturating_sub(before))
        .unwrap_or_default();
    let line = [left, right.get(behind..).unwrap_or_default()].concat();
    put_line(cx, r, this, &line)?;
    if before > 0 {
        set_cursor(cx, r, this, cursor - before as f64)?;
    }
    refresh(cx, r, this)
}

pub(super) fn delete_left<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    if cursor > 0.0 && !line.is_empty() {
        keep_for_undo(cx, r, this)?;
        cut(cx, r, this, &line, cursor, [char_before(&line, cursor), 0])?;
    }
    Ok(Local::undefined())
}

pub(super) fn delete_right<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    if cursor < line.len() as f64 {
        keep_for_undo(cx, r, this)?;
        cut(cx, r, this, &line, cursor, [0, char_at(&line, cursor)])?;
    }
    Ok(Local::undefined())
}

pub(super) fn delete_word_left<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let cursor = cursor_of(cx, r, this)?;
    if cursor > 0.0 {
        keep_for_undo(cx, r, this)?;
        let line = line_of(cx, r, this)?;
        let n = word_before(split_at(&line, cursor).0);
        cut(cx, r, this, &line, cursor, [n, 0])?;
    }
    Ok(Local::undefined())
}

pub(super) fn delete_word_right<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    if cursor < line.len() as f64 {
        keep_for_undo(cx, r, this)?;
        let n = word_after(split_at(&line, cursor).1, true);
        cut(cx, r, this, &line, cursor, [0, n])?;
    }
    Ok(Local::undefined())
}

pub(super) fn delete_line_left<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    keep_for_undo(cx, r, this)?;
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    let (gone, left) = split_at(&line, cursor);
    set_line_units(cx, r, this, left)?;
    set_cursor(cx, r, this, 0.0)?;
    let gone = text(cx, gone)?;
    push_to_kill_ring(cx, r, this, [gone, Local::undefined()])?;
    refresh(cx, r, this)?;
    Ok(Local::undefined())
}

pub(super) fn delete_line_right<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    keep_for_undo(cx, r, this)?;
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    let (left, gone) = split_at(&line, cursor);
    set_line_units(cx, r, this, left)?;
    let gone = text(cx, gone)?;
    push_to_kill_ring(cx, r, this, [gone, Local::undefined()])?;
    refresh(cx, r, this)?;
    Ok(Local::undefined())
}

// ---- the kill ring -------------------------------------------------------------------------------------------------

fn killed<'s>(cx: &mut Cx<'s>, ring: Local<'s>, i: f64) -> JsResult<Local<'s>> {
    let key = cx.to_property_key(Local::number(i))?;
    cx.get_v(ring, key)
}

pub(super) fn push_to_kill_ring<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [gone, _]: Two<'s>,
) -> JsResult<Local<'s>> {
    let ring = fld(cx, r, this, It::KKillRing)?;
    let last = killed(cx, ring, 0.0)?;
    if !cx.to_boolean(gone) || cx.is_strictly_equal(gone, last) {
        return Ok(Local::undefined());
    }
    r.array(cx, It::ArrayUnshift, ring, &[gone])?;
    set_fld(cx, r, this, It::KKillRingCursor, Local::int32(0))?;
    while length_of(cx, ring)? > MOST_KILLED {
        r.array(cx, It::ArrayPop, ring, &[])?;
    }
    Ok(Local::undefined())
}

fn ring_cursor<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<f64> {
    let i = fld(cx, r, this, It::KKillRingCursor)?;
    cx.to_number(i)
}

pub(super) fn yank<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let ring = fld(cx, r, this, It::KKillRing)?;
    if length_of(cx, ring)? > 0.0 {
        set_fld(cx, r, this, It::KYanking, Local::boolean(true))?;
        let i = ring_cursor(cx, r, this)?;
        let gone = killed(cx, ring, i)?;
        call_k(cx, r, this, M::InsertString, &[gone])?;
    }
    Ok(Local::undefined())
}

pub(super) fn yank_pop<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    let yanking = fld(cx, r, this, It::KYanking)?;
    let ring = fld(cx, r, this, It::KKillRing)?;
    let n = length_of(cx, ring)?;
    if !cx.to_boolean(yanking) || n <= 1.0 {
        return Ok(Local::undefined());
    }
    let i = ring_cursor(cx, r, this)?;
    let last = killed(cx, ring, i)?;
    let last = length_of(cx, last)?;
    let i = if i + 1.0 >= n { 0.0 } else { i + 1.0 };
    set_fld(cx, r, this, It::KKillRingCursor, Local::number(i))?;
    let new = killed(cx, ring, i)?;
    let new = units(cx, new)?;
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    let head = split_at(&line, cursor - last).0;
    let tail = split_at(&line, cursor).1;
    let behind = (head.len() + new.len()) as f64;
    set_line_units(cx, r, this, &[head, &new, tail].concat())?;
    set_cursor(cx, r, this, behind)?;
    refresh(cx, r, this)?;
    Ok(Local::undefined())
}

// ---- the end of a line -----------------------------------------------------------------------------------------------

/// The fields that `[_savePreviousState]` keeps, and where.
const SAVED: [(&str, It); 3] = [
    ("line", It::KPreviousLine),
    ("cursor", It::KPreviousCursor),
    ("prevRows", It::KPreviousPrevRows),
];

pub(super) fn save_previous_state<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    for (name, at) in SAVED {
        let v = read(cx, this, name)?;
        set_fld(cx, r, this, at, v)?;
    }
    Ok(Local::undefined())
}

pub(super) fn restore_previous_state<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    for (name, at) in SAVED {
        let v = fld(cx, r, this, at)?;
        match name {
            "line" => set_line(cx, r, this, v)?,
            _ => write(cx, this, name, v)?,
        }
    }
    Ok(Local::undefined())
}

/// `rl.clearLine()`: a new line on the screen, and an empty one here.
pub(super) fn clear_line_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    go(cx, r, this, f64::INFINITY)?;
    put_out_str(cx, r, this, "\r\n")?;
    set_line_units(cx, r, this, &[])?;
    set_cursor(cx, r, this, 0.0)?;
    write(cx, this, "prevRows", Local::int32(0))?;
    Ok(Local::undefined())
}

/// `this[kLine]()`: the user ended the line.
pub(super) fn end_line<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    args: Two<'s>,
) -> JsResult<Local<'s>> {
    save_previous_state(cx, r, this, args)?;
    let line = call_k(cx, r, this, M::AddHistory, &[])?;
    for list in [It::KUndoStack, It::KRedoStack] {
        let empty = cx.new_array();
        set_fld(cx, r, this, list, empty)?;
    }
    invoke(cx, this, "clearLine", &[])?;
    call_k(cx, r, this, M::OnLine, &[line])?;
    Ok(Local::undefined())
}

// ---- up and down ---------------------------------------------------------------------------------------------------

/// One row up (`direction` -1) or down (1) in a line with many lines, at the column where the way began.
fn move_row<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    direction: f64,
    [here, there]: [f64; 2],
    cols: f64,
) -> JsResult<()> {
    let down = direction > 0.0;
    let to_its_end = match down {
        true => here - cols + MULTILINE.len() as f64 + there + 1.0,
        false => -cols + 1.0,
    };
    let kept = fld(cx, r, this, It::KPreviousCursorCols)?;
    let kept = cx.to_number(kept)?;
    let by = if cols > there + 1.0 {
        if kept == -1.0 {
            set_fld(cx, r, this, It::KPreviousCursorCols, Local::number(cols))?;
        }
        to_its_end
    } else {
        let plain = if down { here + 1.0 } else { -there - 1.0 };
        if kept == -1.0 {
            plain
        } else if kept <= there {
            set_fld(cx, r, this, It::KPreviousCursorCols, Local::int32(-1))?;
            plain + (kept - cols)
        } else {
            to_its_end
        }
    };
    go(cx, r, this, by)
}

/// `[_moveUpOrHistoryPrev]` and `[_moveDownOrHistoryNext]`.
fn up_or_down<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    direction: f64,
    other: M,
) -> JsResult<Local<'s>> {
    let pos = cursor_pos(cx, r, this)?;
    let line = line_of(cx, r, this)?;
    let rows: Vec<usize> = line.split(|&u| u == 0x0a).map(<[u16]>::len).collect();
    let row = |at: f64| rows.get(at as usize).map_or(0.0, |&n| n as f64);
    let last = rows.len() as f64 - 1.0;
    let can = if direction > 0.0 {
        pos.rows < last
    } else {
        pos.rows > 0.0
    };
    if is_multiline(cx, r, this)? && can {
        let both = [row(pos.rows), row(pos.rows + direction)];
        move_row(cx, r, this, direction, both, pos.cols)?;
        return Ok(Local::undefined());
    }
    set_fld(cx, r, this, It::KPreviousCursorCols, Local::int32(-1))?;
    call_k(cx, r, this, other, &[])?;
    Ok(Local::undefined())
}

pub(super) fn move_up<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    up_or_down(cx, r, this, -1.0, M::HistoryPrev)
}

pub(super) fn move_down<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    up_or_down(cx, r, this, 1.0, M::HistoryNext)
}

/// The line from the history that begins as the one here.
fn from_history<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [can, step]: [&str; 2],
) -> JsResult<Local<'s>> {
    let manager = fld(cx, r, this, It::NHistoryManager)?;
    let can = invoke(cx, manager, can, &[])?;
    if !cx.to_boolean(can) {
        return Ok(Local::undefined());
    }
    keep_for_undo(cx, r, this)?;
    let search = fld(cx, r, this, It::KSubstringSearch)?;
    let line = invoke(cx, manager, step, &[search])?;
    set_line(cx, r, this, line)?;
    let end = length_of(cx, line)?;
    set_cursor(cx, r, this, end)?;
    refresh(cx, r, this)?;
    Ok(Local::undefined())
}

pub(super) fn history_next<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    from_history(cx, r, this, ["canNavigateToNext", "navigateToNext"])
}

pub(super) fn history_prev<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: Two<'s>,
) -> JsResult<Local<'s>> {
    from_history(cx, r, this, ["canNavigateToPrevious", "navigateToPrevious"])
}

// ---- the completion --------------------------------------------------------------------------------------------------

/// `Tab completion error: ` and the error, on the output.
pub(super) fn completion_error<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    e: Local<'s>,
) -> JsResult<()> {
    let head = cx.new_string("Tab completion error: ")?.into();
    let e = inspect::inspect_js(cx, e, 2)?.into();
    let message = plus(cx, head, e)?.into();
    put_out(cx, r, this, message)
}

/// The text before the cursor, for a completer.
pub(super) fn text_to_complete<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    text(cx, split_at(&line, cursor).0)
}

/// `async [kTabComplete](lastKeypressWasTab)`: item 0 of the flow is the argument, item 1 the record.
struct Complete;

impl Flow for Complete {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let this = s.this(cx);
        let r = R::from(cx, s.get(cx, 1))?;
        if at == 0 {
            invoke(cx, this, "pause", &[])?;
            let text = text_to_complete(cx, r, this)?;
            return match invoke(cx, this, "completer", &[text]) {
                Ok(v) => Ok(flow::wait(v, 1)),
                Err(t) => {
                    let e = cx.catch_exception(t)?;
                    failed(cx, r, this, e)
                }
            };
        }
        match got {
            Got::Rejected(e) => failed(cx, r, this, e),
            Got::Fulfilled(v) => {
                invoke(cx, this, "resume", &[])?;
                let was_tab = s.get(cx, 0);
                tab_completer(cx, r, this, [was_tab, v])?;
                Ok(flow::done(Local::undefined()))
            }
        }
    }
}

fn failed<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, e: Local<'s>) -> JsResult<Next<'s>> {
    // (`finally`: `resume` runs code of the program, so the throw of the output waits outside of the engine)
    let thrown = match completion_error(cx, r, this, e) {
        Ok(()) => None,
        Err(t) => Some(cx.catch_exception(t)?),
    };
    invoke(cx, this, "resume", &[])?;
    match thrown {
        Some(e) => Err(cx.throw(e)),
        None => Ok(flow::done(Local::undefined())),
    }
}

pub(super) fn tab_complete<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [was_tab, _]: Two<'s>,
) -> JsResult<Local<'s>> {
    let f = super::method_of(cx, r, this, M::TabComplete)?;
    Ok(flow::start::<Complete>(cx, (f, this), &[was_tab, r.value()])?.into())
}

/// The first units that the smallest and the largest of `all` have in common: so all of them have them.
fn common_prefix(all: &[Vec<u16>]) -> &[u16] {
    let (Some(min), Some(max)) = (all.iter().min(), all.iter().max()) else {
        return &[];
    };
    let n = min.iter().zip(max).take_while(|(a, b)| a == b).count();
    min.get(..n).unwrap_or_default()
}

/// The columns of a completion: node brings a text that is not ASCII into the form NFC first.
fn completion_width<'s>(cx: &mut Cx<'s>, units: &[u16]) -> JsResult<usize> {
    let plain = strip_vt(units);
    if plain.iter().all(|&u| u < 127) {
        return Ok(width::of_units(plain.iter().copied()));
    }
    let v = text(cx, &plain)?;
    let v = invoke(cx, v, "normalize", &[])?;
    let normal = super::units(cx, v)?;
    Ok(width::of_units(normal))
}

/// `this[kTabCompleter](lastKeypressWasTab, [completions, completeOn])`.
pub(super) fn tab_completer<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [was_tab, value]: Two<'s>,
) -> JsResult<Local<'s>> {
    let done = Local::undefined();
    let completions = cx.get_v(value, "0")?;
    let on = cx.get_v(value, "1")?;
    if !cx.to_boolean(completions) {
        return Ok(done);
    }
    let count = read(cx, completions, "length")?;
    if count.as_number() == Some(0.0) {
        return Ok(done);
    }
    let count = cx.to_number(count)?;
    let mut all = Vec::new();
    let mut i = 0.0;
    while i < count {
        cx.poll_interrupt()?;
        let key = cx.to_property_key(Local::number(i))?;
        let one = cx.get_v(completions, key)?;
        all.push(units(cx, one)?);
        i += 1.0;
    }
    let given: Vec<Vec<u16>> = all.iter().filter(|c| !c.is_empty()).cloned().collect();
    let prefix = common_prefix(&given);
    let has_text = !on.is_undefined_or_null();
    let on = units(cx, on)?;
    if has_text && prefix.starts_with(&on) && prefix.len() > on.len() {
        let rest = text(cx, prefix.get(on.len()..).unwrap_or_default())?;
        call_k(cx, r, this, M::InsertString, &[rest])?;
        return Ok(done);
    }
    if !has_text {
        return Err(cx.throw_type_error("String.prototype.startsWith called on null or undefined"));
    }
    if !on.starts_with(prefix) {
        let line = line_of(cx, r, this)?;
        let cursor = cursor_of(cx, r, this)?;
        let from = cursor - on.len() as f64;
        let new = [split_at(&line, from).0, prefix, split_at(&line, cursor).1];
        set_line_units(cx, r, this, &new.concat())?;
        set_cursor(cx, r, this, from + prefix.len() as f64)?;
        refresh(cx, r, this)?;
        return Ok(done);
    }
    if !cx.to_boolean(was_tab) {
        return Ok(done);
    }
    keep_for_undo(cx, r, this)?;
    let mut widths = Vec::with_capacity(all.len());
    for one in &all {
        widths.push(completion_width(cx, one)?);
    }
    let columns = read(cx, this, "columns")?;
    let columns = cx.to_number(columns)?;
    let list = columns_of(&all, &widths, columns);
    let list = text(cx, &list)?;
    put_out(cx, r, this, list)?;
    refresh(cx, r, this)?;
    Ok(done)
}

/// The completions in columns; an empty one is a blank line between two groups.
fn columns_of(all: &[Vec<u16>], widths: &[usize], columns: f64) -> Vec<u16> {
    // (2 spaces between two of them)
    let wide = widths.iter().max().copied().unwrap_or(0) + 2;
    let most = f64::floor(columns / wide as f64);
    let most = match most.is_finite() && most != 0.0 {
        true => most,
        false => 1.0,
    };
    let end = || "\r\n".encode_utf16();
    let mut out: Vec<u16> = end().collect();
    let (mut in_row, mut blank) = (0.0, 0);
    for (one, n) in all.iter().zip(widths) {
        if one.is_empty() || in_row == most {
            out.extend(end());
            in_row = 0.0;
            blank = 0;
        } else {
            out.extend(std::iter::repeat_n(0x20, blank));
        }
        if one.is_empty() {
            out.extend(end());
        } else {
            out.extend_from_slice(one);
            blank = wide - n;
            in_row += 1.0;
        }
    }
    if in_row != 0.0 {
        out.extend(end().chain(end()));
    }
    out
}

// ---- the keys --------------------------------------------------------------------------------------------------------

/// What `[_ttyWrite]` reads of a key object.
struct Key {
    name: String,
    ctrl: bool,
    meta: bool,
    shift: bool,
    /// The first unit of `sequence`, if that is a string.
    first: Option<u16>,
}

impl Key {
    fn of<'s>(cx: &mut Cx<'s>, key: Local<'s>) -> JsResult<Key> {
        let name = read(cx, key, "name")?;
        let name = match name.is_string() {
            true => cx.to_rust_string(name)?,
            false => String::new(),
        };
        let sequence = read(cx, key, "sequence")?;
        let first = match sequence.is_string() {
            true => units(cx, sequence)?.first().copied(),
            false => None,
        };
        Ok(Key {
            name,
            ctrl: is_true(cx, key, "ctrl")?,
            meta: is_true(cx, key, "meta")?,
            shift: is_true(cx, key, "shift")?,
            first,
        })
    }
}

/// `this[kTtyWrite](s, key)`.
pub(super) fn tty_write<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [s, given]: Two<'s>,
) -> JsResult<Local<'s>> {
    let done = Local::undefined();
    let previous = fld(cx, r, this, It::KPreviousKey)?;
    let given: Local<'s> = match cx.to_boolean(given) {
        true => given,
        false => cx.new_object_with_proto(Local::null()).into(),
    };
    set_fld(cx, r, this, It::KPreviousKey, given)?;
    let key = Key::of(cx, given)?;
    if !key.meta || key.name != "y" {
        // (only `meta + y` goes on with a yank)
        set_fld(cx, r, this, It::KYanking, Local::boolean(false))?;
    }
    substring_search(cx, r, this, &key)?;
    match key.first {
        Some(0x1f) => return undo(cx, r, this, [done; 2]),
        Some(0x1e) => return redo(cx, r, this, [done; 2]),
        _ => {}
    }
    if key.name == "escape" {
        return Ok(done);
    }
    let mut keeps_column = false;
    if key.ctrl && key.shift {
        match key.name.as_str() {
            "backspace" => call_k(cx, r, this, M::DeleteLineLeft, &[])?,
            "delete" => call_k(cx, r, this, M::DeleteLineRight, &[])?,
            _ => done,
        };
    } else if key.ctrl {
        with_ctrl(cx, r, this, &key)?;
    } else if key.meta {
        match key.name.as_str() {
            "b" => call_k(cx, r, this, M::WordLeft, &[])?,
            "f" => call_k(cx, r, this, M::WordRight, &[])?,
            "d" | "delete" => call_k(cx, r, this, M::DeleteWordRight, &[])?,
            "backspace" => call_k(cx, r, this, M::DeleteWordLeft, &[])?,
            "y" => yank_pop(cx, r, this, [done; 2])?,
            _ => done,
        };
    } else {
        keeps_column = matches!(key.name.as_str(), "up" | "down");
        with_no_modifier(cx, r, this, &key, [s, previous])?;
    }
    if !keeps_column {
        set_fld(cx, r, this, It::KPreviousCursorCols, Local::int32(-1))?;
    }
    Ok(done)
}

/// `up` and `down` look for lines that begin as the text before the cursor; each other key ends that.
fn substring_search<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, key: &Key) -> JsResult<()> {
    let search = fld(cx, r, this, It::KSubstringSearch)?;
    if matches!(key.name.as_str(), "up" | "down") && !key.ctrl && !key.meta && !key.shift {
        if search.is_null() && !is_multiline(cx, r, this)? {
            let before = text_to_complete(cx, r, this)?;
            set_fld(cx, r, this, It::KSubstringSearch, before)?;
        }
    } else if !search.is_null() {
        set_fld(cx, r, this, It::KSubstringSearch, Local::null())?;
        let history = read(cx, this, "history")?;
        let n = read(cx, history, "length")?;
        let i = read(cx, this, "historyIndex")?;
        if cx.is_strictly_equal(n, i) {
            write(cx, this, "historyIndex", Local::int32(-1))?;
        }
    }
    Ok(())
}

/// Closes the Interface; the promise of `question()` gets an AbortError.
fn abort<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, message: &str) -> JsResult<()> {
    invoke(cx, this, "close", &[])?;
    let reject = fld(cx, r, this, It::KQuestionReject)?;
    if !reject.is_undefined_or_null() {
        let e = abort_error(cx, r, Some(message), None)?;
        cx.call(reject, this, &[e])?;
    }
    Ok(())
}

fn has_listener<'s>(cx: &mut Cx<'s>, this: Local<'s>, event: &str) -> JsResult<bool> {
    let event = cx.key(event).value();
    let n = invoke(cx, this, "listenerCount", &[event])?;
    Ok(cx.to_number(n)? > 0.0)
}

fn with_ctrl<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, key: &Key) -> JsResult<()> {
    let none = [Local::undefined(); 2];
    match key.name.as_str() {
        "c" => {
            if has_listener(cx, this, "SIGINT")? {
                emit_name(cx, this, "SIGINT")?;
            } else {
                abort(cx, r, this, "Aborted with Ctrl+C")?;
            }
            Ok(())
        }
        "h" => call_k(cx, r, this, M::DeleteLeft, &[]).map(drop),
        "d" => {
            let line = line_of(cx, r, this)?;
            let cursor = cursor_of(cx, r, this)?;
            if cursor == 0.0 && line.is_empty() {
                abort(cx, r, this, "Aborted with Ctrl+D")
            } else if cursor < line.len() as f64 {
                call_k(cx, r, this, M::DeleteRight, &[]).map(drop)
            } else {
                Ok(())
            }
        }
        "u" => call_k(cx, r, this, M::DeleteLineLeft, &[]).map(drop),
        "k" => call_k(cx, r, this, M::DeleteLineRight, &[]).map(drop),
        "a" => go(cx, r, this, f64::NEG_INFINITY),
        "e" => go(cx, r, this, f64::INFINITY),
        "b" => one_char(cx, r, this, false),
        "f" => one_char(cx, r, this, true),
        "l" => {
            let to = output(cx, this)?;
            if !to.is_undefined_or_null() {
                let data = cx.new_string("\x1b[1;1H")?;
                invoke(cx, to, "write", &[data.into(), Local::undefined()])?;
            }
            let to = output(cx, this)?;
            clear_down(cx, to)?;
            refresh(cx, r, this)
        }
        "n" => call_k(cx, r, this, M::HistoryNext, &[]).map(drop),
        "p" => call_k(cx, r, this, M::HistoryPrev, &[]).map(drop),
        "y" => yank(cx, r, this, none).map(drop),
        "z" => stop_process(cx, r, this),
        "w" | "backspace" => call_k(cx, r, this, M::DeleteWordLeft, &[]).map(drop),
        "delete" => call_k(cx, r, this, M::DeleteWordRight, &[]).map(drop),
        "left" => call_k(cx, r, this, M::WordLeft, &[]).map(drop),
        "right" => call_k(cx, r, this, M::WordRight, &[]).map(drop),
        _ => Ok(()),
    }
}

/// One character to the left, or to the right (`on`).
fn one_char<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, on: bool) -> JsResult<()> {
    let line = line_of(cx, r, this)?;
    let cursor = cursor_of(cx, r, this)?;
    let by = match on {
        true => char_at(&line, cursor) as f64,
        false => -(char_before(&line, cursor) as f64),
    };
    go(cx, r, this, by)
}

/// `ctrl + z`: the shell gets the terminal back; after `fg` the line comes again.
fn stop_process<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<()> {
    let process = r.item(cx, It::Process);
    let platform = read(cx, process, "platform")?;
    if platform.is_string() && cx.to_rust_string(platform)? == "win32" {
        return Ok(());
    }
    if has_listener(cx, this, "SIGTSTP")? {
        emit_name(cx, this, "SIGTSTP")?;
        return Ok(());
    }
    let event = cx.key("SIGCONT").value();
    let go_on = r.closure(cx, on_continue, "", 0, &[this]);
    invoke(cx, process, "once", &[event, go_on])?;
    call_k(cx, r, this, M::SetRawMode, &[Local::boolean(false)])?;
    let pid = read(cx, process, "pid")?;
    let signal = cx.key("SIGTSTP").value();
    invoke(cx, process, "kill", &[pid, signal]).map(drop)
}

fn on_continue<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, state) = R::bound(cx, &args)?;
    let this = state.item(cx, 1);
    if !is_true(cx, this, "paused")? {
        // (paused and resumed again, the input gives SIGINT, SIGTSTP and its end)
        invoke(cx, this, "pause", &[])?;
        emit_name(cx, this, "SIGCONT")?;
    }
    call_k(cx, r, this, M::SetRawMode, &[Local::boolean(true)])?;
    refresh(cx, r, this)?;
    Ok(Local::undefined())
}

fn with_no_modifier<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    key: &Key,
    [s, previous]: Two<'s>,
) -> JsResult<()> {
    let saw = fld(cx, r, this, It::KSawReturnAt)?;
    let zero = Local::int32(0);
    if cx.to_boolean(saw) && key.name != "enter" {
        // (it matters only for a `\n` that comes at once)
        set_fld(cx, r, this, It::KSawReturnAt, zero)?;
    }
    match key.name.as_str() {
        "return" => {
            set_fld(cx, r, this, It::KSawReturnAt, Local::number(now()))?;
            return call_k(cx, r, this, M::Line, &[]).map(drop);
        }
        "enter" => {
            let saw = cx.to_number(saw)?;
            let delay = fld(cx, r, this, It::NCrlfDelay)?;
            if saw == 0.0 || now() - saw > cx.to_number(delay)? {
                call_k(cx, r, this, M::Line, &[])?;
            }
            return set_fld(cx, r, this, It::KSawReturnAt, zero);
        }
        "backspace" => return call_k(cx, r, this, M::DeleteLeft, &[]).map(drop),
        "delete" => return call_k(cx, r, this, M::DeleteRight, &[]).map(drop),
        "left" => return one_char(cx, r, this, false),
        "right" => return one_char(cx, r, this, true),
        "home" => return go(cx, r, this, f64::NEG_INFINITY),
        "end" => return go(cx, r, this, f64::INFINITY),
        "up" => return move_up(cx, r, this, [zero; 2]).map(drop),
        "down" => return move_down(cx, r, this, [zero; 2]).map(drop),
        "tab" => {
            let has = read(cx, this, "completer")?.is_callable();
            if has && is_true(cx, this, "isCompletionEnabled")? {
                let mut was_tab = previous;
                if cx.to_boolean(previous) {
                    let name = read(cx, previous, "name")?;
                    let is_tab = name.is_string() && cx.to_rust_string(name)? == "tab";
                    was_tab = Local::boolean(is_tab);
                }
                return call_k(cx, r, this, M::TabComplete, &[was_tab]).map(drop);
            }
        }
        _ => {}
    }
    if !s.is_string() || !cx.to_boolean(s) {
        return Ok(());
    }
    // A pasted text can have many lines.
    let all = units(cx, s)?;
    let mut ends = Vec::new();
    interface::all_ends(all.iter().copied(), &mut ends);
    let mut from = 0;
    for (end, next) in ends {
        let line = text(cx, all.get(from..end as usize).unwrap_or_default())?;
        call_k(cx, r, this, M::InsertString, &[line])?;
        from = next as usize;
        call_k(cx, r, this, M::Line, &[])?;
    }
    let line = text(cx, all.get(from..).unwrap_or_default())?;
    call_k(cx, r, this, M::InsertString, &[line]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::{char_at, char_before, columns_of, common_prefix, display_pos, word_after};
    use super::{place, word_before};

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn words_are_those_of_node() {
        for (text, before) in [
            ("foo bar", 3),
            ("foo bar  ", 5),
            ("foo.bar", 3),
            ("foo..", 2),
            ("", 0),
            ("   ", 3),
            ("a \u{1f600}", 2),
        ] {
            assert_eq!(word_before(&u(text)), before, "{text:?}");
        }
        for (text, signs, after) in [
            ("foo bar", false, 4),
            ("  foo", false, 2),
            (".. x", false, 3),
            (".. x", true, 3),
            (". .x", false, 2),
            (". .x", true, 3),
        ] {
            assert_eq!(word_after(&u(text), signs), after, "{text:?} {signs}");
        }
    }

    #[test]
    fn a_character_can_have_two_units() {
        let s = u("a\u{1f600}b");
        assert_eq!(
            [0.0, 1.0, 2.0, 3.0, 4.0].map(|i| char_before(&s, i)),
            [0, 1, 2, 2, 1]
        );
        assert_eq!(
            [0.0, 1.0, 2.0, 3.0, 9.0].map(|i| char_at(&s, i)),
            [1, 2, 1, 1, 1]
        );
    }

    #[test]
    fn places_on_the_screen() {
        let at = |s: &str, columns: f64| {
            let p = display_pos(&u(s), columns, 8.0, 0.0);
            (p.rows, p.cols)
        };
        assert_eq!(at("> abc", 80.0), (0.0, 5.0));
        assert_eq!(at("> abc", 5.0), (1.0, 0.0));
        assert_eq!(at("> abc", f64::INFINITY), (0.0, 5.0));
        assert_eq!(at("a\tb", 80.0), (0.0, 9.0));
        assert_eq!(at("a\nb\n", 80.0), (2.0, 0.0));
        assert_eq!(at("a\nb\n", f64::INFINITY), (2.0, 0.0));
        assert_eq!(at("\u{1b}[31ma\u{1b}[39m", 80.0), (0.0, 1.0));
        // (a wide character does not fit into the last column)
        assert_eq!(at("abc\u{4e00}", 4.0), (1.0, 2.0));
        assert_eq!(place(f64::NAN, 3), 0);
        assert_eq!(place(-1.0, 3), 2);
        assert_eq!(place(f64::INFINITY, 3), 3);
    }

    #[test]
    fn completions() {
        let all = ["foobar", "foo", "foobaz"].map(u);
        assert_eq!(common_prefix(&all), u("foo"));
        assert_eq!(common_prefix(&[]), u(""));
        let list = |columns| {
            let all = ["a", "bb", "", "c"].map(u);
            String::from_utf16_lossy(&columns_of(&all, &[1, 2, 0, 1], columns))
        };
        assert_eq!(list(80.0), "\r\na   bb\r\n\r\nc\r\n\r\n");
        assert_eq!(list(f64::INFINITY), "\r\na\r\nbb\r\n\r\nc\r\n\r\n");
    }
}
