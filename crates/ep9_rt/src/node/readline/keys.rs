// Copyright Joyent, Inc. and other Node contributors. MIT, as at the head of `../readline.rs`.
// Ported for ep9 from Node.js lib/internal/readline/emitKeypressEvents.js and emitKeys of
// lib/internal/readline/utils.js (v24.22.1).

//! `emitKeypressEvents(stream, interface)`: the bytes of a terminal become 'keypress' events with key objects.
//!
//! node has a generator that waits for the next character. Here the characters of the sequence so far wait in the
//! state, and [`parse`] looks at all of them again with each new one: it is a function with no state, and a
//! sequence has at most 9 characters.
//!
//! ```text
//!  "\x1b" ─► More ─► "\x1b[" ─► More ─► "\x1b[1;5C" ─► { name: "right", ctrl: true, code: "[C", .. }
//!    └─ no character for 500 ms ─► { name: "escape", meta: true, .. }
//! ```

use ep9_vm::{Args, Cx, IntrinsicId, JsObject, JsResult, Local};

use super::super::timers;
use super::{
    It, OwnState, R, edit, emit, fld, interface, invoke, read, set_fld, text, units, write,
};

/// The places in the state of a stream.
const STREAM: usize = 1;
const INTERFACE: usize = 2;
const ON_DATA: usize = 3;
const ON_LISTENER: usize = 4;
const TIMER: usize = 5;
const DECODER: usize = 6;
const TIMEOUT: usize = 7;

/// The places in the state of a decoder: what it does, and the characters that wait.
const PHASE: usize = 1;
const WAITING: usize = 2;

const IDLE: i32 = 0;
const RUNNING: i32 = 1;
/// A listener threw while nobody made a new decoder: as a generator of node that ended, it does nothing more.
const DEAD: i32 = 2;

const ESCAPE: u16 = 0x1b;

/// The properties of a key object, in the order of node; `code` is there only for an escape sequence.
const KEY_NAMES: [&str; 6] = ["sequence", "name", "ctrl", "meta", "shift", "code"];

// ---- one key -------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Name {
    None,
    Word(&'static str),
    Letter(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    name: Name,
    ctrl: bool,
    meta: bool,
    shift: bool,
    code: Option<Vec<u16>>,
    /// It began with ESC.
    escaped: bool,
}

/// The characters of a sequence, one after the other. With `ended` an empty one comes behind the last: the time is
/// over.
struct Chars<'a> {
    units: &'a [u16],
    at: usize,
    ended: bool,
}

impl Chars<'_> {
    /// The next character: its only unit, or 0xffff for one with 2 units or none. `None`: it is not here yet.
    fn next(&mut self) -> Option<u16> {
        let n = edit::char_at(self.units, self.at as f64);
        let c = self.units.get(self.at).copied();
        self.at += n;
        match c {
            Some(c) => Some(if n == 1 { c } else { NO_UNIT }),
            None if self.ended => {
                self.at -= n;
                Some(NO_UNIT)
            }
            None => None,
        }
    }

    /// What `s` holds so far.
    fn so_far(&self) -> &[u16] {
        self.units.get(..self.at).unwrap_or(self.units)
    }
}

const NO_UNIT: u16 = 0xffff;

fn is_digit(c: u16) -> bool {
    (0x30..=0x39).contains(&c)
}

/// `(c >> 0) - 1` for a digit.
fn modifier_of(c: u16) -> i32 {
    i32::from(c) - 0x31
}

