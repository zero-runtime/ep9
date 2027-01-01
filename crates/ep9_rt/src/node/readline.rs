// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/readline.js (v24.22.1).

//! `node:readline` and `node:readline/promises`: ports of `lib/readline.js`, `lib/readline/promises.js` and
//! `lib/internal/readline/*.js` of node v24.22.1 (MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  EventEmitter ◄─ InterfaceConstructor ◄─ [Interface] ◄─┬─ Interface of node:readline            (legacy.rs)
//!                  the constructor         the methods    └─ Interface of node:readline/promises   (promises.rs)
//!                  (interface.rs)          (interface.rs, edit.rs)
//!
//!  input 'data' ─► no terminal: [_normalWrite] ─► the lines ─► [_onLine] ─► 'line', or the callback of question()
//!               └► a terminal:  keys.rs ─► 'keypress' ─► [_ttyWrite] ─► one method for each key ─► output.write(..)
//! ```
//!
//! | File | What |
//! |---|---|
//! | `readline.rs` | the record of the module, the list of the methods with a symbol, how one calls the other |
//! | `legacy.rs` | `Interface` and `createInterface` of `node:readline`: `question` with a callback, the names `_x` |
//! | `interface.rs` | the constructor, the lines of an input, `prompt`, `pause`, `close`, the async iterator |
//! | `edit.rs` | the line on a terminal: the keys, the cursor, the completion, undo |
//! | `keys.rs` | `emitKeypressEvents`: the bytes of a terminal as key objects |
//! | `history.rs` | the class `ReplHistory` of `rl.historyManager` |
//! | `callbacks.rs` | `cursorTo`, `moveCursor`, `clearLine`, `clearScreenDown` |
//! | `promises.rs` | `node:readline/promises`: `Interface`, `Readline` |
//!
//! All JS values live in one record ([`R`]), the closure data of each function here (H40 rule 4). The state of an
//! Interface is in its properties, as in node: a program can read and replace them. Between two methods the call goes
//! through the property ([`call_k`]), so `rl._writeToOutput = f` holds; our own function runs with no call.
//!
//! Not here: what only the REPL of node uses, `ReplHistory.initialize` (the history file) and `[_addNewLineOnTTY]`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod callbacks;
mod edit;
mod history;
mod interface;
mod keys;
mod legacy;
mod promises;

use std::time::{SystemTime, UNIX_EPOCH};

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsStr,
    JsString, Local, PropAttrs,
};

use super::get;
use crate::keep;

/// The record of this module among the modules: no id of a module.
const RECORD: &str = "ep9:readline";

/// The names that a program can import from `node:readline`, in the order of node.
pub(super) const NAMES: &[&str] = &[
    "Interface",
    "clearLine",
    "clearScreenDown",
    "createInterface",
    "cursorTo",
    "emitKeypressEvents",
    "moveCursor",
    "promises",
];

/// Those of `node:readline/promises`.
pub(super) const PROMISES_NAMES: &[&str] = &["Interface", "Readline", "createInterface"];

macro_rules! items {
    ($($name:ident)*) => {
        /// The places of the record.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        enum It { $($name),* }
        const ITEMS: usize = [$(It::$name),*].len();
    };
}

items! {
    Keep Process
    // symbols with a value on an Interface
    KSawReturnAt KSawKeyPress KPreviousKey KIsMultiline KSubstringSearch KUndoStack KRedoStack KPreviousCursorCols
    KKillRing KKillRingCursor KPrompt KLineObjectStream KDecoder KLineBuffer KOldPrompt KQuestionCallback
    KQuestionReject KYanking KPreviousLine KPreviousCursor KPreviousPrevRows KLastCommandErrored
    // those of an input, and of a ReplHistory
    KKeypressDecoder KEscapeDecoder
    HPath HContext HTimer HWriting HPending HNoDuplicates HHandle HFlushing HSize HHistory HIndex
    // names of properties that the hot paths read
    NLine NCursor NEmit NWrite NCrlfDelay NEventLine NEventKeypress NEventHistory NHistoryManager
    // those of the constructor, `pause`, `resume` and `close`
    NCompletionEnabled NEscapeTimeout NTabSize NInput NOutput NCompleter NTerminal NPrompt
    NSignal NSetPrompt NOn NOnce NPause NResume NClosed NPaused
    NClose NError NData NEnd NHistorySize NHistory NNoDuplicates NSetupHistory NResize
    // private names of the class Readline
    PAutoCommit PStream PTodo
    // classes and prototypes
    Emitter Decoder Base InterfaceClass InterfaceProto Legacy LegacyProto PromisesInterface ReadlineClass History
    HistoryLike KeyLike CodeKeyLike Generator Utf8
    // functions that are made once
    GetHistory SetHistory GetIndex SetIndex GetSize GetFlushing
    // methods of arrays as they were before any program
    ArrayUnshift ArrayShift ArrayPop ArrayIndexOf ArraySplice
    // the exports
    Exports PromisesExports
}

