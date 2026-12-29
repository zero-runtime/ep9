//! The classes `Stats` and `Dirent` of `node:fs` (node's `lib/internal/fs/utils.js`), as host tables.
//!
//! ```text
//!  StatsBase.prototype   isFile() .. isSocket()  ─► this._checkModeProperty(S_IFREG)
//!    Stats.prototype, BigIntStats.prototype      atime, mtime, ctime, birthtime: accessors that make the Date at the
//!                                                first read and keep it as an own property; _checkModeProperty
//!  Dirent.prototype      isFile() .. isSocket()  ─► this[Symbol(type)] === UV_DIRENT_FILE
//! ```
//!
//! All state is in the properties that node has. A stat and a folder entry are made from a model object
//! (`Cx::new_object_from`); with the writes of node, one by one, if a program put a setter or a read only property
//! for a field on a prototype. A method of a stat asks the model first: an object of its shape has the prototype of
//! the class and no own `_checkModeProperty`. For any other object it takes node's steps. A method of an entry has the
//! symbol as its data and always takes node's one step.
//!
//! Copyright Joyent, Inc. and other Node contributors (the header of node's `lib/fs.js`; MIT:
//! `THIRD-PARTY-LICENSE`).
use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass,
    PropertyDescriptor, ToPrimitiveHint,
};

use super::{Numbers, UNSIGNED, front};
use crate::web::slots;

/// The file that a stack names.
const FILE: &str = "node:internal/fs/utils";

/// The record of the stats, the data of their functions: the class `Stats`.
pub(super) const STATS: u64 = 0;
/// A stat with numbers, its prototype, the key `_checkModeProperty` and the function of `Stats` there.
const MODEL: u64 = 1;
/// The methods that the date accessors have ([`dates`]).
const DATES: u64 = 5;
/// The class `StatsBase`.
const BASE: u64 = 6;
/// A stat with BigInts (undefined: not made).
const BIG_MODEL: u64 = 7;
/// What [`is_free`] keeps for the two models.
const FREE: u64 = 8;
const BIG_FREE: u64 = 9;
const SLOTS: usize = 10;

/// The record of the folder entries: the class `Dirent`, an entry, the symbol of its kind, what [`is_free`] keeps.
pub(super) const DIRENT: u64 = 0;
const ENTRY: u64 = 1;
const ENTRY_FREE: u64 = 3;

const S_IFMT: i32 = 0o170_000;
const S_IFSOCK: i32 = 0o140_000;
const S_IFLNK: i32 = 0o120_000;
const S_IFREG: i32 = 0o100_000;
const S_IFBLK: i32 = 0o060_000;
const S_IFDIR: i32 = 0o040_000;
const S_IFCHR: i32 = 0o020_000;
const S_IFIFO: i32 = 0o010_000;

/// The fields of a stat, in node's order; the names of the last 4 only with BigInts.
const NAMES: [&str; 18] = [
    "dev",
    "mode",
    "nlink",
    "uid",
    "gid",
    "rdev",
    "blksize",
    "ino",
    "size",
    "blocks",
    "atimeMs",
    "mtimeMs",
    "ctimeMs",
    "birthtimeMs",
    "atimeNs",
    "mtimeNs",
    "ctimeNs",
    "birthtimeNs",
];
/// The fields that `StatsBase` writes.
const OF_BASE: usize = 10;
/// The fields of a stat with numbers.
const OF_STATS: usize = 14;
/// The place of `mode`.
const MODE: usize = 1;

fn base(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("StatsBase", 10, new_base);
    // (node writes `StatsBase.prototype.isFile = function() { .. }`: a function of the old kind with no name)
    macro_rules! kind_method {
        ($name:literal, $k:ident) => {
            t.method($name, 0, is_kind::<$k>)
                .enumerable()
                .named("")
                .constructs()
                .short::<IsKind<$k>>(0);
        };
    }
    kind_method!("isDirectory", S_IFDIR);
    kind_method!("isFile", S_IFREG);
    kind_method!("isBlockDevice", S_IFBLK);
    kind_method!("isCharacterDevice", S_IFCHR);
    kind_method!("isSymbolicLink", S_IFLNK);
    kind_method!("isFIFO", S_IFIFO);
    kind_method!("isSocket", S_IFSOCK);
}