/// The key of a whole sequence; `None` if more characters have to come.
fn parse(units: &[u16], ended: bool) -> Option<Key> {
    let mut s = Chars {
        units,
        at: 0,
        ended,
    };
    let mut ch = s.next()?;
    let is_empty = units.is_empty();
    let mut escaped = false;
    if ch == ESCAPE {
        escaped = true;
        ch = s.next()?;
        if ch == ESCAPE {
            ch = s.next()?;
        }
    }
    let plain = |name| Key {
        name,
        ctrl: false,
        meta: escaped,
        shift: false,
        code: None,
        escaped,
    };
    let c = u8::try_from(ch).ok().filter(u8::is_ascii);
    Some(match c {
        Some(b'O' | b'[') if escaped => {
            let (code, modifier) = match ch == u16::from(b'O') {
                true => letter_code(&mut s)?,
                false => bracket_code(&mut s)?,
            };
            sequence_key(code, modifier)
        }
        Some(b'\r') => plain(Name::Word("return")),
        Some(b'\n') => plain(Name::Word("enter")),
        Some(b'\t') => plain(Name::Word("tab")),
        Some(0x08 | 0x7f) => plain(Name::Word("backspace")),
        Some(0x1b) => plain(Name::Word("escape")),
        Some(b' ') => plain(Name::Word("space")),
        Some(c @ 0..=0x1a) if !escaped => Key {
            ctrl: true,
            ..plain(Name::Letter(c + b'a' - 1))
        },
        Some(c) if c.is_ascii_alphanumeric() => Key {
            shift: c.is_ascii_uppercase(),
            ..plain(Name::Letter(c.to_ascii_lowercase()))
        },
        // (the time is over: the ESC was the key)
        None if escaped && s.at == units.len() && ended && !is_empty => plain(Name::Word("escape")),
        _ => plain(Name::None),
    })
}

/// `ESC O letter`, `ESC O modifier letter`.
fn letter_code(s: &mut Chars<'_>) -> Option<(Vec<u16>, i32)> {
    let mut from = s.at;
    let mut modifier = 0;
    let ch = s.next()?;
    if is_digit(ch) {
        modifier = modifier_of(ch);
        from = s.at;
        s.next()?;
    }
    let mut code = vec![u16::from(b'O')];
    code.extend_from_slice(s.so_far().get(from..).unwrap_or_default());
    Some((code, modifier))
}

/// The sequences behind `ESC [`. As many characters as such a sequence can have are read first:
///
/// - `24;5~`: 1 or 2 digits, perhaps `;` and a modifier, then `~`, `^` or `$`; or 3 digits and `~` (a paste)
/// - `1;5H`: perhaps a digit with `;`, perhaps a modifier, then a letter
fn bracket_code(s: &mut Chars<'_>) -> Option<(Vec<u16>, i32)> {
    let mut code = vec![u16::from(b'[')];
    let mut ch = s.next()?;
    if ch == u16::from(b'[') {
        code.push(ch);
        ch = s.next()?;
    }
    let from = s.so_far().len().saturating_sub(1);
    for _ in 0..3 {
        if !is_digit(ch) {
            break;
        }
        ch = s.next()?;
    }
    if ch == u16::from(b';') {
        ch = s.next()?;
        if is_digit(ch) {
            s.next()?;
        }
    }
    let command = s.so_far().get(from..).unwrap_or_default();
    let digits = command.iter().take_while(|&&c| is_digit(c)).count();
    let is_letter = |c: u16| u8::try_from(c).is_ok_and(|c| c.is_ascii_alphabetic());
    let is_end = |c: u16| b"~^$".map(u16::from).contains(&c);
    let semicolon = u16::from(b';');
    let modifier = match *command {
        // 24;5~
        [.., c, m, end] if c == semicolon && is_digit(m) && is_end(end) => {
            let n = command.len() - 3;
            if n == digits && (1..=2).contains(&n) {
                code.extend(command.iter().take(n));
                code.push(end);
                return Some((code, modifier_of(m)));
            }
            None
        }
        // 1;5H
        [d, c, m, end] if is_digit(d) && c == semicolon && is_digit(m) && is_letter(end) => {
            Some((end, modifier_of(m)))
        }
        // 5H
        [m, end] if is_digit(m) && is_letter(end) => Some((end, modifier_of(m))),
        [end] if is_letter(end) => Some((end, 0)),
        _ => None,
    };
    // (`24~`, `200~` and what is no known sequence are the code as they are)
    Some(match modifier {
        Some((end, modifier)) => {
            code.push(end);
            (code, modifier)
        }
        None => {
            code.extend_from_slice(command);
            (code, 0)
        }
    })
}