type Steps = for<'s> fn(&mut Cx<'s>, R<'s>, Local<'s>, [Local<'s>; 2]) -> JsResult<Local<'s>>;

macro_rules! methods {
    ($($name:ident $text:literal $length:literal $steps:path;)*) => {
        /// The methods with a symbol, in the order of node. Up to [`M::TtyWrite`] the class of `node:readline` has a
        /// getter with the symbol, which gives the property with the name.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd)]
        #[repr(u8)]
        enum M { $($name),* }
        const METHODS: usize = [$(M::$name),*].len();

        impl M {
            /// The text of the symbol, and the name of the property.
            fn text(self) -> &'static str {
                match self { $(M::$name => $text),* }
            }

            fn steps(self) -> Steps {
                match self { $(M::$name => $steps),* }
            }

            fn host(self) -> HostFn {
                match self { $(M::$name => host::<{ M::$name as u8 }>),* }
            }
        }

        /// The methods on the prototype object of the class.
        fn symbol_methods(t: &mut HostTable) {
            t.file(FILE);
            $(t.method(M::$name.key(), $length, M::$name.host()).named(concat!("[", $text, "]"));)*
        }

        // (one comparison is left of it in each copy of `host`)
        #[inline(always)]
        fn method_at(i: u8) -> Steps {
            $(if i == M::$name as u8 { return $steps; })*
            interface::on_line
        }

        fn method_text(i: usize) -> &'static str {
            $(if i == M::$name as usize { return $text; })*
            ""
        }
    };
}

methods! {
    SetRawMode "_setRawMode" 1 interface::set_raw_mode;
    OnLine "_onLine" 1 interface::on_line;
    WriteToOutput "_writeToOutput" 1 interface::write_to_output;
    AddHistory "_addHistory" 0 interface::add_history;
    RefreshLine "_refreshLine" 0 edit::refresh_line;
    NormalWrite "_normalWrite" 1 interface::normal_write;
    InsertString "_insertString" 1 edit::insert_string;
    TabComplete "_tabComplete" 1 edit::tab_complete;
    WordLeft "_wordLeft" 0 edit::word_left;
    WordRight "_wordRight" 0 edit::word_right;
    DeleteLeft "_deleteLeft" 0 edit::delete_left;
    DeleteRight "_deleteRight" 0 edit::delete_right;
    DeleteWordLeft "_deleteWordLeft" 0 edit::delete_word_left;
    DeleteWordRight "_deleteWordRight" 0 edit::delete_word_right;
    DeleteLineLeft "_deleteLineLeft" 0 edit::delete_line_left;
    DeleteLineRight "_deleteLineRight" 0 edit::delete_line_right;
    Line "_line" 0 edit::end_line;
    HistoryNext "_historyNext" 0 edit::history_next;
    HistoryPrev "_historyPrev" 0 edit::history_prev;
    GetDisplayPos "_getDisplayPos" 1 edit::get_display_pos;
    MoveCursor "_moveCursor" 1 edit::move_cursor;
    TtyWrite "_ttyWrite" 2 edit::tty_write;
    Question "kQuestion" 2 interface::question;
    QuestionCancel "kQuestionCancel" 0 interface::question_cancel;
    SetLine "_setLine" 0 edit::set_line_method;
    BeforeEdit "_beforeEdit" 2 edit::before_edit;
    TabCompleter "_tabCompleter" 2 edit::tab_completer;
    PushToKillRing "_pushToKillRing" 1 edit::push_to_kill_ring;
    Yank "_yank" 0 edit::yank;
    YankPop "_yankPop" 0 edit::yank_pop;
    SavePreviousState "_savePreviousState" 0 edit::save_previous_state;
    RestorePreviousState "_restorePreviousState" 0 edit::restore_previous_state;
    PushToUndoStack "_pushToUndoStack" 2 edit::before_edit;
    Undo "_undo" 0 edit::undo;
    Redo "_redo" 0 edit::redo;
    MoveDownOrHistoryNext "_moveDownOrHistoryNext" 0 edit::move_down;
    MoveUpOrHistoryPrev "_moveUpOrHistoryPrev" 0 edit::move_up;
}

