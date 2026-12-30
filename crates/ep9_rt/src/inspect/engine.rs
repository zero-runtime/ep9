//! The engine of the protocol agent: `ep9_vm::debug` and the values of the program.
//!
//! A value goes to the client as a `Runtime.RemoteObject`: a primitive as itself, an object as a
//! handle (`value.<n>`) with a description. A handle keeps its object alive until its group goes
//! ([`Handles`]). To describe an object no code of the program runs: no getter, no proxy trap, no
//! `toString` of its own. (Exceptions: `returnByValue` reads getters, as V8 does; the flags of a
//! regular expression that the program gave a getter such as `global`.)
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use ep9_inspector::agent::{
    self, Control, Engine, Evaluation, Failure, FrameNote, LocationKind, PAUSE_GROUP,
    PropertyFilter, Script,
};
use ep9_inspector::json::Json;
use ep9_inspector::session::{
    self, Binding, BindingHome, ExceptionPauses, Position, Refusal, ScriptId, Tier,
};
use ep9_vm::debug::{self, DebugCx, Debugger, PauseOnThrow, PlaceKind, WriteError};
use ep9_vm::{
    Cx, IntoKey, IntrinsicId, JsKey, JsObject, JsResult, Local, ObjectClass, PromiseState,
    PropertyDescriptor,
};

/// The frames that a pause lists. A deeper one is there, but no client shows so many.
const MAX_FRAMES: usize = 1000;
/// The values of `console` calls that stay alive for the client, as V8 keeps 1,000 messages.
const MAX_CONSOLE: usize = 1000;
/// The objects of one answer by value.
const MAX_COPIED: usize = 1_000_000;
/// The nesting of an answer by value.
const MAX_DEPTH: usize = 200;
/// The prototypes that a search of a `constructor` follows.
const MAX_PROTOTYPES: usize = 1000;

/// The handles of a client by their group. The values themselves are roots of the VM
/// (`Cx::debug_hold`).
#[derive(Default)]
pub(super) struct Handles {
    groups: HashMap<u32, String>,
    console: VecDeque<u32>,
}

/// The group of the arguments of `console` calls, as in V8.
pub(super) const CONSOLE_GROUP: &str = "console";

impl Handles {
    /// The oldest handles of `console` calls that are too many now.
    pub(super) fn old_console(&mut self, new: &[u32]) -> Vec<u32> {
        self.console.extend(new);
        let many = self.console.len().saturating_sub(MAX_CONSOLE);
        let old: Vec<u32> = self.console.drain(..many).collect::<Vec<_>>();
        for id in &old {
            self.groups.remove(id);
        }
        old
    }
}

/// The debugger with the program stopped.
pub(super) struct Stopped<'a, 'c, 's> {
    pub(super) cx: &'a mut DebugCx<'c, 's>,
    pub(super) handles: &'a RefCell<Handles>,
}

/// The debugger while the program runs.
pub(super) struct Running<'a>(pub(super) &'a Debugger<'a>);

fn position(p: debug::Place) -> Position {
    Position {
        line: p.line,
        column: p.column,
    }
}

impl Control for Running<'_> {
    fn script_count(&self) -> u32 {
        self.0.script_count()
    }

    fn script(&self, id: u32) -> Option<Script> {
        let s = self.0.script(id)?;
        Some(Script {
            url: s.url,
            module: s.module,
            length: s.length,
            end: position(s.end),
        })
    }

    fn forget_ended(&self) {
        self.0.forget_ended();
    }

    fn source(&self, id: u32) -> Option<String> {
        self.0.source(id).map(str::to_owned)
    }

    fn arm(&self, script: u32, at: Position, condition: Option<&str>) -> Option<(u32, Position)> {
        let set = self
            .0
            .set_breakpoint(script, at.line, at.column, condition)?;
        Some((set.0, position(set.1)))
    }

    fn disarm(&self, id: u32) {
        self.0.remove_breakpoint(id);
    }

    fn locations(
        &self,
        script: u32,
        from: Position,
        to: Option<Position>,
    ) -> Vec<(Position, LocationKind)> {
        let to = to.map(|to| (to.line, to.column));
        let found = self.0.places(script, (from.line, from.column), to);
        let kind = |k| match k {
            PlaceKind::Statement => LocationKind::Statement,
            PlaceKind::Debugger => LocationKind::Debugger,
            PlaceKind::Return => LocationKind::Return,
            PlaceKind::Call => LocationKind::Call,
        };
        let found = found.into_iter().map(|(p, k)| (position(p), kind(k)));
        found.collect::<Vec<_>>()
    }

    fn set_active(&self, active: bool) {
        self.0.set_breakpoints_active(active);
    }

    fn pause_on_throw(&self, mode: ExceptionPauses) {
        self.0.pause_on_throw(match mode {
            ExceptionPauses::None => PauseOnThrow::None,
            ExceptionPauses::Uncaught => PauseOnThrow::Uncaught,
            ExceptionPauses::Caught | ExceptionPauses::All => PauseOnThrow::All,
        });
    }

    fn request_pause(&self) {
        self.0.request_pause();
    }

    fn break_on_start(&self) {
        self.0.break_on_start();
    }

    fn connect(&self) {
        self.0.connect();
    }

    fn disconnect(&self) {
        self.0.disconnect();
    }
}

