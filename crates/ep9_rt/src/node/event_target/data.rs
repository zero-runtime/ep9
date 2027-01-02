//! The closure data of the functions of a host class (`ep9_vm::HostTable`): one record, an Array that
//! only Rust writes and no program reaches. It holds each JS value that the functions need (symbols,
//! private names, keys, prototypes, model objects), so Rust keeps none between two calls (H40 rule 4).
//! The form is that of the trial (`web/class_data.rs`); an item has a name of an enum.

use ep9_vm::{Args, Cx, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local, Throw};

/// The name of an item: an enum of the class, `as u64`.
pub(crate) trait Item: Copy {
    fn at(self) -> u64;
}

/// The record of the class whose function runs.
#[derive(Clone, Copy)]
pub(crate) struct Data<'s>(Local<'s, JsArray>);

impl<'s> Data<'s> {
    /// A record of `N` items, all undefined: [`Data::put`] fills it.
    pub(crate) fn make<const N: usize>(cx: &mut Cx<'s>) -> Data<'s> {
        Data(cx.new_record(&[Local::undefined(); N]))
    }

    /// The record of the host function that runs.
    #[inline(never)]
    pub(crate) fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
        match Data::from(cx.closure_data(args.callee())) {
            Some(data) => Ok(data),
            None => Err(broken(cx)),
        }
    }

    /// The record from the closure data that a short form gets.
    #[inline(always)]
    pub(crate) fn from(data: Local<'s>) -> Option<Data<'s>> {
        data.as_array().map(Data)
    }

    pub(crate) fn value(self) -> Local<'s> {
        self.0.into()
    }

    #[inline(always)]
    pub(crate) fn item(self, cx: &Cx<'s>, i: impl Item) -> Local<'s> {
        self.item_at(cx, i.at())
    }

    #[inline(never)]
    fn item_at(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        self.at(cx, i)
    }

    /// Item `i`, a model object, on a path that is run at each event.
    #[inline(always)]
    pub(crate) fn like(self, cx: &Cx<'s>, i: impl Item) -> Option<Local<'s, JsObject>> {
        self.at(cx, i.at()).as_object()
    }

    /// Item `i`, a property key or a private name, on such a path.
    #[inline(always)]
    pub(crate) fn short_key(self, cx: &Cx<'s>, i: impl Item) -> Option<Local<'s, JsKey>> {
        cx.as_key(self.at(cx, i.at()))
    }

    #[inline(always)]
    fn at(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        cx.dense_element(self.0, i).unwrap_or(Local::undefined())
    }

    /// Item `i`, a property key or a private name.
    #[inline]
    pub(crate) fn key(self, cx: &mut Cx<'s>, i: impl Item) -> JsResult<Local<'s, JsKey>> {
        self.key_at(cx, i.at())
    }

    #[inline(never)]
    fn key_at(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, JsKey>> {
        let v = self.at(cx, i);
        match cx.as_key(v) {
            Some(key) => Ok(key),
            None => Err(broken(cx)),
        }
    }

    /// Item `i`, an object (a class, a prototype, a model object).
    #[inline]
    pub(crate) fn object(self, cx: &mut Cx<'s>, i: impl Item) -> JsResult<Local<'s, JsObject>> {
        self.object_at(cx, i.at())
    }

    #[inline(never)]
    fn object_at(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s, JsObject>> {
        match self.at(cx, i).as_object() {
            Some(o) => Ok(o),
            None => Err(broken(cx)),
        }
    }

    pub(crate) fn put(
        self,
        cx: &mut Cx<'s>,
        i: impl Item,
        v: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let v = v.into();
        if cx.set_dense_item(self.0, i.at(), v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i.at(), v)
    }

    /// `{ [names[0]]: values[0], … }`. Item `i` is its model: a form that is made often.
    pub(crate) fn new_like<const N: usize>(
        self,
        cx: &mut Cx<'s>,
        i: impl Item,
        names: &[&'static str; N],
        values: &[Local<'s>; N],
    ) -> JsResult<Local<'s, JsObject>> {
        if let Some(like) = self.like(cx, i)
            && let Some(o) = cx.new_object_from(like, values)
        {
            return Ok(o);
        }
        self.first_like(cx, i.at(), names, values)
    }

    #[cold]
    fn first_like<const N: usize>(
        self,
        cx: &mut Cx<'s>,
        i: u64,
        names: &[&'static str; N],
        values: &[Local<'s>; N],
    ) -> JsResult<Local<'s, JsObject>> {
        let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
        let fields = names.map(|name| (cx.key(name), Local::undefined()));
        let like = cx.new_template(proto, &fields);
        cx.set_dense_item(self.0, i, like);
        if let Some(o) = cx.new_object_from(like, values) {
            return Ok(o);
        }
        let o = cx.new_object();
        for (name, v) in names.iter().zip(values) {
            cx.create_data_property_or_throw(o, *name, *v)?;
        }
        Ok(o)
    }
}

#[cold]
fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: a class record with no such item")
}
