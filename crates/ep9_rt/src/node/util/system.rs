//! `util.getCallSites`, `getSystemErrorName`, `getSystemErrorMessage` and `getSystemErrorMap`: `lib/util.js` and
//! `GetCallSites` of `src/node_util.cc` (v24.22.1, MIT: THIRD-PARTY-LICENSE, "Node.js").
//!
//! Not as in node: node's own files have no frames, and `scriptId` is the number of the text in ep9.

use ep9_vm::{Args, Cx, IntrinsicId, JsObject, JsResult, Local, ObjectClass, StackFrame};

use super::super::buffer::check::old_kind;
use super::super::errors::{self, validate};
use super::super::source_map::cache;
use super::super::uv;
use crate::keep;

old_kind! {
    get_call_sites => call_sites_steps;
    get_system_error_map => error_map_steps;
    get_system_error_name => error_name_steps;
    get_system_error_message => error_message_steps;
}

/// `validateNumber(err, 'err')` and the check that it is a negative integer.
fn error_number<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    let n = validate::number(cx, v, "err".into(), None, None)?;
    if n < 0.0 && n.trunc() == n && n >= validate::SAFE.0 {
        return Ok(n);
    }
    Err(errors::out_of_range(
        cx,
        &"err".into(),
        "a negative integer",
        v,
    ))
}

/// Part `i` of the row of `v`: 0 the code, 1 the text.
pub(super) fn error_part<'s>(cx: &mut Cx<'s>, v: Local<'s>, i: usize) -> JsResult<Local<'s>> {
    let n = error_number(cx, v)?;
    let text = match uv::rows().find(|row| f64::from(row.1) == n) {
        Some((code, _, text)) => [code, text].get(i).map(|&t| t.to_owned()),
        None => None,
    };
    let text = match text {
        Some(text) => text,
        None => format!("Unknown system error {}", cx.to_rust_string(v)?),
    };
    Ok(cx.new_string(&text)?.into())
}

fn error_name_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    error_part(cx, args.get(0), 0)
}

fn error_message_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    error_part(cx, args.get(0), 1)
}

/// `getSystemErrorMap()`: a new Map from the number to `[code, text]`.
fn error_map_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::MapPrototype);
    let map = cx.new_collection(proto, ObjectClass::Map);
    for (code, errno, text) in uv::rows() {
        let pair = [cx.new_string(code)?.into(), cx.new_string(text)?.into()];
        let pair = cx.new_record(&pair);
        cx.collection_set(map, ObjectClass::Map, Local::int32(errno), pair)?;
    }
    Ok(map.into())
}

/// The names of a call site, in node's order.
const SITE: [&str; 6] = [
    "functionName",
    "scriptId",
    "scriptName",
    "lineNumber",
    "columnNumber",
    "column",
];

fn call_sites_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let (mut count, mut options) = (args.get(0), args.get(1));
    if options.is_undefined() && (count.is_null() || count.is_object() && !count.is_callable()) {
        options = count;
        count = Local::undefined();
    }
    let mut wants = Local::undefined();
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        wants = cx.get_v(options, "sourceMap")?;
        if !wants.is_undefined() {
            validate::boolean(cx, wants, "options.sourceMap".into())?;
        }
    }
    let count = match count.is_undefined() {
        true => 10.0,
        false => validate::integer(cx, count, "frameCount".into(), (1.0, 200.0))?,
    };
    let shared = super::super::shared(cx)?;
    let is_mapped = wants.as_bool().unwrap_or(shared.source_maps.by_flag);
    let count = count as usize;
    // V8 counts the frames of code only: not those of its built-in functions (`Array.prototype.map`), and not the
    // async functions that wait for this one. So there can be more to look at than `count`.
    let mut limit = count;
    let (frames, places) = loop {
        let (frames, all) = cx.running_frames(args.callee().into(), limit);
        let places: Vec<u32> = (0..all)
            .filter(|&i| cx.stack_frame(frames, i).is_some_and(|f| is_code(cx, &f)))
            .take(count)
            .collect();
        // (behind the first function that waits there are only others that wait)
        let has_waiting = all
            .checked_sub(1)
            .and_then(|last| cx.stack_frame(frames, last))
            .is_some_and(|f| f.is_async());
        if places.len() == count || (all as usize) < limit || has_waiting {
            break (frames, places);
        }
        limit *= 2;
    };
    let sites = cx.new_array();
    let count = places.len() as u64;
    for (at, i) in (0u64..).zip(places) {
        cx.poll_interrupt()?;
        let Some(f) = cx.stack_frame(frames, i) else {
            break;
        };
        let mut site = None;
        if is_mapped {
            let k = keep::of_global(cx)?;
            site = cache::call_site(cx, k, &shared, &f)?;
        }
        let site = match site {
            Some(site) => site,
            None => plain_site(cx, &f)?,
        };
        cx.put_element(sites, at, site.into(), count)?;
    }
    Ok(sites.into())
}

/// Whether the frame is one of code with a place, and runs now.
fn is_code<'s>(cx: &Cx<'s>, f: &StackFrame<'s>) -> bool {
    !f.is_async() && (f.line_column(cx).is_some() || f.file_name(cx).is_some())
}

fn plain_site<'s>(cx: &mut Cx<'s>, f: &StackFrame<'s>) -> JsResult<Local<'s, JsObject>> {
    let name = f.function_name().unwrap_or_default();
    let id = f.unit_index(cx).map_or(0, |i| u64::from(i) + 1).to_string();
    // (none for eval code, also with a `sourceURL`)
    let file = f.file_name(cx).unwrap_or_default();
    let (line, column) = f.line_column(cx).unwrap_or((0, 0));
    let column = Local::number(column.into());
    let values = [
        cx.new_string(&name)?.into(),
        cx.new_string(&id)?.into(),
        cx.new_string(&file)?.into(),
        Local::number(line.into()),
        column,
        column,
    ];
    let site = cx.new_object_with_proto(Local::null());
    for (name, v) in SITE.into_iter().zip(values) {
        cx.create_data_property_or_throw(site, name, v)?;
    }
    Ok(site)
}