impl Control for Stopped<'_, '_, '_> {
    fn script_count(&self) -> u32 {
        Running(&self.cx.debugger()).script_count()
    }

    fn script(&self, id: u32) -> Option<Script> {
        Running(&self.cx.debugger()).script(id)
    }

    fn forget_ended(&self) {
        Running(&self.cx.debugger()).forget_ended();
    }

    fn source(&self, id: u32) -> Option<String> {
        Running(&self.cx.debugger()).source(id)
    }

    fn arm(&self, script: u32, at: Position, condition: Option<&str>) -> Option<(u32, Position)> {
        Running(&self.cx.debugger()).arm(script, at, condition)
    }

    fn disarm(&self, id: u32) {
        Running(&self.cx.debugger()).disarm(id);
    }

    fn locations(
        &self,
        script: u32,
        from: Position,
        to: Option<Position>,
    ) -> Vec<(Position, LocationKind)> {
        Running(&self.cx.debugger()).locations(script, from, to)
    }

    fn set_active(&self, active: bool) {
        Running(&self.cx.debugger()).set_active(active);
    }

    fn pause_on_throw(&self, mode: ExceptionPauses) {
        Running(&self.cx.debugger()).pause_on_throw(mode);
    }

    fn request_pause(&self) {
        Running(&self.cx.debugger()).request_pause();
    }

    fn break_on_start(&self) {
        Running(&self.cx.debugger()).break_on_start();
    }

    fn connect(&self) {
        Running(&self.cx.debugger()).connect();
    }

    fn disconnect(&self) {
        Running(&self.cx.debugger()).disconnect();
    }
}

/// The `n` of a handle `value.<n>`.
fn handle_id(object: &str) -> Result<u32, Failure> {
    let id = object
        .strip_prefix("value.")
        .and_then(|n| n.parse::<u32>().ok());
    id.ok_or_else(|| Failure::server("Invalid remote object id"))
}

impl<'a, 's> Stopped<'a, '_, 's> {
    /// The value of a throw, for the pause at it.
    pub(super) fn thrown(&mut self, v: Local<'s>) -> Json {
        self.describe(v, PAUSE_GROUP, false)
    }

    fn describer(&self, group: &str, preview: bool) -> Describer<'a> {
        Describer {
            handles: self.handles,
            group: group.to_owned(),
            preview,
            made: Vec::new(),
        }
    }

    fn describe(&mut self, v: Local<'s>, group: &str, preview: bool) -> Json {
        self.describer(group, preview).describe(self.cx.cx(), v)
    }

    /// The object of a handle and its group.
    fn held(&mut self, object: &str) -> Result<(Local<'s>, String), Failure> {
        let id = handle_id(object)?;
        let group = self.handles.borrow().groups.get(&id).cloned();
        let value = self.cx.cx().debug_held(id);
        value
            .zip(group)
            .ok_or_else(|| Failure::server("Could not find object with given id"))
    }

    /// The value of a `Runtime.CallArgument`.
    fn argument(&mut self, a: &Json) -> Result<Local<'s>, Failure> {
        if let Some(id) = a.get("objectId") {
            return Ok(self.held(id.as_str().unwrap_or_default())?.0);
        }
        let text = match (a.get("unserializableValue"), a.get("value")) {
            (Some(text), _) => {
                let text = text.as_str().unwrap_or_default();
                let digits = text.strip_suffix('n').unwrap_or_default();
                let digits = digits.strip_prefix('-').unwrap_or(digits);
                let is_bigint = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
                if !is_bigint && !matches!(text, "-0" | "NaN" | "Infinity" | "-Infinity") {
                    return Err(Failure::server(
                        "Couldn't parse value object in call argument",
                    ));
                }
                text.to_owned()
            }
            (None, None) => return Ok(Local::undefined()),
            (None, Some(value)) => {
                let mut text = String::from("(");
                value.write(&mut text);
                text.push(')');
                text
            }
        };
        self.cx
            .evaluate(&text)
            .map_err(|_| Failure::server("Couldn't parse value object in call argument"))
    }
}