/// The key of an escape sequence: xterm, gnome, rxvt, putty, Cygwin and libuv.
fn sequence_key(code: Vec<u16>, modifier: i32) -> Key {
    let (shift, ctrl) = (1, 2);
    let (name, more) = match String::from_utf16_lossy(&code).as_str() {
        "[P" | "OP" | "[11~" | "[[A" => ("f1", 0),
        "[Q" | "OQ" | "[12~" | "[[B" => ("f2", 0),
        "[R" | "OR" | "[13~" | "[[C" => ("f3", 0),
        "[S" | "OS" | "[14~" | "[[D" => ("f4", 0),
        "[200~" => ("paste-start", 0),
        "[201~" => ("paste-end", 0),
        "[[E" | "[15~" => ("f5", 0),
        "[17~" => ("f6", 0),
        "[18~" => ("f7", 0),
        "[19~" => ("f8", 0),
        "[20~" => ("f9", 0),
        "[21~" => ("f10", 0),
        "[23~" => ("f11", 0),
        "[24~" => ("f12", 0),
        "[A" | "OA" => ("up", 0),
        "[B" | "OB" => ("down", 0),
        "[C" | "OC" => ("right", 0),
        "[D" | "OD" => ("left", 0),
        "[E" | "OE" => ("clear", 0),
        "[F" | "OF" | "[4~" | "[8~" => ("end", 0),
        "[H" | "OH" | "[1~" | "[7~" => ("home", 0),
        "[2~" => ("insert", 0),
        "[3~" => ("delete", 0),
        "[5~" | "[[5~" => ("pageup", 0),
        "[6~" | "[[6~" => ("pagedown", 0),
        "[a" => ("up", shift),
        "[b" => ("down", shift),
        "[c" => ("right", shift),
        "[d" => ("left", shift),
        "[e" => ("clear", shift),
        "[2$" => ("insert", shift),
        "[3$" => ("delete", shift),
        "[5$" => ("pageup", shift),
        "[6$" => ("pagedown", shift),
        "[7$" => ("home", shift),
        "[8$" => ("end", shift),
        "Oa" => ("up", ctrl),
        "Ob" => ("down", ctrl),
        "Oc" => ("right", ctrl),
        "Od" => ("left", ctrl),
        "Oe" => ("clear", ctrl),
        "[2^" => ("insert", ctrl),
        "[3^" => ("delete", ctrl),
        "[5^" => ("pageup", ctrl),
        "[6^" => ("pagedown", ctrl),
        "[7^" => ("home", ctrl),
        "[8^" => ("end", ctrl),
        "[Z" => ("tab", shift),
        _ => ("undefined", 0),
    };
    Key {
        name: Name::Word(name),
        ctrl: modifier & 4 != 0 || more == ctrl,
        meta: modifier & 10 != 0,
        shift: modifier & 1 != 0 || more == shift,
        code: Some(code),
        escaped: true,
    }
}

// ---- the decoder ---------------------------------------------------------------------------------------------------

/// The models of the key objects, and the object that stands for the generator of node.
pub(super) fn make_models<'s>(cx: &mut Cx<'s>, r: R<'s>) -> JsResult<()> {
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let mut fields = [(cx.key("code"), Local::undefined()); 6];
    for (field, name) in fields.iter_mut().zip(KEY_NAMES) {
        field.0 = cx.key(name);
    }
    let short = cx.new_template(proto, fields.get(..5).unwrap_or_default());
    r.put(cx, It::KeyLike, short)?;
    let long = cx.new_template(proto, &fields);
    r.put(cx, It::CodeKeyLike, long)?;
    let generators = cx.intrinsic(IntrinsicId::GeneratorPrototype);
    let proto = cx.new_object_with_proto(generators);
    r.put(cx, It::Generator, proto)
}

