//! `process.emitWarning` and the default `'warning'` listener (`lib/internal/process/warning.js`).

use ep9_vm::{Args, Cx, IntrinsicId, JsResult, Local};

use super::super::errors::{self, validate};
use super::super::{console, shared};
use super::{WARN_HELPER, data_of, proc_of, set_slot};

/// Default `'warning'` listener on `process` (`onWarning`).
pub(super) fn on_warning<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let warning = args.get(0);
    let err_ctor = cx.intrinsic(IntrinsicId::Error);
    if !cx.instance_of(warning, err_ctor)? {
        return Ok(Local::undefined());
    }
    let proc = proc_of(cx, data)?;
    let node = std::sync::Arc::clone(&shared(cx)?.node);
    let quiet = node.list("--disable-warning");
    if !quiet.is_empty() {
        for member in ["code", "name"] {
            let shown = cx.get_v(warning, member)?;
            if shown.is_string() && quiet.contains(&cx.to_rust_string(shown)?) {
                return Ok(Local::undefined());
            }
        }
    }
    let name = cx.get_v(warning, "name")?;
    let is_deprecation = name.is_string() && cx.to_rust_string(name)? == "DeprecationWarning";
    if is_deprecation {
        let no_dep = cx.get(proc, "noDeprecation")?;
        if cx.to_boolean(no_dep) {
            return Ok(Local::undefined());
        }
    }
    let trace_warn = cx.get(proc, "traceProcessWarnings")?;
    let by_flag = (shared(cx)?.workers.exec_argv().iter()).any(|a| a == "--trace-warnings");
    let trace = cx.to_boolean(trace_warn)
        || by_flag
        || (is_deprecation && {
            let td = cx.get(proc, "traceDeprecation")?;
            cx.to_boolean(td)
        });

    let release = cx.get(proc, "release")?;
    let rel_name_v = cx.get_v(release, "name")?;
    let rel_name = cx.to_rust_string(rel_name_v)?;
    let pid_v = cx.get(proc, "pid")?;
    let pid = cx.to_rust_string(pid_v)?;
    let mut msg = String::with_capacity(64);
    msg.push('(');
    msg.push_str(&rel_name);
    msg.push(':');
    msg.push_str(&pid);
    msg.push_str(") ");

    let code = cx.get_v(warning, "code")?;
    if cx.to_boolean(code) {
        msg.push('[');
        msg.push_str(&cx.to_rust_string(code)?);
        msg.push_str("] ");
    }

    let stack = if trace {
        cx.get_v(warning, "stack")?
    } else {
        Local::undefined()
    };
    if trace && cx.to_boolean(stack) {
        msg.push_str(&cx.to_rust_string(stack)?);
    } else {
        let to_str = cx.get_v(warning, "toString")?;
        let text = if to_str.is_callable() {
            cx.call(to_str, warning, &[])?
        } else {
            let err_proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
            let f = cx.get(err_proto, "toString")?;
            cx.call(f, warning, &[])?
        };
        msg.push_str(&cx.to_rust_string(text)?);
    }

    let detail = cx.get_v(warning, "detail")?;
    if detail.is_string() {
        msg.push('\n');
        msg.push_str(&cx.to_rust_string(detail)?);
    }

    let helper_shown = cx
        .dense_element(data, WARN_HELPER)
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !trace && !helper_shown {
        let flag = if is_deprecation {
            "--trace-deprecation"
        } else {
            "--trace-warnings"
        };
        let raw_argv0 = cx.get(proc, "argv0")?;
        let mut argv0 = if cx.to_boolean(raw_argv0) {
            cx.to_rust_string(raw_argv0)?
        } else {
            String::from("node")
        };
        if let Some((_, tail)) = argv0.rsplit_once('/') {
            argv0 = tail.to_owned();
        }
        if let Some(stem) = argv0.strip_suffix(".exe") {
            argv0 = stem.to_owned();
        }
        msg.push_str("\n(Use `");
        msg.push_str(&argv0);
        msg.push(' ');
        msg.push_str(flag);
        msg.push_str(" ...` to show where the warning was created)");
        set_slot(cx, data, WARN_HELPER, Local::boolean(true))?;
    }
    msg.push('\n');
    let rt = shared(cx)?;
    let file = [
        node.text("--diagnostic-dir"),
        node.text("--redirect-warnings"),
    ];
    if let Some(file) = file.into_iter().flatten().find(|f| !f.is_empty()) {
        let mut open = std::fs::OpenOptions::new();
        let file = open.create(true).append(true).open(rt.proc.cwd.join(file));
        // (node: what cannot go to the file goes to stderr)
        if file.is_ok_and(|mut f| std::io::Write::write_all(&mut f, msg.as_bytes()).is_ok()) {
            return Ok(Local::undefined());
        }
    }
    // (node: `console.error`, so a program that has its own `process.stderr.write` gets the text)
    msg.pop();
    console::write_line(cx, console::STDERR, msg)?;
    Ok(Local::undefined())
}