impl Engine for Stopped<'_, '_, '_> {
    fn evaluate(&mut self, frame: Option<usize>, e: &Evaluation) -> Result<Json, Failure> {
        let result = match frame {
            Some(frame) => self.cx.evaluate_in_frame(frame, &e.expression),
            None => self.cx.evaluate(&e.expression),
        };
        let threw = result.is_err();
        let (Ok(value) | Err(value)) = result;
        let result = if e.by_value && !threw && value.as_object().is_some() {
            let mut left = MAX_COPIED;
            let value = by_value(self.cx.cx(), value, 0, &mut left)?;
            Json::object([("type", Some("object".into())), ("value", Some(value))])
        } else {
            self.describe(value, &e.group, e.preview)
        };
        let details = threw.then(|| agent::exception_details(result.clone(), None));
        Ok(Json::object([
            ("result", Some(result)),
            ("exceptionDetails", details),
        ]))
    }

    fn properties(&mut self, object: &str, which: PropertyFilter) -> Result<Json, Failure> {
        let (value, group) = self.held(object)?;
        let mut d = self.describer(&group, which.preview);
        Ok(match value.as_object() {
            Some(o) => d.properties(self.cx.cx(), o, which),
            None => Json::object([("result", Some(Vec::<Json>::new().into()))]),
        })
    }

    fn scope_properties(&mut self, frame: usize, scope: usize, which: PropertyFilter) -> Json {
        let mut d = self.describer(PAUSE_GROUP, which.preview);
        if let Some(object) = self.cx.scope_object(frame, scope) {
            return match object.as_object() {
                Some(o) => d.properties(self.cx.cx(), o, which),
                None => Json::object([("result", Some(Vec::<Json>::new().into()))]),
            };
        }
        let mut list: Vec<Json> = Vec::new();
        if !which.accessors {
            self.cx.for_each_binding(frame, scope, |cx, name, value| {
                // A binding that is not initialized has no value, as in V8.
                let value = d.describe(cx, value.unwrap_or(Local::undefined()));
                list.push(data_property(name, value));
            });
        }
        Json::object([("result", Some(list.into()))])
    }

    fn write(&mut self, frame: usize, scope: usize, name: &str, to: &Json) -> Result<(), Failure> {
        let value = self.argument(to)?;
        self.cx
            .write(frame, scope, name, value)
            .map_err(|e| match e {
                WriteError::NoBinding => Refusal::UnknownVariable.into(),
                WriteError::FrameNotInterpreted => Refusal::FrameNotT0(Tier::Jit).into(),
                WriteError::NotWritable => Refusal::ObjectScope(session::ScopeKind::Global).into(),
            })
    }

    fn release(&mut self, object: &str) -> Result<(), Failure> {
        let id = handle_id(object)?;
        self.handles.borrow_mut().groups.remove(&id);
        self.cx.debugger().release(id);
        Ok(())
    }

    fn release_group(&mut self, group: &str) {
        let debugger = self.cx.debugger();
        self.handles.borrow_mut().groups.retain(|&id, g| {
            if g == group {
                debugger.release(id);
            }
            g != group
        });
    }

    fn release_all(&mut self) {
        self.cx.debugger().release_all();
        *self.handles.borrow_mut() = Handles::default();
    }

    fn frames(&mut self) -> Vec<FrameNote> {
        let mut frames = self.cx.frames();
        frames.truncate(MAX_FRAMES);
        let note = |(i, f): (usize, debug::Frame)| {
            let mut scopes: Vec<session::Scope> = Vec::new();
            let mut ranges: Vec<(String, Option<(Position, Position)>)> = Vec::new();
            for s in self.cx.scopes(i) {
                let bindings = s.bindings.into_iter().map(|(name, home)| Binding {
                    name,
                    home: match home {
                        debug::BindingHome::Frame => BindingHome::Frame,
                        debug::BindingHome::Context => BindingHome::Context,
                        debug::BindingHome::Module => BindingHome::Module,
                        debug::BindingHome::Script => BindingHome::Script,
                    },
                });
                scopes.push(session::Scope {
                    kind: match s.kind {
                        debug::ScopeKind::Local => session::ScopeKind::Local,
                        debug::ScopeKind::Block => session::ScopeKind::Block,
                        debug::ScopeKind::Catch => session::ScopeKind::Catch,
                        debug::ScopeKind::Closure => session::ScopeKind::Closure,
                        debug::ScopeKind::With => session::ScopeKind::With,
                        debug::ScopeKind::Module => session::ScopeKind::Module,
                        debug::ScopeKind::Script => session::ScopeKind::Script,
                        debug::ScopeKind::Global => session::ScopeKind::Global,
                    },
                    bindings: bindings.collect::<Vec<_>>(),
                });
                let range = s.range.map(|(a, b)| (position(a), position(b)));
                ranges.push((s.name, range));
            }
            let this = self.cx.this(i);
            FrameNote {
                function: f.function,
                start: position(f.start),
                this: self.describe(this, PAUSE_GROUP, false),
                frame: session::Frame {
                    tier: if f.writable { Tier::T0 } else { Tier::Jit },
                    script: ScriptId(f.place.script),
                    at: position(f.place),
                    scopes,
                },
                ranges,
            }
        };
        frames.into_iter().enumerate().map(note).collect::<Vec<_>>()
    }
}