fn stats(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Stats", 14, new_stats);
}

fn big_stats(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("BigIntStats", 14, new_big_stats);
}

/// The getter and the setter of each date.
fn dates(t: &mut HostTable) {
    t.file(FILE);
    t.method("atime", 0, date_get::<0>).named("get");
    t.method("mtime", 0, date_get::<1>).named("get");
    t.method("ctime", 0, date_get::<2>).named("get");
    t.method("birthtime", 0, date_get::<3>).named("get");
    t.method("atime=", 1, date_set::<0>).named("set");
    t.method("mtime=", 1, date_set::<1>).named("set");
    t.method("ctime=", 1, date_set::<2>).named("set");
    t.method("birthtime=", 1, date_set::<3>).named("set");
}
const DATE_NAMES: [&str; 4] = ["atime", "mtime", "ctime", "birthtime"];
const DATE_SETTERS: [&str; 4] = ["atime=", "mtime=", "ctime=", "birthtime="];

const CHECK: &str = "_checkModeProperty";

fn check(t: &mut HostTable) {
    t.file(FILE);
    let f = t.method(CHECK, 1, check_mode);
    f.enumerable().named("").constructs();
}

fn big_check(t: &mut HostTable) {
    t.file(FILE);
    let f = t.method(CHECK, 1, check_big_mode);
    f.enumerable().named("").constructs();
}

fn dirent(t: &mut HostTable) {
    t.file(FILE);
    t.class("Dirent", 3, new_dirent);
}

/// The methods of an entry; their data is the symbol of its kind.
fn dirent_methods(t: &mut HostTable) {
    t.file(FILE);
    t.method("isDirectory", 0, is_entry::<2>)
        .short::<IsEntry<2>>(0);
    t.method("isFile", 0, is_entry::<1>).short::<IsEntry<1>>(0);
    t.method("isBlockDevice", 0, is_entry::<7>)
        .short::<IsEntry<7>>(0);
    t.method("isCharacterDevice", 0, is_entry::<6>)
        .short::<IsEntry<6>>(0);
    t.method("isSymbolicLink", 0, is_entry::<3>)
        .short::<IsEntry<3>>(0);
    t.method("isFIFO", 0, is_entry::<4>).short::<IsEntry<4>>(0);
    t.method("isSocket", 0, is_entry::<5>)
        .short::<IsEntry<5>>(0);
}

// ---- the records ---------------------------------------------------------------------------------

/// The `prototype` of a class that was made here.
fn prototype<'s>(cx: &mut Cx<'s>, class: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.get_v(class, "prototype")?;
    match proto.as_object() {
        Some(proto) => Ok(proto),
        None => Err(cx.throw_type_error("ep9_rt: a class of node:fs has no prototype")),
    }
}

/// Makes the class `Stats` and what it needs; the record.
pub(super) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
    let record = cx.new_record(&[Local::undefined(); SLOTS]);
    let base = cx.new_host_class(base, record, None)?;
    let class = cx.new_host_class(stats, record, Some(base))?;
    let gets = cx.new_object();
    cx.define_host_members(gets, dates, record)?;
    let proto = prototype(cx, class.into())?;
    date_accessors(cx, gets, proto)?;
    cx.define_host_members(proto, check, record)?;
    let key = cx.key(CHECK);
    let model = model::<OF_STATS>(cx, proto);
    let f = cx.get(proto, key)?;
    for (at, v) in [
        (STATS, class.into()),
        (MODEL, model.into()),
        (MODEL + 1, proto.into()),
        (MODEL + 2, key.into()),
        (MODEL + 3, f),
        (DATES, gets.into()),
        (BASE, base.into()),
    ] {
        front::put_slot(cx, record.into(), at, v);
    }
    Ok(record)
}

/// The accessors of the dates, one pair of functions for both classes.
fn date_accessors<'s>(
    cx: &mut Cx<'s>,
    gets: Local<'s, JsObject>,
    proto: Local<'s, JsObject>,
) -> JsResult<()> {
    for (name, setter) in DATE_NAMES.into_iter().zip(DATE_SETTERS) {
        let pair = PropertyDescriptor {
            value: None,
            get: Some(cx.get(gets, name)?),
            set: Some(cx.get(gets, setter)?),
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        };
        cx.define_property_or_throw(proto, name, pair)?;
    }
    Ok(())
}