/// The number of methods with a name `_x`.
const LEGACY: usize = M::TtyWrite as usize + 1;
/// The places of the symbols of the methods, and of those names.
const SYMBOLS_AT: usize = ITEMS;
const NAMES_AT: usize = SYMBOLS_AT + METHODS;
const RECORD_ITEMS: usize = NAMES_AT + LEGACY;

const FILE: &str = "node:internal/readline/interface";

impl M {
    /// The symbol of the method, for a table.
    fn key(self) -> HostKey {
        HostKey::Item((SYMBOLS_AT + self as usize) as u32)
    }

    fn is_legacy(self) -> bool {
        self <= M::TtyWrite
    }
}

/// The host function of a method.
fn host<'s, const I: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    method_at(I)(cx, r, this, [args.get(0), args.get(1)])
}

/// The record of the module.
#[derive(Clone, Copy)]
struct R<'s>(Local<'s, JsArray>);

impl<'s> R<'s> {
    /// The record of a function of this module.
    #[inline]
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<R<'s>> {
        let data = cx.closure_data(args.callee());
        R::from(cx, data)
    }

    fn from(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<R<'s>> {
        match v.as_array() {
            Some(a) => Ok(R(a)),
            None => Err(cx.throw_type_error("ep9_rt: the record of node:readline is missing")),
        }
    }

    /// The record of a function of [`R::closure`], and its own state.
    #[inline]
    fn bound(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(R<'s>, OwnState<'s>)> {
        let data = cx.closure_data(args.callee());
        let Some(state) = data.as_array() else {
            return Err(cx.throw_type_error("ep9_rt: the state of a function is missing"));
        };
        let first = OwnState(state).item(cx, 0);
        Ok((R::from(cx, first)?, OwnState(state)))
    }

    fn value(self) -> Local<'s> {
        self.0.into()
    }

    #[inline]
    fn at(self, cx: &Cx<'s>, i: usize) -> Local<'s> {
        cx.record_item(self.0, i).unwrap_or(Local::undefined())
    }

    #[inline]
    fn item(self, cx: &Cx<'s>, i: It) -> Local<'s> {
        self.at(cx, i as usize)
    }

    #[inline]
    fn key_at(self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s, JsKey>> {
        let v = self.at(cx, i);
        match cx.as_key(v) {
            Some(k) => Ok(k),
            None => cx.to_property_key(v),
        }
    }

    #[inline]
    fn key(self, cx: &mut Cx<'s>, i: It) -> JsResult<Local<'s, JsKey>> {
        self.key_at(cx, i as usize)
    }

    fn put_at(self, cx: &mut Cx<'s>, i: usize, v: Local<'s>) -> JsResult<()> {
        if cx.set_dense_item(self.0, i as u64, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i as u64, v)
    }

    fn put(self, cx: &mut Cx<'s>, i: It, v: impl Into<Local<'s>>) -> JsResult<()> {
        self.put_at(cx, i as usize, v.into())
    }

    fn keep(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.item(cx, It::Keep).as_object() {
            Some(k) => Ok(k),
            None => Err(cx.throw_type_error("ep9_rt: K is missing")),
        }
    }

    /// The state for functions of [`R::closure`]: its items count from 1.
    fn state(self, cx: &mut Cx<'s>, items: &[Local<'s>]) -> OwnState<'s> {
        // (on the stack: the GC looks for values there, and not in a Vec)
        let mut all = [Local::undefined(); 8];
        let n = items.len().min(7);
        for (to, v) in all.iter_mut().zip([self.value()].iter().chain(items)) {
            *to = *v;
        }
        OwnState(cx.new_record(all.get(..=n).unwrap_or_default()))
    }

    /// A new function with the record and `items`: [`R::bound`].
    fn closure(
        self,
        cx: &mut Cx<'s>,
        f: HostFn,
        name: &'static str,
        length: u32,
        items: &[Local<'s>],
    ) -> Local<'s> {
        let state = self.state(cx, items);
        cx.new_builtin_closure(f, name, length, state.0).into()
    }

    /// Calls a method of arrays as it was before any program.
    fn array(
        self,
        cx: &mut Cx<'s>,
        method: It,
        list: Local<'s>,
        args: &[Local<'s>],
    ) -> JsResult<Local<'s>> {
        let f = self.item(cx, method);
        cx.call(f, list, args)
    }

    /// Calls a function of `node:timers` that no program can replace.
    fn timer(self, cx: &mut Cx<'s>, f: HostFn, args: &[Local<'s>]) -> JsResult<Local<'s>> {
        let k = self.keep(cx)?;
        let data = keep::timers(cx, k)?;
        let f = cx.new_builtin_closure(f, "", args.len() as u32, data);
        cx.call(f, Local::undefined(), args)
    }
}