/// The value of `f`, `None` if it throws.
pub(super) fn quiet<'s, T>(
    cx: &mut Cx<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<T>,
) -> Option<T> {
    match f(cx) {
        Ok(v) => Some(v),
        Err(t) => {
            // A termination stays: the pause sees it.
            let _ = cx.catch_exception(t);
            None
        }
    }
}

fn data_property(name: &str, value: Json) -> Json {
    Json::object([
        ("name", Some(name.into())),
        ("value", Some(value)),
        ("writable", Some(true.into())),
        ("configurable", Some(true.into())),
        ("enumerable", Some(true.into())),
        ("isOwn", Some(true.into())),
    ])
}

/// The value of the own data property `key`: no getter, no trap.
fn own_data<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: impl IntoKey<'s>,
) -> Option<Local<'s>> {
    if cx.is_proxy(o) {
        return None;
    }
    quiet(cx, |cx| cx.get_own_property(o, key))??.value
}

fn text_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Option<String> {
    let s = v.as_string()?;
    quiet(cx, |cx| cx.to_rust_string(s))
}

/// The name of the first `constructor` on the prototype chain. If that is `Object` or if there is
/// none: the first `Symbol.toStringTag` (as for `Math`), else `Object`.
fn class_name<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> String {
    let mut at = Some(o);
    let mut tag: Option<String> = None;
    let symbols = cx.intrinsic(IntrinsicId::Symbol);
    let key = own_data(cx, symbols, "toStringTag");
    let key = key.and_then(|k| quiet(cx, |cx| cx.to_property_key(k)));
    for _ in 0..MAX_PROTOTYPES {
        let Some(here) = at.filter(|&h| !cx.is_proxy(h)) else {
            break;
        };
        let constructor = own_data(cx, here, "constructor").filter(Local::is_callable);
        if let Some(f) = constructor.and_then(|f| f.as_object())
            && let Some(name) = own_data(cx, f, "name")
            && let Some(name) = text_of(cx, name).filter(|n| !n.is_empty())
        {
            return tag.filter(|_| name == "Object").unwrap_or(name);
        }
        if tag.is_none() {
            let value = key.and_then(|k| own_data(cx, here, k));
            tag = value.and_then(|v| text_of(cx, v)).filter(|t| !t.is_empty());
        }
        at = quiet(cx, |cx| cx.get_prototype_of(here)).and_then(|p| p.as_object());
    }
    tag.unwrap_or_else(|| "Object".to_owned())
}

/// The text that the built-in method or getter `name` of `proto` gives for `o`; `None` if the program
/// put another function in its place.
fn ask<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    proto: IntrinsicId,
    key: &str,
    name: &str,
) -> Option<String> {
    let proto = cx.intrinsic(proto);
    let d = quiet(cx, |cx| cx.get_own_property(proto, key))??;
    let f = d.value.or(d.get)?;
    let own = cx.initial_name(f.as_function()?)?;
    quiet(cx, |cx| {
        if cx.to_rust_string(own)? != name {
            return Ok(None);
        }
        let text = cx.call(f, o, &[])?;
        cx.to_rust_string(text).map(Some)
    })?
}

/// What a client shows of an object.
struct Look {
    subtype: Option<&'static str>,
    class: String,
    description: String,
}