/// An object with the first `N` fields.
fn model<'s, const N: usize>(cx: &mut Cx<'s>, proto: Local<'s, JsObject>) -> Local<'s, JsObject> {
    let mut fields = [(cx.key("dev"), Local::undefined()); N];
    for (field, name) in fields.iter_mut().zip(NAMES) {
        field.0 = cx.key(name);
    }
    cx.new_template(proto, &fields)
}

/// The model of the stats with BigInts; their class is made at the first one.
fn big_model<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [base, there] = slots(cx, record, BASE)?;
    if !there.is_undefined() {
        return Ok(there);
    }
    let class = cx.new_host_class(big_stats, record, base.as_function())?;
    let proto = prototype(cx, class.into())?;
    let [gets] = slots(cx, record, DATES)?;
    if let Some(gets) = gets.as_object() {
        date_accessors(cx, gets, proto)?;
    }
    cx.define_host_members(proto, big_check, record)?;
    let model = model::<{ NAMES.len() }>(cx, proto);
    front::put_slot(cx, record, BIG_MODEL, model);
    Ok(model.into())
}

/// Makes the class `Dirent`; its record.
pub(super) fn make_dirent<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
    let record = cx.new_record(&[Local::undefined(); 4]);
    let class = cx.new_host_class(dirent, record, None)?;
    let proto = prototype(cx, class.into())?;
    let description = cx.new_string("type")?;
    let kind = cx.new_symbol(description)?;
    let none = Local::undefined();
    let fields = [
        (cx.key("name"), none),
        (cx.key("parentPath"), none),
        (kind.into(), none),
    ];
    let model = cx.new_template(proto, &fields);
    cx.define_host_members(proto, dirent_methods, kind)?;
    front::put_slot(cx, record.into(), DIRENT, class);
    front::put_slot(cx, record.into(), ENTRY, model);
    front::put_slot(cx, record.into(), ENTRY + 1, kind);
    Ok(record)
}

// ---- making them ---------------------------------------------------------------------------------

/// An object with the fields and the prototype of `model` and with `values`: `this.dev = values[0]`, and so on.
/// `free`: the item of `record` for [`is_free`].
#[inline]
fn copy<'s>(
    cx: &mut Cx<'s>,
    (record, free): (Local<'s>, u64),
    model: Local<'s>,
    values: &[Local<'s>],
) -> JsResult<Local<'s>> {
    if let Some(model) = model.as_object() {
        if !is_free(cx, (record, free), model) {
            return by_steps(cx, model, values);
        }
        if let Some(made) = cx.new_object_from(model, values) {
            return Ok(made.into());
        }
    }
    Err(cx.throw_type_error("ep9_rt: node:fs lost the form of its objects"))
}

/// True if a write of each field of `model` to a new object only makes an own property. Else an object above it has
/// the name, by a program: as a setter, which runs, or read only, which throws. One compare while no prototype
/// changed since the last look: its count is the item `free` of `record`.
#[inline]
fn is_free<'s>(
    cx: &mut Cx<'s>,
    (record, free): (Local<'s>, u64),
    model: Local<'s, JsObject>,
) -> bool {
    let mut seen = [Local::undefined()];
    cx.dense_items(record, free, &mut seen);
    let [seen] = seen;
    let is_fresh = |now: u32| Local::number(now.into()).is_same_bits(&seen);
    cx.prototype_changes().is_some_and(is_fresh) || look(cx, (record, free), model)
}

/// (see [`is_free`])
#[inline(never)]
fn look<'s>(cx: &mut Cx<'s>, (record, free): (Local<'s>, u64), model: Local<'s, JsObject>) -> bool {
    let Ok(above) = cx.get_prototype_of(model) else {
        return false;
    };
    if let Some(above) = above.as_object() {
        let mut keys = (0..).map_while(|i| cx.field_key(model, i));
        if !keys.all(|key| cx.reads_undefined(above, key)) {
            return false;
        }
    }
    if let (Some(now), Some(record)) = (cx.prototype_changes(), record.as_array()) {
        front::put_slot(cx, record.into(), free, Local::number(now.into()));
    }
    true
}