/// The state of a function: its items count from 1.
#[derive(Clone, Copy)]
struct OwnState<'s>(Local<'s, JsArray>);

impl<'s> OwnState<'s> {
    #[inline]
    fn item(self, cx: &Cx<'s>, i: usize) -> Local<'s> {
        cx.record_item(self.0, i).unwrap_or(Local::undefined())
    }

    fn put(self, cx: &mut Cx<'s>, i: usize, v: Local<'s>) {
        cx.set_dense_item(self.0, i as u64, v);
    }
}

// ---- small helpers ----------------------------------------------------------------------------------------------

/// `v[key]`, where `key` is a symbol of the module or one of its names.
#[inline]
fn fld<'s>(cx: &mut Cx<'s>, r: R<'s>, v: Local<'s>, key: It) -> JsResult<Local<'s>> {
    let key = r.key(cx, key)?;
    match cx.kept_prop(v, key) {
        Some(v) => Ok(v),
        None => cx.read_prop(v, key),
    }
}

/// `v[key] = to`.
#[inline]
fn set_fld<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    v: Local<'s>,
    key: It,
    to: impl Into<Local<'s>>,
) -> JsResult<()> {
    let key = r.key(cx, key)?;
    cx.write_prop(v, key, to.into())
}

#[inline(never)]
fn read<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<Local<'s>> {
    cx.get_v(v, key)
}

#[inline(never)]
fn write<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str, to: impl Into<Local<'s>>) -> JsResult<()> {
    cx.put(v, key, to.into())
}

#[inline(never)]
fn is_true<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<bool> {
    let v = cx.get_v(v, key)?;
    Ok(cx.to_boolean(v))
}

/// `o.name(...args)`.
#[inline(never)]
fn invoke<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get_v(o, name)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!("{name} is not a function")));
    }
    cx.call(f, o, args)
}

/// `this.emit(event, ...args)`; the event is a name of the record.
fn emit<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    event: It,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = fld(cx, r, this, It::NEmit)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error("emit is not a function"));
    }
    let event = r.item(cx, event);
    match args {
        [] => cx.call(f, this, &[event]),
        [a] => cx.call(f, this, &[event, *a]),
        [a, b, ..] => cx.call(f, this, &[event, *a, *b]),
    }
}

/// `o[name](...args)`, where `name` is one of the record.
fn invoke_it<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    o: Local<'s>,
    name: It,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = fld(cx, r, o, name)?;
    if !f.is_callable() {
        let name = cx.to_rust_string(r.item(cx, name))?;
        return Err(cx.throw_type_error(&format!("{name} is not a function")));
    }
    cx.call(f, o, args)
}