fn look<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> Look {
    if let Some((target, _)) = cx.proxy_parts(o) {
        let inner = target.as_object().filter(|&t| !cx.is_proxy(t));
        let class = inner.map_or("Object".to_owned(), |t| class_name(cx, t));
        return Look {
            subtype: Some("proxy"),
            description: format!("Proxy({class})"),
            class,
        };
    }
    if cx.is_strictly_equal(o, cx.global()) {
        return Look {
            subtype: None,
            class: "global".into(),
            description: "global".into(),
        };
    }
    let class = class_name(cx, o);
    let sized = |subtype, n: Option<u64>| Look {
        subtype: Some(subtype),
        description: format!("{class}({})", n.unwrap_or(0)),
        class: class.clone(),
    };
    if cx.is_array(o) {
        let n = own_data(cx, o, "length").and_then(|n| n.as_number());
        return sized("array", n.map(|n| n as u64));
    }
    if cx.typed_array_element(o).is_some() {
        let n = quiet(cx, |cx| cx.typed_array_length(o)).flatten();
        return sized("typedarray", n);
    }
    if cx.is_array_buffer(o) || cx.is_shared_array_buffer(o) {
        let n = quiet(cx, |cx| cx.array_buffer_byte_length(o));
        return sized("arraybuffer", n);
    }
    if cx.is_data_view(o) {
        let n = quiet(cx, |cx| cx.data_view_byte_length(o)).flatten();
        return sized("dataview", n);
    }
    let named = |subtype, description: Option<String>| Look {
        subtype,
        description: description.unwrap_or_else(|| class.clone()),
        class: class.clone(),
    };
    if cx.is_error(o) {
        let stack = cx.stack_text(o);
        return named(Some("error"), stack);
    }
    match cx.object_class(o) {
        Some(c @ (ObjectClass::Map | ObjectClass::Set)) => {
            let n = quiet(cx, |cx| cx.collection_size(o, c));
            let subtype = if c == ObjectClass::Map { "map" } else { "set" };
            sized(subtype, n.map(|n| n as u64))
        }
        Some(ObjectClass::Date) => {
            let text = ask(cx, o, IntrinsicId::DatePrototype, "toString", "toString");
            named(Some("date"), text)
        }
        Some(ObjectClass::RegExp) => {
            let proto = IntrinsicId::RegExpPrototype;
            let source = ask(cx, o, proto, "source", "get source");
            let flags = ask(cx, o, proto, "flags", "get flags").unwrap_or_default();
            named(Some("regexp"), source.map(|s| format!("/{s}/{flags}")))
        }
        Some(ObjectClass::Promise) => named(Some("promise"), None),
        Some(ObjectClass::WeakMap) => named(Some("weakmap"), None),
        Some(ObjectClass::WeakSet) => named(Some("weakset"), None),
        Some(ObjectClass::MapIterator | ObjectClass::SetIterator) => named(Some("iterator"), None),
        _ => named(None, None),
    }
}

/// `value` of a number, or `unserializableValue` for one with no JSON; and its text.
fn number(n: f64) -> (Option<Json>, Option<Json>, String) {
    let text = if n == 0.0 && n.is_sign_negative() {
        "-0".to_owned()
    } else if n.is_nan() {
        "NaN".to_owned()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else {
        return (Some(n.into()), None, js_number(n));
    };
    (None, Some(text.as_str().into()), text)
}

/// The text of a finite number as JS writes it, for the numbers that Rust writes in another way.
fn js_number(n: f64) -> String {
    if n != 0.0 && !(1e-6..1e21).contains(&n.abs()) {
        let text = format!("{n:e}");
        return match text.split_once('e') {
            Some((digits, exponent)) if !exponent.starts_with('-') => {
                format!("{digits}e+{exponent}")
            }
            _ => text,
        };
    }
    format!("{n}")
}

/// Makes the `Runtime.RemoteObject`s of one answer.
pub(super) struct Describer<'a> {
    pub(super) handles: &'a RefCell<Handles>,
    pub(super) group: String,
    pub(super) preview: bool,
    /// The handles that it made.
    pub(super) made: Vec<u32>,
}