/// (see [`copy`]) The writes one by one, in node's order.
#[cold]
#[inline(never)]
fn by_steps<'s>(
    cx: &mut Cx<'s>,
    model: Local<'s, JsObject>,
    values: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let proto = cx.get_prototype_of(model)?;
    let made = cx.new_object_with_proto(proto);
    for (i, v) in values.iter().enumerate() {
        if let Some(key) = cx.field_key(model, i) {
            cx.put(made, key, *v)?;
        }
    }
    Ok(made.into())
}

/// The `Stats` of `numbers`, or the `BigIntStats` (each number has 64 bits with a sign, as in node) with
/// `bigint`. `record`: [`make`].
pub(super) fn of_numbers<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    numbers: &Numbers,
    bigint: bool,
) -> JsResult<Local<'s>> {
    if bigint {
        return big_of_numbers(cx, record, numbers);
    }
    let mut out = [Local::undefined(); OF_STATS];
    let (base, times) = numbers.split_at(OF_BASE);
    for (to, n) in out.iter_mut().zip(base) {
        *to = Local::number(*n as f64);
    }
    for at in UNSIGNED {
        if let (Some(to), Some(n)) = (out.get_mut(at), base.get(at)) {
            *to = Local::number(n.cast_unsigned() as f64);
        }
    }
    for (to, time) in out.iter_mut().skip(OF_BASE).zip(times.as_chunks().0) {
        let [seconds, nanos] = time;
        // (node's `msFromTimeSpec`)
        *to = Local::number(*seconds as f64 * 1000.0 + *nanos as f64 / 1_000_000.0);
    }
    let [model] = slots(cx, record, MODEL)?;
    copy(cx, (record, FREE), model, &out)
}

#[inline(never)]
fn big_of_numbers<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    numbers: &Numbers,
) -> JsResult<Local<'s>> {
    let mut all = [0i128; NAMES.len()];
    let (base, times) = numbers.split_at(OF_BASE);
    for (to, n) in all.iter_mut().zip(base) {
        *to = (*n).into();
    }
    for (i, time) in (OF_BASE..).zip(times.as_chunks().0) {
        let [seconds, nanos] = time;
        let ns = i128::from(*seconds) * 1_000_000_000 + i128::from(*nanos);
        for (at, n) in [(i, ns / 1_000_000), (i + OF_STATS - OF_BASE, ns)] {
            if let Some(to) = all.get_mut(at) {
                *to = n;
            }
        }
    }
    let mut out = [Local::undefined(); NAMES.len()];
    for (to, n) in out.iter_mut().zip(all) {
        *to = cx.bigint_from_i128(n)?;
    }
    let model = big_model(cx, record)?;
    copy(cx, (record, BIG_FREE), model, &out)
}

/// The same for the 18 values of `n.stat` (`fs.rs` `stat_record`): numbers, or BigInts.
pub(super) fn of_items<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    items: [Local<'s>; 18],
) -> JsResult<Local<'s>> {
    let mut numbers: Numbers = [0; 18];
    let bigint = cx.is_bigint(items[0]);
    for (to, item) in numbers.iter_mut().zip(items) {
        *to = match item.as_number() {
            Some(n) if n >= 0.0 => (n as u64).cast_signed(),
            Some(n) => n as i64,
            None if bigint => cx.bigint_to_i128(item).unwrap_or(0) as i64,
            None => 0,
        };
    }
    of_numbers(cx, record, &numbers, bigint)
}

/// The `Dirent` of a name (text, or a Buffer) of the kind `kind` in the folder `parent`. `record`:
/// [`make_dirent`].
pub(super) fn entry<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: Local<'s>,
    kind: Local<'s>,
    parent: Local<'s>,
) -> JsResult<Local<'s>> {
    let [model] = slots(cx, record, ENTRY)?;
    copy(cx, (record, ENTRY_FREE), model, &[name, parent, kind])
}

// ---- the constructors ----------------------------------------------------------------------------

/// `this` of a function of the old kind: with `new` a new object, which is the result too ([`result`]).
fn object_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, nt: Local<'s>) -> JsResult<Local<'s>> {
    match nt.as_object() {
        Some(nt) => cx
            .ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)
            .map(Into::into),
        None => Ok(this),
    }
}

