//! The closure data of the functions of a host class (`ep9_vm::HostTable`): one record, an Array that
//! only Rust writes and no program reaches. It holds each JS value that the functions need (symbols,
//! private names, keys, prototypes, model objects), so Rust keeps none between two calls (H40 rule 4).

use ep9_vm::{Args, Cx, JsArray, JsKey, JsObject, JsResult, Local};

/// The record of the class whose function runs.
#[derive(Clone, Copy)]
pub(super) struct Data<'s>(Local<'s, JsArray>);

impl<'s> Data<'s> {
    /// A record of `n` items, all undefined: [`Data::put`] fills it.
    pub(super) fn new<const N: usize>(cx: &mut Cx<'s>) -> Data<'s> {
        Data(cx.new_record(&[Local::undefined(); N]))
    }

    /// The record of the host function that runs.
    #[inline(always)]
    pub(super) fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
        match Data::from(cx.closure_data(args.callee())) {
            Some(data) => Ok(data),
            None => Err(cx.throw_type_error("ep9_rt: a class function with no data")),
        }
    }

    /// The record from the closure data that a short form gets.
    #[inline(always)]
    pub(super) fn from(data: Local<'s>) -> Option<Data<'s>> {
        data.as_array().map(Data)
    }

    pub(super) fn value(self) -> Local<'s> {
        self.0.into()
    }

    #[inline(always)]
    pub(super) fn item(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        cx.dense_element(self.0, i).unwrap_or(Local::undefined())
    }

    /// Item `i`, a property key or a private name.
    #[inline(always)]
    pub(super) fn key(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, JsKey>> {
        let v = self.item(cx, i);
        match cx.as_key(v) {
            Some(key) => Ok(key),
            None => Err(cx.throw_type_error("ep9_rt: a class record with no key")),
        }
    }

    /// Item `i`, an object (a prototype, a model object).
    #[inline(always)]
    pub(super) fn object(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, JsObject>> {
        match self.item(cx, i).as_object() {
            Some(o) => Ok(o),
            None => Err(cx.throw_type_error("ep9_rt: a class record with no object")),
        }
    }

    pub(super) fn put(self, cx: &mut Cx<'s>, i: u64, v: impl Into<Local<'s>>) -> JsResult<()> {
        let v = v.into();
        if cx.set_dense_item(self.0, i, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i, v)
    }
}