/// Whether `v[key]` is true, where `key` is a name of the record.
fn is_set<'s>(cx: &mut Cx<'s>, r: R<'s>, v: Local<'s>, key: It) -> JsResult<bool> {
    let v = fld(cx, r, v, key)?;
    Ok(cx.to_boolean(v))
}

/// `this.emit(event)`.
#[inline(never)]
fn emit_name<'s>(cx: &mut Cx<'s>, this: Local<'s>, event: &str) -> JsResult<Local<'s>> {
    let event = cx.key(event).value();
    invoke(cx, this, "emit", &[event])
}

/// `this[m]`.
fn method_of<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, m: M) -> JsResult<Local<'s>> {
    if m.is_legacy()
        && let Some(o) = this.as_object()
        && r.item(cx, It::LegacyProto)
            .is_same_bits(&cx.get_prototype_of(o)?)
    {
        // (the getter with the symbol gives this property)
        let key = r.key_at(cx, NAMES_AT + m as usize)?;
        return match cx.kept_prop(this, key) {
            Some(f) => Ok(f),
            None => cx.read_prop(this, key),
        };
    }
    let key = r.key_at(cx, SYMBOLS_AT + m as usize)?;
    match cx.kept_prop(this, key) {
        Some(f) => Ok(f),
        None => cx.read_prop(this, key),
    }
}

/// `this[m](a, b)`: a program can have its own method there. Ours runs with no call.
fn call_k<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    m: M,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = method_of(cx, r, this, m)?;
    if cx.runs_host(f, m.host()) {
        let at = |i: usize| args.get(i).copied().unwrap_or(Local::undefined());
        return m.steps()(cx, r, this, [at(0), at(1)]);
    }
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!("this[{}] is not a function", m.text())));
    }
    cx.call(f, this, args)
}

/// The UTF-16 units of `ToString(v)`.
fn units<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u16>> {
    let s = cx.to_string(v)?;
    let s = cx.flatten(s)?;
    Ok(match cx.json_units(s) {
        JsStr::Latin1(b) => b.iter().map(|&b| u16::from(b)).collect::<Vec<u16>>(),
        JsStr::Utf16(u) => u.to_vec(),
    })
}

/// A new string of `units`.
fn text<'s>(cx: &mut Cx<'s>, units: &[u16]) -> JsResult<Local<'s>> {
    Ok(cx.new_string_utf16(units)?.into())
}

/// `a + b` for two texts.
fn plus<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let (a, b) = (cx.to_string(a)?, cx.to_string(b)?);
    cx.string_concat(a, b)
}

/// `Date.now()`.
fn now() -> f64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0.0, |t| t.as_millis() as f64)
}

/// `v.length` of a string, or what the program has there.
fn length_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(s) = v.as_string() {
        return Ok(cx.string_len(s) as f64);
    }
    let n = cx.get_v(v, "length")?;
    cx.to_number(n)
}

/// `process.env.TERM`.
fn term<'s>(cx: &mut Cx<'s>, r: R<'s>) -> JsResult<Local<'s>> {
    let env = read(cx, r.item(cx, It::Process), "env")?;
    read(cx, env, "TERM")
}

/// Whether `process.env.TERM` is `dumb`.
fn is_dumb<'s>(cx: &mut Cx<'s>, r: R<'s>) -> JsResult<bool> {
    let term = term(cx, r)?;
    Ok(term.is_string() && cx.to_rust_string(term)? == "dumb")
}

/// `new AbortError(message, { cause })`; with no cause there are no options.
fn abort_error<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    message: Option<&str>,
    signal: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let k = r.keep(cx)?;
    let errors = get(cx, k, super::event_target::ERRORS)?;
    let class = read(cx, errors, "AbortError")?;
    let message = match message {
        Some(m) => cx.new_string(m)?.into(),
        None => Local::undefined(),
    };
    let e = match signal {
        None => cx.construct(class, &[message], class)?,
        Some(signal) => {
            let cause = read(cx, signal, "reason")?;
            let options = cx.new_object();
            cx.create_data_property_or_throw(options, "cause", cause)?;
            cx.construct(class, &[message, options.into()], class)?
        }
    };
    Ok(e.into())
}