/// The result of a function of the old kind that gives no object: with `new` it is `this`.
fn result<'s>(this: Local<'s>, nt: Local<'s>, v: Local<'s>) -> Local<'s> {
    if nt.is_undefined() { v } else { this }
}

/// `this[name] = args[from]` for each of `names`, and so on.
#[inline(never)]
fn put_fields<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    names: &[&str],
    args: &Args<'s>,
    from: usize,
) -> JsResult<()> {
    for (i, name) in names.iter().enumerate() {
        cx.put(this, *name, args.get(from + i))?;
    }
    Ok(())
}

/// The names from the place `from` on, `n` of them.
fn names(from: usize, n: usize) -> &'static [&'static str] {
    NAMES.get(from..from + n).unwrap_or_default()
}

fn new_base<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = object_of(cx, this, nt)?;
    put_fields(cx, o, names(0, OF_BASE), &args, 0)?;
    Ok(result(o, nt, Local::undefined()))
}

fn new_stats<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = object_of(cx, this, nt)?;
    put_fields(cx, o, names(0, OF_STATS), &args, 0)?;
    Ok(result(o, nt, Local::undefined()))
}

fn new_big_stats<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = object_of(cx, this, nt)?;
    put_fields(cx, o, names(0, OF_BASE), &args, 0)?;
    // (each division, then its write: node's order)
    let times = OF_STATS - OF_BASE;
    for (i, name) in (OF_BASE..).zip(names(OF_BASE, times)) {
        let ms = in_ms(cx, args.get(i))?;
        cx.put(o, *name, ms)?;
    }
    put_fields(cx, o, names(OF_STATS, times), &args, OF_BASE)?;
    Ok(result(o, nt, Local::undefined()))
}

pub(super) const MIXED: &str = "Cannot mix BigInt and other types, use explicit conversions";

/// `v / 1_000_000n`.
fn in_ms<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let v = cx.to_numeric(v)?;
    if !cx.is_bigint(v) {
        return Err(cx.throw_type_error(MIXED));
    }
    if let Some(n) = cx.bigint_to_i128(v) {
        return cx.bigint_from_i128(n / 1_000_000);
    }
    // (a number of more bits, which only a program gives: a division by 10^6 cuts 6 digits off)
    let text = cx.to_rust_string(v)?;
    let cut = text.get(..text.len().saturating_sub(6)).unwrap_or("0");
    let cut = cx.new_string(cut)?;
    cx.to_bigint(cut)
}

fn new_dirent<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        let msg = "Class constructor Dirent cannot be invoked without 'new'";
        return Err(cx.throw_type_error(msg));
    };
    let data = cx.closure_data(args.callee());
    let [_, kind] = slots(cx, data, ENTRY)?;
    let kind = cx.to_property_key(kind)?;
    let o = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    cx.put(o, "name", args.get(0))?;
    cx.put(o, "parentPath", args.get(2))?;
    cx.put(o, kind, args.get(1))?;
    Ok(o.into())
}

// ---- the methods ---------------------------------------------------------------------------------

/// `StatsBase.prototype.isFile` and its friends: `this._checkModeProperty(KIND)`.
fn is_kind<'s, const KIND: i32>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    ask(cx, this, args, nt, KIND)
}

struct IsKind<const KIND: i32>;

impl<const KIND: i32> HostForm for IsKind<KIND> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        usual_kind(cx, data, this, KIND).map(Local::boolean)
    }
}

/// The answer for a stat as it was made, if `Stats.prototype` has the `_checkModeProperty` of node.
#[inline]
fn usual_kind<'s>(cx: &mut Cx<'s>, record: Local<'s>, this: Local<'s>, kind: i32) -> Option<bool> {
    let mut list = [Local::undefined(); 4];
    cx.dense_items(record, MODEL, &mut list);
    let [model, proto, key, f] = list;
    let mode = cx.field_of(this, model.as_object()?, MODE)?.as_int32()?;
    let key = cx.as_key(key)?;
    // (as a value: node calls what a getter gives)
    let is_own = cx.own_is_as(proto.as_object()?, key, f, false);
    is_own.then(|| has_kind(mode, kind))
}

