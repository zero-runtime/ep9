//! The closure data of the functions of `node:events`: one record, an Array that only Rust writes and no
//! program reaches. It holds each JS value that the functions need (symbols, keys, the class, the model
//! object, the default count), so Rust keeps none between two calls (H40 rule 4).

use ep9_vm::{Args, Cx, JsArray, JsKey, JsObject, JsResult, Local};

/// The items of the record. The first 5 are the keys of the fields of an emitter, in node's order
/// (`EventEmitter.init`): field i of the model object has the key of item i.
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub(super) enum Item {
    Events,
    Count,
    ShapeMode,
    MaxListeners,
    Capture,
    ErrorMonitor,
    Emitting,
    Rejection,
    /// The symbols of the iterator of `on`: `[kWatermarkData]`, and the option for the first argument alone.
    Watermark,
    FirstParam,
    MaxOfTarget,
    MaxOfTargetWarned,
    KeyError,
    KeyNewListener,
    KeyRemoveListener,
    KeyListener,
    KeyWarned,
    KeyInit,
    KeyCapture,
    KeyOn,
    KeyPrependListener,
    KeyEmit,
    KeyPrototype,
    KeyApply,
    KeyCall,
    /// An object with the 5 fields: the shape of a new emitter.
    Like,
    /// An object with all of them but `_eventsCount`: `init` adds the last 3 to an object that has its own
    /// `_events`.
    LikeRest,
    /// A function with the steps of a wrapper of `once`: each wrapper is another one like it (`Cx::closure_model`).
    Wrapper,
    /// `emitUnhandledRejectionOrErr`: node has one for all emitters.
    OnRejection,
    Class,
    /// `defaultMaxListeners`.
    DefaultMax,
    /// The options of the listener of `addAbortListener`; undefined before the first one.
    AbortOptions,
    /// The keep table `K`, for the other modules.
    Keep,
    /// `undefined`, `0` and `false`, for the prototype object.
    Undefined,
    Zero,
    False,
}

pub(super) const ITEMS: usize = Item::False as usize + 1;

/// The record of the module whose function runs.
#[derive(Clone, Copy)]
pub(super) struct Data<'s>(Local<'s, JsArray>);

impl<'s> Data<'s> {
    /// A record with each item undefined: [`Data::put`] fills it.
    pub(super) fn new(cx: &mut Cx<'s>) -> Data<'s> {
        Data(cx.new_record(&[Local::undefined(); ITEMS]))
    }

    /// The record of the host function that runs.
    #[inline(always)]
    pub(super) fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
        let data = cx.closure_data(args.callee());
        Data::from(cx, data)
    }

    #[inline(always)]
    pub(super) fn try_from(v: Local<'s>) -> Option<Data<'s>> {
        v.as_array().map(Data)
    }

    #[inline(always)]
    pub(super) fn from_array(data: Local<'s, JsArray>) -> Data<'s> {
        Data(data)
    }

    #[inline(always)]
    pub(super) fn from(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Data<'s>> {
        match v.as_array() {
            Some(data) => Ok(Data(data)),
            None => Err(cx.throw_type_error("ep9_rt: a function of node:events with no data")),
        }
    }

    pub(super) fn value(self) -> Local<'s> {
        self.0.into()
    }

    #[inline(always)]
    pub(super) fn item(self, cx: &Cx<'s>, i: Item) -> Local<'s> {
        cx.record_item(self.0, i as usize)
            .unwrap_or(Local::undefined())
    }

    /// Item `i`, a property key.
    #[inline(never)]
    pub(super) fn key(self, cx: &mut Cx<'s>, i: Item) -> JsResult<Local<'s, JsKey>> {
        self.key_here(cx, i)
    }

    /// [`Data::key`] in the code of the caller.
    #[inline(always)]
    pub(super) fn key_here(self, cx: &mut Cx<'s>, i: Item) -> JsResult<Local<'s, JsKey>> {
        let v = self.item(cx, i);
        match cx.as_key(v) {
            Some(key) => Ok(key),
            None => Err(cx.throw_type_error("ep9_rt: the record of node:events has no such key")),
        }
    }

    /// Item `i`, an object.
    #[inline(never)]
    pub(super) fn object(self, cx: &mut Cx<'s>, i: Item) -> JsResult<Local<'s, JsObject>> {
        match self.item(cx, i).as_object() {
            Some(o) => Ok(o),
            None => Err(cx.throw_type_error("ep9_rt: the record of node:events has no object")),
        }
    }

    pub(super) fn put(self, cx: &mut Cx<'s>, i: Item, v: impl Into<Local<'s>>) {
        // (each item is there from the start, so this is a store)
        let stored = cx.set_dense_item(self.0, i as u64, v);
        debug_assert!(stored, "item {i:?} of the record of node:events");
    }
}