/// `addAbortListener(signal, f)`: an object that takes the listener away.
fn on_abort<'s>(cx: &mut Cx<'s>, r: R<'s>, signal: Local<'s>, f: Local<'s>) -> JsResult<Local<'s>> {
    let emitter = r.item(cx, It::Emitter);
    invoke(cx, emitter, "addAbortListener", &[signal, f])
}

/// `disposable[Symbol.dispose]`.
fn dispose_of<'s>(cx: &mut Cx<'s>, disposable: Local<'s>) -> JsResult<Local<'s>> {
    let key = cx.well_known_symbol(ep9_vm::WellKnownSymbol::DISPOSE);
    cx.get_v(disposable, key)
}

// ---- the module -------------------------------------------------------------------------------------------------

/// The exports of `node:readline` (`name` is its id) or of `node:readline/promises`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let r = match keep::mods_get(cx, k, RECORD)?.and_then(|v| v.as_array()) {
        Some(a) => R(a),
        None => make_record(cx, k)?,
    };
    Ok(match name {
        "node:readline/promises" => r.item(cx, It::PromisesExports),
        _ => r.item(cx, It::Exports),
    })
}

/// Makes the record with the symbols, the classes and the exports of both modules.
fn make_record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<R<'s>> {
    let r = R(cx.new_record(&[Local::undefined(); RECORD_ITEMS]));
    r.put(cx, It::Keep, k)?;
    let process = get(cx, k, "node:process")?;
    r.put(cx, It::Process, process)?;
    let emitter = get(cx, k, "node:events")?;
    r.put(cx, It::Emitter, emitter)?;
    let decoder = get(cx, k, "node:string_decoder")?;
    let decoder = read(cx, decoder, "StringDecoder")?;
    r.put(cx, It::Decoder, decoder)?;
    for (at, name) in [
        (It::KSawReturnAt, "_sawReturnAt"),
        (It::KSawKeyPress, "_sawKeyPress"),
        (It::KPreviousKey, "_previousKey"),
        (It::KIsMultiline, "_isMultiline"),
        (It::KSubstringSearch, "kSubstringSearch"),
        (It::KUndoStack, "_undoStack"),
        (It::KRedoStack, "_redoStack"),
        (It::KPreviousCursorCols, "_previousCursorCols"),
        (It::KKillRing, "_killRing"),
        (It::KKillRingCursor, "_killRingCursor"),
        (It::KPrompt, "_prompt"),
        (It::KLineObjectStream, "line object stream"),
        (It::KDecoder, "_decoder"),
        (It::KLineBuffer, "_line_buffer"),
        (It::KOldPrompt, "_oldPrompt"),
        (It::KQuestionCallback, "_questionCallback"),
        (It::KQuestionReject, "_questionReject"),
        (It::KYanking, "_yanking"),
        (It::KPreviousLine, "_previousLine"),
        (It::KPreviousCursor, "_previousCursor"),
        (It::KPreviousPrevRows, "_previousPrevRows"),
        (It::KLastCommandErrored, "_lastCommandErrored"),
        (It::KKeypressDecoder, "keypress-decoder"),
        (It::KEscapeDecoder, "escape-decoder"),
        (It::HPath, "_kHistoryPath"),
        (It::HContext, "_kContext"),
        (It::HTimer, "_kTimer"),
        (It::HWriting, "_kWriting"),
        (It::HPending, "_kPending"),
        (It::HNoDuplicates, "_kRemoveHistoryDuplicates"),
        (It::HHandle, "_kHistoryHandle"),
        (It::HFlushing, "_kIsFlushing"),
        (It::HSize, "_kSize"),
        (It::HHistory, "_kHistory"),
        (It::HIndex, "_kIndex"),
    ] {
        let symbol = new_symbol(cx, name)?;
        r.put(cx, at, symbol)?;
    }
    for i in 0..METHODS {
        let name = method_text(i);
        let symbol = new_symbol(cx, name)?;
        r.put_at(cx, SYMBOLS_AT + i, symbol)?;
        if i < LEGACY {
            let name = cx.key(name).value();
            r.put_at(cx, NAMES_AT + i, name)?;
        }
    }
    for (at, name) in [
        (It::NLine, "line"),
        (It::NCursor, "cursor"),
        (It::NEmit, "emit"),
        (It::NWrite, "write"),
        (It::NCrlfDelay, "crlfDelay"),
        (It::NEventLine, "line"),
        (It::NEventKeypress, "keypress"),
        (It::NEventHistory, "history"),
        (It::NHistoryManager, "historyManager"),
        (It::NCompletionEnabled, "isCompletionEnabled"),
        (It::NEscapeTimeout, "escapeCodeTimeout"),
        (It::NTabSize, "tabSize"),
        (It::NInput, "input"),
        (It::NOutput, "output"),
        (It::NCompleter, "completer"),
        (It::NTerminal, "terminal"),
        (It::NPrompt, "prompt"),
        (It::NSignal, "signal"),
        (It::NSetPrompt, "setPrompt"),
        (It::NOn, "on"),
        (It::NOnce, "once"),
        (It::NPause, "pause"),
        (It::NResume, "resume"),
        (It::NClosed, "closed"),
        (It::NPaused, "paused"),
        (It::NClose, "close"),
        (It::NError, "error"),
        (It::NData, "data"),
        (It::NEnd, "end"),
        (It::NHistorySize, "historySize"),
        (It::NHistory, "history"),
        (It::NNoDuplicates, "removeHistoryDuplicates"),
        (It::NSetupHistory, "setupHistoryManager"),
        (It::NResize, "resize"),
        (It::Utf8, "utf8"),
    ] {
        let name = cx.key(name).value();
        r.put(cx, at, name)?;
    }
    for (at, name) in [
        (It::PAutoCommit, "#autoCommit"),
        (It::PStream, "#stream"),
        (It::PTodo, "#todo"),
    ] {
        let name = cx.new_private_name(name);
        r.put(cx, at, name.value())?;
    }
    let arrays = cx.intrinsic(IntrinsicId::ArrayPrototype);
    for (at, name) in [
        (It::ArrayUnshift, "unshift"),
        (It::ArrayShift, "shift"),
        (It::ArrayPop, "pop"),
        (It::ArrayIndexOf, "indexOf"),
        (It::ArraySplice, "splice"),
    ] {
        let f = cx.get(arrays, name)?;
        r.put(cx, at, f)?;
    }
    history::make_class(cx, r)?;
    keys::make_models(cx, r)?;
    interface::make_classes(cx, r)?;
    legacy::make_class(cx, r)?;
    promises::make_classes(cx, r)?;
    let promises = cx.new_object();
    cx.define_host_members(promises, promises::exports, r.value())?;
    r.put(cx, It::PromisesExports, promises)?;
    let out = cx.new_object();
    cx.define_host_members(out, exports, r.value())?;
    r.put(cx, It::Exports, out)?;
    keep::mods_set(cx, k, RECORD, r.value())?;
    Ok(r)
}

fn new_symbol<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s>> {
    let name = cx.new_string(name)?;
    Ok(cx.new_symbol(name)?.into())
}

fn exports(t: &mut HostTable) {
    t.file("node:internal/readline/callbacks");
    let old = |t: &mut HostTable, name, length, f: HostFn| {
        t.method(name, length, f).enumerable().constructs();
    };
    t.item("Interface", It::Legacy as u32).enumerable();
    old(t, "clearLine", 3, callbacks::clear_line_fn);
    old(t, "clearScreenDown", 2, callbacks::clear_screen_down_fn);
    old(t, "createInterface", 4, legacy::create_interface_fn);
    old(t, "cursorTo", 4, callbacks::cursor_to_fn);
    old(t, "emitKeypressEvents", 1, keys::emit_keypress_events_fn);
    old(t, "moveCursor", 4, callbacks::move_cursor_fn);
    t.item("promises", It::PromisesExports as u32)
        .attrs(PropAttrs::ALL);
}