/// (see [`is_kind`]: one body for the 7 methods)
#[inline(never)]
fn ask<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
    kind: i32,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    match usual_kind(cx, data, this, kind) {
        Some(is) => Ok(Local::boolean(is)),
        None => ask_program(cx, this, nt, kind),
    }
}

/// The steps of node for each other `this`.
#[cold]
#[inline(never)]
fn ask_program<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    nt: Local<'s>,
    kind: i32,
) -> JsResult<Local<'s>> {
    let this = object_of(cx, this, nt)?;
    let f = cx.get_v(this, CHECK)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error("this._checkModeProperty is not a function"));
    }
    let asked = if cfg!(windows) && matches!(kind, S_IFBLK | S_IFSOCK) {
        // (node has no such constant there)
        Local::undefined()
    } else {
        Local::int32(kind)
    };
    let v = cx.call(f, this, &[asked])?;
    Ok(if v.is_object() {
        v
    } else {
        result(this, nt, v)
    })
}

/// `isWindows && (property === S_IFIFO || property === S_IFBLK || property === S_IFSOCK)`; the last 2 are
/// undefined there.
fn is_missing(property: Local<'_>) -> bool {
    cfg!(windows) && (property.is_undefined() || property.as_number() == Some(f64::from(S_IFIFO)))
}

/// `mode & S_IFMT` is `kind`. (Each mode of the system is an int32.)
fn has_kind(mode: i32, kind: i32) -> bool {
    let is_missing = cfg!(windows) && matches!(kind, S_IFIFO | S_IFBLK | S_IFSOCK);
    !is_missing && mode & S_IFMT == kind
}

/// `Stats.prototype._checkModeProperty(property)`.
fn check_mode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = object_of(cx, this, nt)?;
    let property = args.get(0);
    if is_missing(property) {
        return Ok(result(this, nt, Local::boolean(false)));
    }
    let mode = cx.get_v(this, "mode")?;
    let mode = cx.to_numeric(mode)?;
    if cx.is_bigint(mode) {
        return Err(cx.throw_type_error(MIXED));
    }
    let bits = cx.to_int32(mode)? & S_IFMT;
    let is = property.as_number() == Some(f64::from(bits));
    Ok(result(this, nt, Local::boolean(is)))
}

/// `BigIntStats.prototype._checkModeProperty(property)`.
fn check_big_mode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = object_of(cx, this, nt)?;
    let property = args.get(0);
    if is_missing(property) {
        return Ok(result(this, nt, Local::boolean(false)));
    }
    let mode = cx.get_v(this, "mode")?;
    let mode = cx.to_numeric(mode)?;
    if !cx.is_bigint(mode) {
        return Err(cx.throw_type_error(MIXED));
    }
    let low = cx.bigint_as_int_n(64, mode)?;
    let bits = cx.bigint_to_i128(low).unwrap_or(0) & i128::from(S_IFMT);
    // (`BigInt(property)`)
    let property = cx.to_primitive(property, ToPrimitiveHint::Number)?;
    let property = match property.as_number() {
        Some(n) => cx.number_to_bigint(n)?,
        None => cx.to_bigint(property)?,
    };
    let is = cx.bigint_to_i128(property) == Some(bits);
    Ok(result(this, nt, Local::boolean(is)))
}

struct IsEntry<const KIND: i32>;

impl<const KIND: i32> HostForm for IsEntry<KIND> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let key = cx.as_key(data)?;
        let kind = cx.stored_prop(this, key)?;
        let same = match kind.as_int32() {
            Some(n) => n == KIND,
            None => kind.as_number() == Some(f64::from(KIND)),
        };
        Some(Local::boolean(same))
    }
}

/// `Dirent.prototype.isFile` and its friends: `this[kType] === KIND`.
fn is_entry<'s, const KIND: i32>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let symbol = cx.closure_data(args.callee());
    let kind = match cx.as_key(symbol) {
        Some(key) => cx.get_v(this, key)?,
        None => Local::undefined(),
    };
    let same = match kind.as_int32() {
        Some(n) => n == KIND,
        None => kind.as_number() == Some(f64::from(KIND)),
    };
    Ok(Local::boolean(same))
}

// ---- the dates -----------------------------------------------------------------------------------

