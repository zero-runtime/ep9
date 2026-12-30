//! The closure data of the functions of a host class (`ep9_vm::HostTable`): one record, an Array that
//! only Rust writes and no program reaches. It holds each JS value that the functions need (symbols,
//! private names, keys, prototypes, model objects), so Rust keeps none between two calls (H40 rule 4).

use ep9_vm::{Args, Cx, JsArray, JsKey, JsObject, JsResult, Local};

/// Where a private field of a class is: the item with the model object of the class, the index of the
/// field there, and the item with its private name.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub(super) like: u64,
    pub(super) index: usize,
    pub(super) name: u64,
}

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

    /// The private name of `field`.
    pub(super) fn name(self, cx: &mut Cx<'s>, field: Place) -> JsResult<Local<'s, JsKey>> {
        self.key(cx, field.name)
    }

    /// Whether this is the record of the class `class`, which is its item `i`.
    pub(super) fn is_of(self, cx: &Cx<'s>, i: u64, class: Local<'s>) -> bool {
        class.is_object() && self.item(cx, i).is_same_bits(&class)
    }

    /// The private field `field` of `this` (any value). `None`: `this` has no such field.
    #[inline(always)]
    pub(super) fn field(
        self,
        cx: &Cx<'s>,
        this: impl Into<Local<'s>>,
        field: Place,
    ) -> Option<Local<'s>> {
        let this = this.into();
        if let Some(like) = self.item(cx, field.like).as_object()
            && let Some(v) = cx.field_of(this, like, field.index)
        {
            return Some(v);
        }
        let name = cx.as_key(self.item(cx, field.name))?;
        cx.private_get(this, name)
    }

    /// Writes the private field `field` of `o`, which has it.
    #[inline(always)]
    pub(super) fn set_field(
        self,
        cx: &mut Cx<'s>,
        o: impl Into<Local<'s>>,
        field: Place,
        v: impl Into<Local<'s>>,
    ) {
        let (o, v) = (o.into(), v.into());
        if let Some(like) = self.item(cx, field.like).as_object()
            && cx.set_field_of(o, like, field.index, v)
        {
            return;
        }
        if let Some(name) = cx.as_key(self.item(cx, field.name)) {
            cx.private_set(o, name, v);
        }
    }

    /// A new object of the class with the model object `like` (an item), whose private names start at the
    /// item `names`. `proto`: another prototype than the one of the class.
    pub(super) fn new_object<const N: usize>(
        self,
        cx: &mut Cx<'s>,
        (like, names): (u64, u64),
        proto: Option<Local<'s, JsObject>>,
        values: &[Local<'s>; N],
    ) -> JsResult<Local<'s, JsObject>> {
        let model = self.object(cx, like)?;
        let proto = match proto {
            Some(proto) => {
                if let Some(o) = cx.new_object_below(proto, model, values) {
                    return Ok(o);
                }
                proto
            }
            None => {
                if let Some(o) = cx.new_object_from(model, values) {
                    return Ok(o);
                }
                match cx.get_prototype_of(model)?.as_object() {
                    Some(proto) => proto,
                    None => return Err(cx.throw_type_error("ep9_rt: a model with no prototype")),
                }
            }
        };
        self.new_model(cx, names, proto, values)
    }

    /// The first object of a class: the model of the others. `proto`: an object or null.
    pub(super) fn new_model<const N: usize>(
        self,
        cx: &mut Cx<'s>,
        names: u64,
        proto: impl Into<Local<'s>>,
        values: &[Local<'s>; N],
    ) -> JsResult<Local<'s, JsObject>> {
        let mut fields = [(self.key(cx, names)?, Local::undefined()); N];
        for ((i, slot), &v) in (names..).zip(&mut fields).zip(values) {
            *slot = (self.key(cx, i)?, v);
        }
        first_object(cx, proto.into(), &fields)
    }

    pub(super) fn put(self, cx: &mut Cx<'s>, i: u64, v: impl Into<Local<'s>>) -> JsResult<()> {
        let v = v.into();
        if cx.set_dense_item(self.0, i, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i, v)
    }
}

/// The first object with the fields `fields`, in order. `proto`: an object or null.
pub(super) fn first_object<'s, const N: usize>(
    cx: &mut Cx<'s>,
    proto: Local<'s>,
    fields: &[(Local<'s, JsKey>, Local<'s>); N],
) -> JsResult<Local<'s, JsObject>> {
    if let Some(proto) = proto.as_object() {
        return Ok(cx.new_template(proto, fields));
    }
    let above = cx.new_object();
    let like = cx.new_template(above, fields);
    if let Some(o) = cx.new_object_below(proto, like, &fields.map(|(_, v)| v)) {
        return Ok(o);
    }
    // (so many forms with no prototype that this one gets no shape of its own)
    let o = cx.new_object_with_proto(proto);
    for &(key, v) in fields {
        cx.create_data_property_or_throw(o, key, v)?;
    }
    Ok(o)
}