/// A new key object with the sequence `s`.
fn key_object<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    s: Local<'s>,
    key: &Key,
) -> JsResult<Local<'s, JsObject>> {
    let name = match key.name {
        Name::None => Local::undefined(),
        Name::Word(w) => cx.key(w).value(),
        Name::Letter(c) => cx.new_string_latin1(&[c])?.into(),
    };
    let [ctrl, meta, shift] = [key.ctrl, key.meta, key.shift].map(Local::boolean);
    let mut values = [s, name, ctrl, meta, shift, Local::undefined()];
    let (like, n) = match &key.code {
        None => (It::KeyLike, 5),
        Some(code) => {
            values[5] = text(cx, code)?;
            (It::CodeKeyLike, 6)
        }
    };
    let values = values.get(..n).unwrap_or_default();
    if let Some(like) = r.item(cx, like).as_object()
        && let Some(o) = cx.new_object_from(like, values)
    {
        return Ok(o);
    }
    let o = cx.new_object();
    for (name, v) in KEY_NAMES.into_iter().zip(values) {
        cx.create_data_property_or_throw(o, name, *v)?;
    }
    Ok(o)
}

/// `stream[ESCAPE_DECODER] = emitKeys(stream)`.
fn new_decoder<'s>(cx: &mut Cx<'s>, r: R<'s>, state: OwnState<'s>) -> JsResult<()> {
    let empty = cx.new_string("")?.into();
    let decoder = r.state(cx, &[Local::int32(IDLE), empty]);
    state.put(cx, DECODER, decoder.0.into());
    let proto = r.item(cx, It::Generator);
    let shown = cx.new_object_with_proto(proto);
    let stream = state.item(cx, STREAM);
    set_fld(cx, r, stream, It::KEscapeDecoder, shown)
}

/// `stream[ESCAPE_DECODER].next(ch)`; an empty `ch` says that the time is over.
fn feed<'s>(cx: &mut Cx<'s>, r: R<'s>, state: OwnState<'s>, ch: &[u16]) -> JsResult<()> {
    let Some(decoder) = state.item(cx, DECODER).as_array().map(OwnState) else {
        return Ok(());
    };
    match decoder.item(cx, PHASE).as_int32() {
        Some(IDLE) => {}
        Some(RUNNING) => return Err(cx.throw_type_error("Generator is already running")),
        _ => return Ok(()),
    }
    let mut sequence = units(cx, decoder.item(cx, WAITING))?;
    let was_empty = sequence.is_empty();
    sequence.extend_from_slice(ch);
    let Some(key) = parse(&sequence, ch.is_empty()) else {
        let waiting = text(cx, &sequence)?;
        decoder.put(cx, WAITING, waiting);
        return Ok(());
    };
    if !was_empty {
        let empty = cx.new_string("")?.into();
        decoder.put(cx, WAITING, empty);
    }
    let has_key = !sequence.is_empty() && (key.name != Name::None || key.escaped);
    if !has_key && edit::char_at(&sequence, 0.0) != sequence.len() {
        return Ok(());
    }
    let s = text(cx, &sequence)?;
    let object = key_object(cx, r, s, &key)?.into();
    let s = match key.escaped {
        true => Local::undefined(),
        false => s,
    };
    let stream = state.item(cx, STREAM);
    decoder.put(cx, PHASE, Local::int32(RUNNING));
    let done = emit(cx, r, stream, It::NEventKeypress, &[s, object]);
    let phase = if done.is_ok() { IDLE } else { DEAD };
    decoder.put(cx, PHASE, Local::int32(phase));
    done.map(drop)
}

// ---- the stream ------------------------------------------------------------------------------------------------------

/// `emitKeypressEvents(stream, iface = {})`.
pub(super) fn emit_keypress_events_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let this = match args.get(1).is_undefined() {
        true => cx.new_object().into(),
        false => args.get(1),
    };
    watch(cx, r, args.get(0), this)?;
    Ok(Local::undefined())
}