/// node's `setOwnProperty`.
#[inline(never)]
fn set_own<'s>(cx: &mut Cx<'s>, this: Local<'s>, name: &str, v: Local<'s>) -> JsResult<Local<'s>> {
    let Some(o) = this.as_object() else {
        return Err(cx.throw_type_error("Object.defineProperty called on non-object"));
    };
    cx.define_property_or_throw(o, name, PropertyDescriptor::data(v, true, true, true))?;
    Ok(v)
}

/// The getter of the date `I`: `setOwnProperty(this, 'atime', dateFromMs(this.atimeMs))`.
fn date_get<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = DATE_NAMES.get(I).copied().unwrap_or_default();
    let ms = NAMES.get(OF_BASE + I).copied().unwrap_or_default();
    make_date(cx, this, name, ms)
}

/// (see [`date_get`]: one body for the 4 dates)
#[inline(never)]
fn make_date<'s>(cx: &mut Cx<'s>, this: Local<'s>, name: &str, ms: &str) -> JsResult<Local<'s>> {
    let ms = cx.get_v(this, ms)?;
    // `new Date(Math.round(Number(ms)))`
    let ms = cx.to_numeric(ms)?;
    let ms = if cx.is_bigint(ms) {
        cx.bigint_to_number(ms)
    } else {
        ms.as_number().unwrap_or(f64::NAN)
    };
    let proto = cx.intrinsic(IntrinsicId::DatePrototype);
    let date = cx.new_object_with_slots(proto, ObjectClass::Date, 1);
    cx.set_slot(date, ObjectClass::Date, 0, Local::number(time_of(ms)))?;
    set_own(cx, this, name, date.into())
}

/// The time value of `new Date(Math.round(ms))`: the nearest whole number, a half goes up; NaN out of the range of
/// TimeClip (§21.4.1.31).
fn time_of(ms: f64) -> f64 {
    let below = ms.floor();
    let whole = if ms - below >= 0.5 {
        below + 1.0
    } else {
        below
    };
    if whole.abs() <= 8.64e15 {
        whole + 0.0
    } else {
        f64::NAN
    }
}

fn date_set<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = DATE_NAMES.get(I).copied().unwrap_or_default();
    set_own(cx, this, name, args.get(0))?;
    Ok(Local::undefined())
}

// ---- StatFs --------------------------------------------------------------------------------------

const STATFS_NAMES: [&str; 8] = [
    "type", "bsize", "frsize", "blocks", "bfree", "bavail", "files", "ffree",
];
/// The record of `StatFs`: `[class, model, free]`.
const STATFS_MODEL: u64 = 1;
const STATFS_FREE: u64 = 2;

fn statfs_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("StatFs", 8, new_statfs);
}

fn new_statfs<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        return Err(cx.throw_type_error("Class constructor StatFs cannot be invoked without 'new'"));
    };
    let o = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    for (i, name) in STATFS_NAMES.iter().enumerate() {
        cx.put(o, *name, args.get(i))?;
    }
    Ok(o.into())
}

/// Makes the class `StatFs` and its model; its record.
pub(super) fn make_statfs<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
    let record = cx.new_record(&[Local::undefined(); 3]);
    let class = cx.new_host_class(statfs_table, record, None)?;
    let proto = prototype(cx, class.into())?;
    let none = Local::undefined();
    let mut fields = [(cx.key("type"), none); 8];
    for (field, name) in fields.iter_mut().zip(STATFS_NAMES) {
        field.0 = cx.key(name);
    }
    let model = cx.new_template(proto, &fields);
    front::put_slot(cx, record.into(), 0, class);
    front::put_slot(cx, record.into(), STATFS_MODEL, model);
    Ok(record)
}

/// A `StatFs` instance for the 8 numbers from `ep9_os::files::system_stats`.
pub(super) fn statfs_of<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    numbers: [u64; 8],
    bigint: bool,
) -> JsResult<Local<'s>> {
    let mut out = [Local::undefined(); 8];
    if bigint {
        for (to, n) in out.iter_mut().zip(numbers) {
            *to = cx.bigint_from_i128(i128::from(n))?;
        }
    } else {
        for (to, n) in out.iter_mut().zip(numbers) {
            *to = Local::number(n as f64);
        }
    }
    let [model] = slots(cx, record, STATFS_MODEL)?;
    copy(cx, (record, STATFS_FREE), model, &out)
}