impl Describer<'_> {
    fn hold<'s>(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> Json {
        let id = cx.debug_hold(v);
        let group = self.group.clone();
        self.handles.borrow_mut().groups.insert(id, group);
        self.made.push(id);
        format!("value.{id}").into()
    }

    pub(super) fn describe<'s>(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> Json {
        let simple = |kind: &str, value: Option<Json>| {
            Json::object([("type", Some(kind.into())), ("value", value)])
        };
        if v.is_undefined() {
            return simple("undefined", None);
        }
        if v.is_null() {
            return Json::object([
                ("type", Some("object".into())),
                ("subtype", Some("null".into())),
                ("value", Some(Json::Null)),
            ]);
        }
        if let Some(b) = v.as_bool() {
            return simple("boolean", Some(b.into()));
        }
        if let Some(n) = v.as_number() {
            let (value, other, text) = number(n);
            return Json::object([
                ("type", Some("number".into())),
                ("value", value),
                ("unserializableValue", other),
                ("description", Some(text.into())),
            ]);
        }
        if v.is_string() {
            let text = text_of(cx, v).unwrap_or_default();
            return simple("string", Some(text.into()));
        }
        if let Some(s) = v.as_symbol() {
            let text = quiet(cx, |cx| {
                let d = cx.descriptive_string(s)?;
                cx.to_rust_string(d)
            });
            return Json::object([
                ("type", Some("symbol".into())),
                ("description", Some(text.unwrap_or_default().into())),
                ("objectId", Some(self.hold(cx, v))),
            ]);
        }
        let Some(o) = v.as_object() else {
            let text = quiet(cx, |cx| {
                let digits = cx.bigint_to_string(v, 10)?;
                cx.to_rust_string(digits)
            });
            let text = format!("{}n", text.unwrap_or_default());
            return Json::object([
                ("type", Some("bigint".into())),
                ("unserializableValue", Some(text.as_str().into())),
                ("description", Some(text.into())),
            ]);
        };
        if v.is_callable() && !cx.is_proxy(o) {
            return Json::object([
                ("type", Some("function".into())),
                ("className", Some(class_name(cx, o).into())),
                ("description", Some(function_text(cx, o).into())),
                ("objectId", Some(self.hold(cx, v))),
            ]);
        }
        let look = look(cx, o);
        let preview = self.preview.then(|| preview(cx, o, &look));
        Json::object([
            (
                "type",
                Some(
                    if v.is_callable() {
                        "function"
                    } else {
                        "object"
                    }
                    .into(),
                ),
            ),
            ("subtype", look.subtype.map(Json::from)),
            ("className", Some(look.class.into())),
            ("description", Some(look.description.into())),
            ("objectId", Some(self.hold(cx, v))),
            ("preview", preview),
        ])
    }

    /// The answer of `Runtime.getProperties`.
    fn properties<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        which: PropertyFilter,
    ) -> Json {
        let mut list: Vec<Json> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut at = Some(o);
        let mut own = true;
        while let Some(here) = at.filter(|&h| !cx.is_proxy(h)) {
            let keys = quiet(cx, |cx| cx.own_property_keys(here));
            let count = keys.and_then(|k| own_data(cx, k.into(), "length"));
            for i in 0..count.and_then(|n| n.as_number()).unwrap_or(0.0) as u64 {
                let Some(key) = keys.and_then(|k| quiet(cx, |cx| cx.get_index(k, i))) else {
                    break;
                };
                if let Some(p) = self.property(cx, here, key, own, which.accessors, &mut seen) {
                    list.push(p);
                }
            }
            if which.own {
                break;
            }
            own = false;
            at = quiet(cx, |cx| cx.get_prototype_of(here)).and_then(|p| p.as_object());
        }
        let internal = if which.accessors {
            None
        } else {
            Some(self.internal_properties(cx, o))
        };
        Json::object([
            ("result", Some(list.into())),
            (
                "internalProperties",
                internal.filter(|i| !i.is_empty()).map(Json::from),
            ),
        ])
    }

    fn property<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        key: Local<'s>,
        own: bool,
        accessors: bool,
        seen: &mut std::collections::HashSet<String>,
    ) -> Option<Json> {
        let k: Local<'s, JsKey> = quiet(cx, |cx| cx.to_property_key(key))?;
        let d: PropertyDescriptor<'s> = quiet(cx, |cx| cx.get_own_property(o, k))??;
        let symbol = key.is_symbol().then(|| self.describe(cx, key));
        let name = match &symbol {
            Some(s) => s.get("description").and_then(Json::as_str)?.to_owned(),
            None => text_of(cx, key)?,
        };
        let is_accessor = d.get.is_some() || d.set.is_some();
        if (accessors && !is_accessor) || (symbol.is_none() && !seen.insert(name.clone())) {
            return None;
        }
        let mut half = |cx: &mut Cx<'s>, f: Option<Local<'s>>| {
            f.filter(|f| !f.is_undefined())
                .map(|f| self.describe(cx, f))
        };
        let (mut get, mut set, mut value) = (half(cx, d.get), half(cx, d.set), d.value);
        let mut writable = d.writable;
        // The accessor `stack` of an error is one of the runtime: V8 shows its value.
        if own && is_accessor && name == "stack" && cx.is_error(o) {
            let text = cx
                .stack_text(o)
                .and_then(|s| quiet(cx, |cx| cx.new_string(&s)));
            if let Some(text) = text {
                (get, set, value, writable) = (None, None, Some(text.into()), Some(true));
            }
        }
        Some(Json::object([
            ("name", Some(name.into())),
            ("value", value.map(|v| self.describe(cx, v))),
            ("writable", writable.map(Json::from)),
            ("get", get),
            ("set", set),
            (
                "configurable",
                Some(d.configurable.unwrap_or_default().into()),
            ),
            ("enumerable", Some(d.enumerable.unwrap_or_default().into())),
            ("isOwn", Some(own.into())),
            ("symbol", symbol),
        ]))
    }

    /// The parts of an object that are no properties, by the names of V8.
    fn internal_properties<'s>(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> Vec<Json> {
        let mut list: Vec<Json> = Vec::new();
        let mut add = |name: &str, value: Json| {
            list.push(Json::object([
                ("name", Some(name.into())),
                ("value", Some(value)),
            ]));
        };
        if let Some((target, handler)) = cx.proxy_parts(o) {
            add("[[Handler]]", self.describe(cx, handler));
            add("[[Target]]", self.describe(cx, target));
            let revoked = Local::boolean(handler.is_null());
            add("[[IsRevoked]]", self.describe(cx, revoked));
            return list;
        }
        if let Some(p) = quiet(cx, |cx| cx.get_prototype_of(o)) {
            add("[[Prototype]]", self.describe(cx, p));
        }
        match cx.object_class(o) {
            Some(class @ (ObjectClass::Map | ObjectClass::Set)) => {
                if let Some(entries) = quiet(cx, |cx| entries(cx, o, class)) {
                    add("[[Entries]]", self.describe(cx, entries));
                }
            }
            Some(ObjectClass::Promise) => {
                let state = match quiet(cx, |cx| cx.promise_state(o)) {
                    Some(PromiseState::Fulfilled) => "fulfilled",
                    Some(PromiseState::Rejected) => "rejected",
                    _ => "pending",
                };
                let text = [
                    ("type", Some("string".into())),
                    ("value", Some(state.into())),
                ];
                add("[[PromiseState]]", Json::object(text));
                if let Some(v) = quiet(cx, |cx| cx.promise_result(o)) {
                    add("[[PromiseResult]]", self.describe(cx, v));
                }
            }
            _ => {}
        }
        list
    }
}

