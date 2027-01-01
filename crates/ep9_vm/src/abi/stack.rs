//! The stack trace API of a host (H20 part 2; H40 HH-12): the frames of an error as data, and the own
//! accessor `stack` whose text the host makes at the first read. `stack_frames.rs` has the walk, the cell
//! and the text of a frame.
//!
//! ```text
//!   set_stack_accessor(get, set, ..)   once for each realm: from then on a new error gets the accessor
//!   capture_stack_trace(o, until)      Error.captureStackTrace
//!   the host's getter:
//!     stack_holder(this)               the object that has the frames: `this`, or one of its prototypes
//!     stack_value(holder)              the value that a read or a write left
//!     stack_lines(holder)              the text of the frames, for the default form
//!     stack_frames(holder) ─► StackFrames ─► stack_frame(frames, i) ─► StackFrame   for CallSite objects
//!     set_stack_value(holder, v)       keeps `v`; the frames go
//! ```

use ep9_bytecode::{CompiledUnit, FunctionId};

use super::{Cx, HostFn, JsFunction, JsObject, JsResult, JsString, Local};
use crate::frame::UNDEFINED;
use crate::kinds;
use crate::stack_frames::{self, Frame, Memo, Skip, State, flag};

/// What a host gives [`Cx::set_stack_accessor`] besides the 2 functions.
#[derive(Clone, Copy)]
pub struct StackHooks {
    /// The host's first `Error.prepareStackTrace`. While `Error` has it, or none, an error keeps no
    /// receivers for `CallSite.getThis`.
    pub prepare: HostFn,
    /// The name of a file in a text: gets the name of the unit and whether it is a module. `None`: the
    /// name of the unit.
    pub file: fn(&str, bool) -> Option<String>,
    /// The source offset that a trace shows for the instruction of a function that holds a bytecode offset;
    /// `Some(None)`: the one of the position table. The last argument: whether the answer may cost a parse;
    /// if not, and it would, `None`. An isolate keeps the answers that cost a parse, and asks for 4,096 at
    /// most: further places of that kind have the offset of the table.
    pub place: fn(&CompiledUnit, FunctionId, u32, bool) -> Option<Option<u32>>,
    /// Whether the frames of a module have no line, by its name and its source text: a module that the
    /// host wrote and that stands for a file of the program. Asked once for each module.
    pub is_hidden: fn(&str, &str) -> bool,
}

/// One frame of a stack trace. It names no JS object.
#[derive(Clone, Copy)]
pub struct StackFrame<'s> {
    frame: Frame,
    _scope: core::marker::PhantomData<&'s ()>,
}

impl<'s> Cx<'s> {
    /// Turns the stack trace API on (HH-12): each new error whose constructor or throw runs in the current
    /// realm gets the own accessor `stack` of `get` and `set`, and its frames as data. In a realm with no
    /// such call an error keeps the text of the engine in a data property.
    pub fn set_stack_accessor(
        &mut self,
        get: Local<'s, JsFunction>,
        set: Local<'s, JsFunction>,
        hooks: StackHooks,
    ) {
        stack_frames::turn_on(self.rt(), get.bits(), set.bits(), hooks);
    }

    /// `Error.captureStackTrace(o, until)`: `o` gets the frames of the running code and the accessor of
    /// the current realm. If `until` is a function (not a bound one, not a proxy), the frames above its
    /// first one, and that one, are left out; all are if it does not run. The host tests `o` first (no
    /// proxy). A TypeError if `o` cannot get the property.
    pub fn capture_stack_trace(
        &mut self,
        o: Local<'s, JsObject>,
        until: Local<'s>,
    ) -> JsResult<()> {
        let skip = if kinds::is_function(until.bits()) {
            Skip::Until(until.bits())
        } else {
            Skip::None
        };
        stack_frames::capture_into(self.cx, o.bits(), skip)
    }