pub(super) fn watch<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    stream: Local<'s>,
    this: Local<'s>,
) -> JsResult<()> {
    let has = fld(cx, r, stream, It::KKeypressDecoder)?;
    if cx.to_boolean(has) {
        return Ok(());
    }
    let class = r.item(cx, It::Decoder);
    let utf8 = r.item(cx, It::Utf8);
    let decoder = cx.construct(class, &[utf8], class)?;
    set_fld(cx, r, stream, It::KKeypressDecoder, decoder)?;
    let none = Local::undefined();
    let state = r.state(cx, &[stream, this, none, none, none, none, none]);
    new_decoder(cx, r, state)?;
    let mut timeout = read(cx, this, "escapeCodeTimeout")?;
    if timeout.is_undefined() {
        timeout = Local::int32(interface::ESCAPE_CODE_TIMEOUT);
    }
    state.put(cx, TIMEOUT, timeout);
    let on_data = cx.new_builtin_closure(on_data, "onData", 1, state.0);
    state.put(cx, ON_DATA, on_data.into());
    let on_listener = cx.new_builtin_closure(on_new_listener, "onNewListener", 1, state.0);
    state.put(cx, ON_LISTENER, on_listener.into());
    match has_reader(cx, r, stream)? {
        true => listen(cx, stream, ["on", "data"], on_data.into()),
        false => listen(cx, stream, ["on", "newListener"], on_listener.into()),
    }
}

/// `stream.listenerCount('keypress') > 0`.
fn has_reader<'s>(cx: &mut Cx<'s>, r: R<'s>, stream: Local<'s>) -> JsResult<bool> {
    let event = r.item(cx, It::NEventKeypress);
    let n = invoke(cx, stream, "listenerCount", &[event])?;
    Ok(cx.to_number(n)? > 0.0)
}

/// `stream[method](event, f)`.
fn listen<'s>(
    cx: &mut Cx<'s>,
    stream: Local<'s>,
    [method, event]: [&str; 2],
    f: Local<'s>,
) -> JsResult<()> {
    let event = cx.key(event).value();
    invoke(cx, stream, method, &[event, f]).map(drop)
}

fn on_new_listener<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, state) = R::bound(cx, &args)?;
    let event = r.item(cx, It::NEventKeypress);
    if cx.is_strictly_equal(args.get(0), event) {
        let stream = state.item(cx, STREAM);
        let on_data = state.item(cx, ON_DATA);
        listen(cx, stream, ["on", "data"], on_data)?;
        let this = state.item(cx, ON_LISTENER);
        listen(cx, stream, ["removeListener", "newListener"], this)?;
    }
    Ok(Local::undefined())
}

fn on_data<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let done = Local::undefined();
    let (r, state) = R::bound(cx, &args)?;
    let stream = state.item(cx, STREAM);
    if !has_reader(cx, r, stream)? {
        // Nobody listens any more.
        let this = state.item(cx, ON_DATA);
        listen(cx, stream, ["removeListener", "data"], this)?;
        let on_listener = state.item(cx, ON_LISTENER);
        listen(cx, stream, ["on", "newListener"], on_listener)?;
        return Ok(done);
    }
    let decoder = fld(cx, r, stream, It::KKeypressDecoder)?;
    let string = invoke(cx, decoder, "write", &[args.get(0)])?;
    if !cx.to_boolean(string) {
        return Ok(done);
    }
    let timer = state.item(cx, TIMER);
    if !timer.is_undefined() {
        r.timer(cx, timers::clear_timeout, &[timer])?;
    }
    let all = units(cx, string)?;
    let this = state.item(cx, INTERFACE);
    let is_one = edit::char_at(&all, 0.0) == all.len();
    set_fld(cx, r, this, It::KSawKeyPress, Local::boolean(is_one))?;
    write(cx, this, "isCompletionEnabled", Local::boolean(false))?;
    let mut at = 0;
    while at < all.len() {
        cx.poll_interrupt()?;
        let end = at + edit::char_at(&all, at as f64);
        let ch = all.get(at..end).unwrap_or_default();
        at = end;
        let is_last = at == all.len();
        if is_last {
            write(cx, this, "isCompletionEnabled", Local::boolean(true))?;
        }
        let mut fed = feed(cx, r, state, ch);
        if fed.is_ok() && is_last && ch == [ESCAPE] {
            fed = start_timer(cx, r, state);
        }
        if let Err(t) = fed {
            // A listener threw: the next key needs a new decoder.
            let e = cx.catch_exception(t)?;
            new_decoder(cx, r, state)?;
            return Err(cx.throw(e));
        }
    }
    Ok(done)
}