/// `process.emitWarning(warning, type, code, ctor)` (lib/internal/process/warning.js).
#[inline(never)]
pub(super) fn emit_warning_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let proc = proc_of(cx, data)?;
    let mut warning = args.get(0);
    let mut kind = args.get(1);
    let mut code = args.get(2);
    let mut ctor = args.get(3);
    let mut detail = Local::undefined();

    let no_dep = cx.get(proc, "noDeprecation")?;
    if cx.to_boolean(no_dep) && kind.is_string() && cx.to_rust_string(kind)? == "DeprecationWarning"
    {
        return Ok(Local::undefined());
    }

    if kind.is_object() && !kind.is_callable() && !cx.is_array_or_throw(kind)? {
        ctor = cx.get_v(kind, "ctor")?;
        code = cx.get_v(kind, "code")?;
        let d = cx.get_v(kind, "detail")?;
        if d.is_string() {
            detail = cx.get_v(kind, "detail")?;
        }
        let t = cx.get_v(kind, "type")?;
        kind = if cx.to_boolean(t) {
            t
        } else {
            cx.new_string("Warning")?.into()
        };
    } else if kind.is_callable() {
        ctor = kind;
        code = Local::undefined();
        kind = cx.new_string("Warning")?.into();
    }

    if !kind.is_undefined() {
        validate::string(cx, kind, "type".into())?;
    }
    if code.is_callable() {
        ctor = code;
        code = Local::undefined();
    } else if !code.is_undefined() {
        validate::string(cx, code, "code".into())?;
    }

    if let Some(msg) = warning.as_string() {
        let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
        let err = cx.new_error_object(proto, Some(msg));
        let kind_str = if cx.to_boolean(kind) {
            cx.to_string(kind)?
        } else {
            cx.new_string("Warning")?
        };
        cx.put(err, "name", kind_str)?;
        if !code.is_undefined() {
            cx.put(err, "code", code)?;
        }
        if !detail.is_undefined() {
            cx.put(err, "detail", detail)?;
        }
        let opt = if ctor.is_callable() {
            ctor
        } else {
            args.callee().into()
        };
        cx.capture_stack_trace(err, opt)?;
        warning = err.into();
    } else {
        let err_ctor = cx.intrinsic(IntrinsicId::Error);
        if !cx.instance_of(warning, err_ctor)? {
            return Err(errors::invalid_arg_type(
                cx,
                &"warning".into(),
                &["Error".into(), "string".into()],
                warning,
            ));
        }
    }

    let w_name = cx.get_v(warning, "name")?;
    if w_name.is_string() && cx.to_rust_string(w_name)? == "DeprecationWarning" {
        let no_dep = cx.get(proc, "noDeprecation")?;
        if cx.to_boolean(no_dep) {
            return Ok(Local::undefined());
        }
        let throw_dep = cx.get(proc, "throwDeprecation")?;
        if cx.to_boolean(throw_dep) {
            let tick_cb = cx.new_builtin_closure(tick_throw, "", 0, warning);
            let next_tick = cx.get(proc, "nextTick")?;
            cx.call(next_tick, proc, &[tick_cb.into()])?;
            return Ok(Local::undefined());
        }
    }

    let payload = cx.new_record(&[proc.into(), warning]);
    let tick_cb = cx.new_builtin_closure(tick_emit_warning, "", 0, payload);
    let next_tick = cx.get(proc, "nextTick")?;
    cx.call(next_tick, proc, &[tick_cb.into()])?;
    Ok(Local::undefined())
}

fn tick_throw<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw(cx.closure_data(args.callee())))
}

fn tick_emit_warning<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(payload) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let proc = cx.dense_element(payload, 0).unwrap_or(Local::undefined());
    let warning = cx.dense_element(payload, 1).unwrap_or(Local::undefined());
    let emit = cx.get_v(proc, "emit")?;
    let name = cx.new_string("warning")?;
    cx.call(emit, proc, &[name.into(), warning])
}