/// The entries of a Map or Set as an array of `{ key, value }` or `{ value }`.
fn entries<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, class: ObjectClass) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    let mut cursor = cx.collection_cursor(o, class)?;
    let mut n = 0;
    while let Some((key, value)) = cx.collection_next(&mut cursor) {
        let entry = cx.new_object();
        if class == ObjectClass::Map {
            cx.create_data_property_or_throw(entry, "key", key)?;
        }
        cx.create_data_property_or_throw(entry, "value", value)?;
        cx.create_data_property_index_or_throw(list, n, entry)?;
        n += 1;
    }
    Ok(list.into())
}

fn function_text<'s>(cx: &mut Cx<'s>, f: Local<'s, JsObject>) -> String {
    let source = quiet(cx, |cx| cx.function_source_text(f)).flatten();
    if let Some(text) = source.and_then(|s| text_of(cx, s.into())) {
        return text;
    }
    let name = own_data(cx, f, "name").and_then(|n| text_of(cx, n));
    format!(
        "function {}() {{ [native code] }}",
        name.unwrap_or_default()
    )
}

/// A `Runtime.ObjectPreview`: the first own properties of an object with their values in short.
fn preview<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, look: &Look) -> Json {
    let most = if matches!(look.subtype, Some("array" | "typedarray")) {
        100
    } else {
        5
    };
    let (mut list, mut overflow): (Vec<Json>, bool) = (Vec::new(), false);
    let keys = if cx.is_proxy(o) {
        None
    } else {
        quiet(cx, |cx| cx.own_property_keys(o))
    };
    let count = keys.and_then(|k| own_data(cx, k.into(), "length"));
    for i in 0..count.and_then(|n| n.as_number()).unwrap_or(0.0) as u64 {
        let key = keys.and_then(|k| quiet(cx, |cx| cx.get_index(k, i)));
        let Some((key, name)) = key.and_then(|k| Some((k, text_of(cx, k)?))) else {
            continue;
        };
        let Some(k) = quiet(cx, |cx| cx.to_property_key(key)) else {
            continue;
        };
        let Some(d) = quiet(cx, |cx| cx.get_own_property(o, k)).flatten() else {
            continue;
        };
        if d.enumerable != Some(true) {
            continue;
        }
        if list.len() == most {
            overflow = true;
            break;
        }
        list.push(match d.value {
            Some(v) => short(cx, name, v),
            None => Json::object([
                ("name", Some(name.into())),
                ("type", Some("accessor".into())),
            ]),
        });
    }
    Json::object([
        ("type", Some("object".into())),
        ("subtype", look.subtype.map(Json::from)),
        ("description", Some(look.description.as_str().into())),
        ("overflow", Some(overflow.into())),
        ("properties", Some(list.into())),
    ])
}