    /// The object whose frames a read of `stack` on `receiver` gives: `receiver` itself, or the first one
    /// on its prototype chain that has some. A proxy ends the walk, and no trap runs.
    pub fn stack_holder(&self, receiver: Local<'s>) -> Option<Local<'s, JsObject>> {
        stack_frames::holder(self.rt(), receiver.bits()).map(Self::local)
    }

    /// The value of `stack` of a holder: what [`Cx::set_stack_value`] put there, or undefined for an error
    /// that was made while `Error.stackTraceLimit` was no number. `None`: it has its frames.
    pub fn stack_value(&self, holder: Local<'s, JsObject>) -> Option<Local<'s>> {
        match stack_frames::state(self.rt(), holder.bits())? {
            State::Value(v) => Some(Self::local(v)),
            State::Frames(_) => None,
        }
    }

    /// `stack` of a holder is `v` from now on. Its frames go.
    pub fn set_stack_value(&mut self, holder: Local<'s, JsObject>, v: Local<'s>) {
        stack_frames::set_value(self.rt(), holder.bits(), v.bits());
    }

    /// Leaves out all frames of a holder: the running code did not make the error, for a program.
    pub fn drop_stack_frames(&mut self, holder: Local<'s, JsObject>) {
        stack_frames::drop_frames(self.rt(), holder.bits());
    }

    /// The lines of the frames of a holder, each with a line end in front: `"\n    at f (file:1:2)"`.
    pub fn stack_lines(&self, holder: Local<'s, JsObject>) -> String {
        let mut out = String::new();
        if let Some(State::Frames(c)) = stack_frames::state(self.rt(), holder.bits()) {
            stack_frames::write_lines(self.rt(), c, &mut out);
        }
        out
    }

    /// The frames of a holder as an object for [`Cx::stack_frame`], and their count. A program must not see
    /// the object. It stays as it is when the holder gets a value.
    pub fn stack_frames(&mut self, holder: Local<'s, JsObject>) -> (Local<'s, JsObject>, u32) {
        let rt = self.rt();
        let (c, n) = match stack_frames::state(rt, holder.bits()) {
            Some(State::Frames(c)) => (c, stack_frames::count(c)),
            _ => (UNDEFINED, 0),
        };
        (Self::local(stack_frames::record(rt, c)), n as u32)
    }

    /// The frames of the running code below the function `until`, `limit` at most: an object as from
    /// [`Cx::stack_frames`], and their count. `Error.stackTraceLimit` does not count.
    pub fn running_frames(&mut self, until: Local<'s>, limit: usize) -> (Local<'s, JsObject>, u32) {
        let skip = Skip::Until(until.bits());
        let c = stack_frames::frames_up_to(self.cx, skip, Some(limit), false);
        let n = stack_frames::count(c);
        (Self::local(stack_frames::record(self.rt(), c)), n as u32)
    }

    /// Frame `i` of [`Cx::stack_frames`].
    pub fn stack_frame(&self, frames: Local<'s, JsObject>, i: u32) -> Option<StackFrame<'s>> {
        Some(StackFrame {
            frame: stack_frames::frame_of_record(frames.bits(), i as usize)?,
            _scope: core::marker::PhantomData,
        })
    }

    /// Keeps `note` with the error `e`: what the host must know at the first read of `stack` or for a
    /// report. No program sees it. Does nothing for an object that is no error with frames.
    pub fn set_error_note(&mut self, e: Local<'s, JsObject>, note: Local<'s>) {
        stack_frames::set_note(self.rt(), e.bits(), note.bits());
    }

    /// What [`Cx::set_error_note`] kept with `e`, or undefined. Any value.
    pub fn error_note(&self, e: Local<'s>) -> Local<'s> {
        Self::local(stack_frames::note(e.bits()))
    }

    /// The text of `stack` of the error `e`, made with no JS: no getter and no `prepareStackTrace` runs.
    /// `None`: `e` has no frames, or its `stack` is no string.
    pub fn stack_text(&mut self, e: Local<'s, JsObject>) -> Option<String> {
        let state = stack_frames::state(self.rt(), e.bits())?;
        stack_frames::text_for_report(self.cx, e.bits(), state)
    }

    /// [`Cx::new_error_object`] for an error that a host function throws: also a constructor that runs has
    /// its line in `stack`, as for the errors of [`Cx::throw_error`]. GC point.
    pub fn new_thrown_error(
        &mut self,
        proto: Local<'s, JsObject>,
        message: Option<Local<'s, JsString>>,
    ) -> Local<'s, JsObject> {
        let message = message.map(|m| m.bits());
        Self::local(crate::error::new_error_value(
            self.cx,
            proto.bits(),
            message,
        ))
    }

    /// The names of the files of the running code, from the top frame, until `each` gives false.
    pub fn each_running_file(&self, mut each: impl FnMut(&str) -> bool) {
        crate::error::each_frame(self.rt(), |_, fi, _| {
            fi.loaded_unit().is_none_or(|u| each(&u.file))
        });
    }
}

impl<'s> StackFrame<'s> {
    /// The text of the frame, as in `stack` after `at `.
    pub fn text(&self, cx: &Cx<'s>) -> String {
        let mut out = String::new();
        self.frame.write(cx.rt(), &mut Memo::default(), &mut out);
        out
    }

    pub fn function_name(&self) -> Option<String> {
        self.frame.function_name().map(Into::into)
    }

    /// The class of the receiver; `None` for a top level call and a constructor.
    pub fn type_name(&self) -> Option<String> {
        self.frame.type_name().map(Into::into)
    }

    /// The property of the receiver that has the function; for a sloppy function with no receiver, of the global
    /// object of the current realm.
    pub fn method_name(&self, cx: &Cx<'s>) -> Option<String> {
        self.frame.method_name_at_read(cx.rt()).map(Into::into)
    }

    /// `None` for a built-in function and for eval code.
    pub fn file_name(&self, cx: &Cx<'s>) -> Option<String> {
        self.frame.file(cx.rt()).map(Into::into)
    }

    /// The file, or the name that a `sourceURL` comment gives eval code.
    pub fn script_name_or_url(&self, cx: &Cx<'s>) -> Option<String> {
        self.frame.file_or_url(cx.rt()).map(Into::into)
    }

    pub fn eval_origin(&self, cx: &Cx<'s>) -> Option<String> {
        self.frame.eval_origin(cx.rt())
    }

    /// The source text of the file of the frame.
    pub fn source(&self, cx: &Cx<'s>) -> Option<String> {
        let u = self.frame.unit(cx.rt())?;
        u.unit.source.as_deref().map(str::to_owned)
    }

    /// The unique index of the frame's loaded unit in this isolate (`None` for a host frame).
    pub fn unit_index(&self, cx: &Cx<'s>) -> Option<u32> {
        Some(self.frame.unit(cx.rt())?.index)
    }

    /// Line and column, from 1.
    pub fn line_column(&self, cx: &Cx<'s>) -> Option<(u32, u32)> {
        self.frame.line_column(cx.rt())
    }

    /// Line and column of the start of the function.
    pub fn start_line_column(&self, cx: &Cx<'s>) -> Option<(u32, u32)> {
        self.frame.unit(cx.rt())?.line_column(self.frame.start()?)
    }

    /// The place in the source text, in UTF-16 code units from 0.
    pub fn position(&self, cx: &Cx<'s>) -> Option<u32> {
        self.frame.position(cx.rt())
    }

    /// The function and the receiver, if the frame has them: for sloppy code, and only if `Error` had a
    /// `prepareStackTrace` of the program when the error was made.
    pub fn function_and_this(&self) -> Option<(Local<'s>, Local<'s>)> {
        let (f, this) = self.frame.held()?;
        Some((Cx::local(f), Cx::local(this)))
    }

    pub fn is_toplevel(&self) -> bool {
        // (V8: a built-in constructor runs with no receiver)
        let new = flag::BUILTIN | flag::CONSTRUCT;
        self.frame.flags & flag::TOPLEVEL != 0 || self.frame.flags & new == new
    }

    pub fn is_constructor(&self) -> bool {
        self.frame.flags & flag::CONSTRUCT != 0
    }

    pub fn is_async(&self) -> bool {
        self.frame.flags & flag::ASYNC != 0
    }

    pub fn is_eval(&self) -> bool {
        self.frame.is_eval()
    }

    /// `Promise.all`, `allSettled` or `any` waits: the index of the element.
    pub fn promise_index(&self) -> Option<u32> {
        self.frame.promise_index()
    }

    /// Whether [`StackFrame::promise_index`] is one of `Promise.all`.
    pub fn is_promise_all(&self) -> bool {
        self.frame.flags & flag::ALL != 0
    }
}
