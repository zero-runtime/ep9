//! The closure data of the functions of a host table (`ep9_vm::HostTable`): one record, an Array that
//! only Rust writes and no program reaches. It holds each JS value that the functions need (symbols,
//! private names, prototypes, model objects), so Rust keeps none between two calls (H40 rule 4).

use ep9_vm::{Args, Cx, JsArray, JsKey, JsObject, JsResult, Local};

use super::calls::type_error as broken;

/// The record of the function that runs.
#[derive(Clone, Copy)]
pub(in crate::node) struct Data<'s>(Local<'s, JsArray>);

impl<'s> Data<'s> {
    /// A record of `N` items, all undefined: [`Data::put`] fills it.
    pub(in crate::node) fn new<const N: usize>(cx: &mut Cx<'s>) -> Data<'s> {
        Data(cx.new_record(&[Local::undefined(); N]))
    }

    /// The record of the host function that runs.
    #[inline(always)]
    pub(in crate::node) fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
        match Data::from(cx.closure_data(args.callee())) {
            Some(data) => Ok(data),
            None => Err(broken(cx, "ep9_rt: a host function with no data")),
        }
    }

    #[inline(always)]
    pub(in crate::node) fn from(data: Local<'s>) -> Option<Data<'s>> {
        data.as_array().map(Data)
    }

    pub(in crate::node) fn value(self) -> Local<'s> {
        self.0.into()
    }

    pub(in crate::node) fn item(self, cx: &Cx<'s>, i: impl Into<u64>) -> Local<'s> {
        self.item_at(cx, i.into())
    }

    /// Item `i`, a symbol, a key or a private name.
    pub(in crate::node) fn key(
        self,
        cx: &mut Cx<'s>,
        i: impl Into<u64>,
    ) -> JsResult<Local<'s, JsKey>> {
        self.key_at(cx, i.into())
    }

    /// Item `i`, an object (a prototype, a model object, a class).
    pub(in crate::node) fn object(
        self,
        cx: &mut Cx<'s>,
        i: impl Into<u64>,
    ) -> JsResult<Local<'s, JsObject>> {
        self.object_at(cx, i.into())
    }

    // (One copy each: a read is 130 bytes of code and 2 ns, and there are 60 of them.)

    #[inline(never)]
    fn item_at(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        cx.dense_element(self.0, i).unwrap_or(Local::undefined())
    }

    #[inline(never)]
    fn key_at(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, JsKey>> {
        let v = self.item_at(cx, i);
        match cx.as_key(v) {
            Some(key) => Ok(key),
            None => Err(broken(cx, "ep9_rt: a record with no key")),
        }
    }

    #[inline(never)]
    fn object_at(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, JsObject>> {
        let v = cx.dense_element(self.0, i);
        match v.and_then(|v| v.as_object()) {
            Some(o) => Ok(o),
            None => Err(broken(cx, "ep9_rt: a record with no object")),
        }
    }

    pub(in crate::node) fn put(
        self,
        cx: &mut Cx<'s>,
        i: impl Into<u64>,
        v: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let (i, v) = (i.into(), v.into());
        if cx.set_dense_item(self.0, i, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i, v)
    }
}