/// A `Runtime.PropertyPreview` of a data property.
fn short<'s>(cx: &mut Cx<'s>, name: String, v: Local<'s>) -> Json {
    const MOST: usize = 100;
    let mut subtype = None;
    let mut kind = "object";
    let text = if v.is_null() {
        subtype = Some("null");
        "null".to_owned()
    } else if v.is_undefined() {
        kind = "undefined";
        "undefined".to_owned()
    } else if let Some(b) = v.as_bool() {
        kind = "boolean";
        b.to_string()
    } else if let Some(n) = v.as_number() {
        kind = "number";
        number(n).2
    } else if v.is_string() {
        kind = "string";
        text_of(cx, v).unwrap_or_default()
    } else if let Some(s) = v.as_symbol() {
        kind = "symbol";
        let text = quiet(cx, |cx| {
            let d = cx.descriptive_string(s)?;
            cx.to_rust_string(d)
        });
        text.unwrap_or_default()
    } else if v.is_callable() {
        kind = "function";
        String::new()
    } else if let Some(o) = v.as_object() {
        let look = look(cx, o);
        subtype = look.subtype;
        look.description
    } else {
        kind = "bigint";
        let text = quiet(cx, |cx| {
            let digits = cx.bigint_to_string(v, 10)?;
            cx.to_rust_string(digits)
        });
        format!("{}n", text.unwrap_or_default())
    };
    let text = match text.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", text.get(..end).unwrap_or_default()),
        None => text,
    };
    Json::object([
        ("name", Some(name.into())),
        ("type", Some(kind.into())),
        ("subtype", subtype.map(Json::from)),
        ("value", Some(text.into())),
    ])
}

/// The JSON of a value, as V8 makes it for `returnByValue`: the own enumerable properties, with their
/// getters called; a function is `{}`.
fn by_value<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    depth: usize,
    left: &mut usize,
) -> Result<Json, Failure> {
    let internal = || Failure {
        code: -32603,
        message: "Internal error".to_owned(),
    };
    if depth > MAX_DEPTH || *left == 0 {
        return Err(Failure::server("Object reference chain is too long"));
    }
    *left -= 1;
    if v.is_undefined() || v.is_null() {
        return Ok(Json::Null);
    }
    if let Some(b) = v.as_bool() {
        return Ok(b.into());
    }
    if let Some(n) = v.as_number() {
        return Ok(n.into());
    }
    if v.is_string() {
        return Ok(text_of(cx, v).unwrap_or_default().into());
    }
    let o = v
        .as_object()
        .ok_or_else(|| Failure::server("Object couldn't be returned by value"))?;
    if v.is_callable() {
        return Ok(Json::Object(Vec::new()));
    }
    let is_array = cx.is_array(o);
    let keys = quiet(cx, |cx| cx.own_property_keys(o)).ok_or_else(internal)?;
    let count = own_data(cx, keys.into(), "length").and_then(|n| n.as_number());
    if is_array {
        let n = own_data(cx, o, "length").and_then(|n| n.as_number());
        let mut items: Vec<Json> = Vec::new();
        for i in 0..n.unwrap_or(0.0) as u64 {
            let item = quiet(cx, |cx| cx.get_index(o, i)).ok_or_else(internal)?;
            items.push(by_value(cx, item, depth + 1, left)?);
        }
        return Ok(items.into());
    }
    let mut members: Vec<(String, Json)> = Vec::new();
    for i in 0..count.unwrap_or(0.0) as u64 {
        let key = quiet(cx, |cx| cx.get_index(keys, i)).ok_or_else(internal)?;
        let Some(name) = text_of(cx, key) else {
            continue;
        };
        let value = quiet(cx, |cx| {
            let k = cx.to_property_key(key)?;
            match cx.get_own_property(o, k)? {
                Some(d) if d.enumerable == Some(true) => cx.get(o, k).map(Some),
                _ => Ok(None),
            }
        });
        match value.ok_or_else(internal)? {
            Some(v) if !v.is_undefined() => {
                members.push((name, by_value(cx, v, depth + 1, left)?));
            }
            _ => {}
        }
    }
    Ok(Json::Object(members))
}