/// The ESC can be a key, or the first byte of a sequence whose rest comes soon.
fn start_timer<'s>(cx: &mut Cx<'s>, r: R<'s>, state: OwnState<'s>) -> JsResult<()> {
    let trigger = cx.new_builtin_closure(trigger_escape, "triggerEscape", 0, state.0);
    let timeout = state.item(cx, TIMEOUT);
    let timer = r.timer(cx, timers::set_timeout, &[trigger.into(), timeout])?;
    state.put(cx, TIMER, timer);
    Ok(())
}

fn trigger_escape<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, state) = R::bound(cx, &args)?;
    feed(cx, r, state, &[])?;
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use super::{Key, Name, parse};

    fn key(s: &str) -> Option<Key> {
        parse(&s.encode_utf16().collect::<Vec<u16>>(), false)
    }

    /// The name, then `c`, `m`, `s` for the modifiers, then the code.
    fn shown(k: Option<Key>) -> String {
        let Some(k) = k else {
            return "more".into();
        };
        let name = match k.name {
            Name::None => "-".into(),
            Name::Word(w) => w.to_string(),
            Name::Letter(c) => char::from(c).to_string(),
        };
        let marks: String = [(k.ctrl, 'c'), (k.meta, 'm'), (k.shift, 's')]
            .into_iter()
            .filter_map(|(on, c)| on.then_some(c))
            .collect();
        let code = k
            .code
            .map_or(String::new(), |c| String::from_utf16_lossy(&c));
        format!("{name} {marks} {code}").trim_end().to_string()
    }

    #[test]
    fn sequences() {
        for (s, want) in [
            ("a", "a"),
            ("A", "a s"),
            ("\u{3}", "c c"),
            ("\u{0}", "` c"),
            (".", "-"),
            ("\r", "return"),
            ("\u{1b}", "more"),
            ("\u{1b}\u{1b}", "more"),
            ("\u{1b}a", "a m"),
            ("\u{1b}\r", "return m"),
            ("\u{1b}.", "- m"),
            ("\u{1b}O", "more"),
            ("\u{1b}OP", "f1  OP"),
            ("\u{1b}O5", "more"),
            ("\u{1b}O5P", "f1 c OP"),
            ("\u{1b}[", "more"),
            ("\u{1b}[A", "up  [A"),
            ("\u{1b}\u{1b}[A", "up  [A"),
            ("\u{1b}[5", "more"),
            ("\u{1b}[5~", "pageup  [5~"),
            ("\u{1b}[1;5C", "right c [C"),
            ("\u{1b}[5C", "right c [C"),
            ("\u{1b}[24;5~", "f12 c [24~"),
            ("\u{1b}[24;2^", "undefined s [24^"),
            ("\u{1b}[200~", "paste-start  [200~"),
            ("\u{1b}[[A", "f1  [[A"),
            ("\u{1b}[[5~", "pageup  [[5~"),
            ("\u{1b}[Z", "tab s [Z"),
            ("\u{1b}[2$", "insert s [2$"),
            ("\u{1b}Oa", "up c Oa"),
            ("\u{1b}[1;x", "undefined  [1;x"),
            ("\u{1b}[123;4~", "undefined  [123;4~"),
        ] {
            assert_eq!(shown(key(s)), want, "{s:?}");
        }
    }

    #[test]
    fn the_time_is_over() {
        let end = |s: &str| shown(parse(&s.encode_utf16().collect::<Vec<u16>>(), true));
        assert_eq!(end("\u{1b}"), "escape m");
        assert_eq!(end("\u{1b}\u{1b}"), "escape m");
        assert_eq!(end(""), "-");
        assert_eq!(key("\u{1b}\u{1f600}").map(|k| k.name), Some(Name::None));
    }
}
