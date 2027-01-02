//! The objects of `node:crypto` with a part in Rust: a key, a cipher, a signature that goes on.
//!
//! ```text
//!  object   #native = n  ─►  State.live[n - 1]   { the weak reference to the object, its [`Native`], its weight }
//!           0: closed
//! ```
//!
//! The collector says when an object is dead: then its entry goes at the next look for dead ones ([`add`]), which comes
//! after as many new entries as there were at the last look. An object that is done (`digest()`, `final()`, `sign()`)
//! gives its entry back at once.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ep9_crypto::cipher::Crypter;
use ep9_crypto::dh::Group as DhGroup;
use ep9_crypto::digest::Sum;
use ep9_crypto::ec::Ecdh;
use ep9_crypto::key::KeyData;
use ep9_crypto::mac::Hmac;
use ep9_crypto::x509::Cert;
use ep9_vm::{
    Cx, HostTable, IntrinsicId, JsKey, JsObject, JsResult, Local, PropertyDescriptor, WeakId,
};

use super::Item;
use super::calls;
use super::data::Data;
use super::webcrypto::CryptoKeyData;
use crate::node::shared;

/// What a runtime has for `node:crypto`.
#[derive(Default)]
pub(crate) struct State {
    pub(super) live: RefCell<LiveParts>,
    pub(super) jobs: RefCell<HashMap<u32, super::jobs::Waiting>>,
    /// How many of them are short.
    pub(super) short_jobs: Cell<u32>,
    /// The codes of the warnings that came already.
    pub(super) warned: RefCell<HashSet<&'static str>>,
}

/// The part in Rust of an object.
pub(super) enum Native {
    Hmac(Box<Hmac>),
    Cipher(Box<Crypter>),
    Sum(Box<Sum>),
    Group(Box<DhGroup>),
    Ecdh(Box<Ecdh>),
    KeyObject(Arc<KeyData>),
    CryptoKey(Arc<CryptoKeyData>),
    Cert(Arc<Cert>),
}

impl Native {
    /// What the collector hears of its memory: about the size of it.
    fn weight(&self) -> usize {
        match self {
            Native::Hmac(_) | Native::Sum(_) => 700,
            Native::Cipher(_) => 600,
            Native::Group(_) | Native::Ecdh(_) => 1000,
            Native::KeyObject(key) => key.weight(),
            Native::CryptoKey(key) => key.key.weight() + 100,
            Native::Cert(_) => 4000,
        }
    }
}

struct PartEntry {
    weak: WeakId,
    weight: usize,
    native: Native,
}

#[derive(Default)]
pub(super) struct LiveParts {
    list: Vec<Option<PartEntry>>,
    free: Vec<usize>,
    count: usize,
    /// At this count the next new entry looks for dead objects.
    sweep_at: usize,
}

/// The least count of entries that makes a look for dead objects.
const FIRST_SWEEP: usize = 256;

impl LiveParts {
    pub(super) fn get(&mut self, id: usize) -> Option<&mut Native> {
        let entry = self.list.get_mut(id.checked_sub(1)?)?.as_mut()?;
        Some(&mut entry.native)
    }

    fn put(&mut self, entry: PartEntry) -> usize {
        self.count += 1;
        let at = self.free.pop().unwrap_or(self.list.len());
        match self.list.get_mut(at) {
            Some(place) => *place = Some(entry),
            None => self.list.push(Some(entry)),
        }
        at + 1
    }

    fn take(&mut self, id: usize) -> Option<PartEntry> {
        let at = id.checked_sub(1)?;
        let entry = self.list.get_mut(at)?.take()?;
        self.free.push(at);
        self.count -= 1;
        // (after a time with many objects the next look for dead ones comes as early as before it)
        self.sweep_at = self.sweep_at.min(self.count * 2 + FIRST_SWEEP);
        Some(entry)
    }

    fn dead(&self, cx: &Cx<'_>) -> Vec<usize> {
        let ids = (1..).zip(&self.list);
        let dead = ids.filter(|(_, entry)| {
            let weak = entry.as_ref().map(|entry| entry.weak);
            weak.is_some_and(|weak| cx.weak_value(weak).is_none())
        });
        dead.map(|(id, _)| id).collect::<Vec<usize>>()
    }
}

/// Takes the entry `id` away, with its part in Rust.
pub(super) fn free(cx: &mut Cx<'_>, id: usize) -> JsResult<Option<Native>> {
    let entry = shared(cx)?.crypto.live.borrow_mut().take(id);
    let Some(entry) = entry else {
        return Ok(None);
    };
    cx.drop_weak(entry.weak);
    cx.remove_external_bytes(entry.weight);
    Ok(Some(entry.native))
}

/// A new entry for the object `o`: its number.
fn add<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, native: Native) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let dead = {
        let live = rt.crypto.live.borrow();
        match live.count >= live.sweep_at.max(FIRST_SWEEP) {
            true => Some(live.dead(cx)),
            false => None,
        }
    };
    if let Some(dead) = dead {
        for id in dead {
            free(cx, id)?;
        }
        let mut live = rt.crypto.live.borrow_mut();
        live.sweep_at = live.count * 2 + FIRST_SWEEP;
    }
    let weight = native.weight();
    // (false: the count of the collector is full)
    let weight = match cx.add_external_bytes(weight) {
        true => weight,
        false => 0,
    };
    let weak = cx.new_weak(o, 0);
    let id = rt.crypto.live.borrow_mut().put(PartEntry {
        weak,
        weight,
        native,
    });
    Ok(Local::number(id as f64))
}

// ---- the classes ----------------------------------------------------------------------------------

/// The classes whose objects have a part in Rust. In the record each one has 3 items from [`Item::Classes`] on: the
/// class, its first `prototype`, and a model object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Class {
    Hmac,
    Cipheriv,
    Decipheriv,
    Sign,
    Verify,
    DiffieHellman,
    DiffieHellmanGroup,
    Ecdh,
    KeyObject,
    AsymmetricKeyObject,
    SecretKeyObject,
    PublicKeyObject,
    PrivateKeyObject,
    X509Certificate,
    Certificate,
    CryptoKey,
}

pub(super) const CLASSES: usize = Class::CryptoKey as usize + 1;

/// The most fields of an object: the number, and those of [`Class::fields`].
const FIELDS: usize = 3;

impl Class {
    fn table(self) -> fn(&mut HostTable) {
        match self {
            Class::Hmac => super::hmac::class,
            Class::Cipheriv => super::cipher::class::<true>,
            Class::Decipheriv => super::cipher::class::<false>,
            Class::Sign => super::sig::class::<true>,
            Class::Verify => super::sig::class::<false>,
            Class::DiffieHellman => super::dh::class::<false>,
            Class::DiffieHellmanGroup => super::dh::class::<true>,
            Class::Ecdh => super::dh::ecdh_class,
            Class::KeyObject => super::keys::class,
            Class::AsymmetricKeyObject => super::keys::asymmetric_class,
            Class::SecretKeyObject => super::keys::secret_class,
            Class::PublicKeyObject => super::keys::public_class,
            Class::PrivateKeyObject => super::keys::private_class,
            Class::X509Certificate => super::x509::class,
            Class::Certificate => super::certificate::class,
            Class::CryptoKey => super::webcrypto::crypto_key_class,
        }
    }

    fn parent<'s>(self, cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
        Ok(Some(match self {
            Class::Hmac | Class::Cipheriv | Class::Decipheriv => data.object(cx, Item::Lazy)?,
            Class::AsymmetricKeyObject | Class::SecretKeyObject => {
                Class::KeyObject.ctor(cx, data)?
            }
            Class::PublicKeyObject | Class::PrivateKeyObject => {
                Class::AsymmetricKeyObject.ctor(cx, data)?
            }
            _ => return Ok(None),
        }))
    }

    /// The names of node's own properties that the constructor writes, after the private one.
    fn fields(self) -> &'static [&'static str] {
        match self {
            Class::Hmac => &["_options"],
            Class::Cipheriv | Class::Decipheriv => &["_decoder", "_options"],
            Class::KeyObject
            | Class::SecretKeyObject
            | Class::PublicKeyObject
            | Class::PrivateKeyObject => &["#details"],
            Class::X509Certificate | Class::CryptoKey => &["#first", "#second"],
            Class::Ecdh => &["#first"],
            _ => &[],
        }
    }

    pub(super) fn item(self, which: u64) -> u64 {
        Item::Classes as u64 + 3 * self as u64 + which
    }

    /// The class, made at its first use.
    pub(super) fn ctor<'s>(self, cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s, JsObject>> {
        if let Some(made) = data.item(cx, self.item(0)).as_object() {
            return Ok(made);
        }
        let parent = self.parent(cx, data)?;
        let parent = parent.and_then(|parent| parent.as_function());
        let class = cx.new_host_class(self.table(), data.value(), parent)?;
        let class: Local<'s, JsObject> = class.into();
        let proto = calls::read(cx, class.into(), "prototype")?;
        let Some(proto) = proto.as_object() else {
            return Err(calls::type_error(cx, "ep9_rt: a class with no prototype"));
        };
        let proto = match self {
            // node: an object has a prototype of its class inside, and that one has `CryptoKey.prototype`.
            Class::CryptoKey => {
                let inner = cx.new_object_with_proto(proto);
                let own = PropertyDescriptor::data(class.into(), true, false, true);
                calls::define(cx, inner, "constructor", own)?;
                inner
            }
            _ => proto,
        };
        let none = Local::undefined();
        let first = data.key(cx, Item::KeyNative)?;
        let mut fields = [(first, none); FIELDS];
        fields[0].1 = Local::int32(0);
        let names = self.fields();
        for (to, name) in fields.iter_mut().skip(1).zip(names) {
            to.0 = field_key(cx, data, name)?;
        }
        let fields = fields.get(..=names.len()).unwrap_or_default();
        let like = cx.new_template(proto, fields);
        data.put(cx, self.item(1), proto)?;
        data.put(cx, self.item(2), like)?;
        data.put(cx, self.item(0), class)?;
        Ok(class)
    }

    pub(super) fn proto<'s>(
        self,
        cx: &mut Cx<'s>,
        data: Data<'s>,
    ) -> JsResult<Local<'s, JsObject>> {
        self.ctor(cx, data)?;
        data.object(cx, self.item(1))
    }

    /// An object of this class with the part `native` and the values `fields` of [`Class::fields`]. `target`: the
    /// `new.target` of the constructor, or undefined.
    pub(super) fn object<'s>(
        self,
        cx: &mut Cx<'s>,
        data: Data<'s>,
        target: Local<'s>,
        native: Option<Native>,
        fields: &[Local<'s>],
    ) -> JsResult<Local<'s, JsObject>> {
        let class = self.ctor(cx, data)?;
        let first = data.object(cx, self.item(1))?;
        let like = data.object(cx, self.item(2))?;
        let mut values = [Local::int32(0); FIELDS];
        for (to, v) in values.iter_mut().skip(1).zip(fields) {
            *to = *v;
        }
        let values = values.get(..=fields.len()).unwrap_or_default();
        let is_own = target.is_undefined() || target.is_same_bits(&class);
        let proto = match target.as_object().filter(|_| !is_own) {
            Some(target) => {
                cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?
            }
            None => first,
        };
        let made = match proto.is_same_bits(&first) {
            true => cx.new_object_from(like, values),
            false => None,
        };
        let o = match made {
            Some(o) => o,
            None => {
                let o = cx.new_object_with_proto(proto);
                let native = data.key(cx, Item::KeyNative)?;
                cx.private_define(o, native, Local::int32(0));
                for (name, v) in self.fields().iter().zip(fields) {
                    let key = field_key(cx, data, name)?;
                    match name.starts_with('#') {
                        true => {
                            cx.private_define(o, key, *v);
                        }
                        false => cx.put(o, key, *v)?,
                    }
                }
                o
            }
        };
        if let Some(native) = native {
            let id = add(cx, o, native)?;
            if !cx.set_field_of(o, like, 0, id) {
                let key = data.key(cx, Item::KeyNative)?;
                cx.private_set(o, key, id);
            }
        }
        Ok(o)
    }
}

/// The key of a field of [`Class::fields`].
fn field_key<'s>(cx: &mut Cx<'s>, data: Data<'s>, name: &str) -> JsResult<Local<'s, JsKey>> {
    match name {
        "#details" | "#first" => data.key(cx, Item::KeyFirst),
        "#second" => data.key(cx, Item::KeySecond),
        name => Ok(cx.key(name)),
    }
}

// ---- the part of an object ------------------------------------------------------------------------

/// The number of the part of `v`: 0 if it gave it back. `None` if it is no object of these classes.
pub(super) fn id_of<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<Option<usize>> {
    if !v.is_object() {
        return Ok(None);
    }
    let key = data.key(cx, Item::KeyNative)?;
    let id = cx.private_get(v, key).and_then(|id| id.as_number());
    Ok(id.map(|id| id as usize))
}

/// Takes the part of `v` away.
pub(super) fn take<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<Option<Native>> {
    let Some(id) = id_of(cx, data, v)? else {
        return Ok(None);
    };
    let key = data.key(cx, Item::KeyNative)?;
    cx.private_set(v, key, Local::int32(0));
    free(cx, id)
}

/// The value of the private field `#first` of `v`.
pub(super) fn first<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let key = data.key(cx, Item::KeyFirst)?;
    Ok(cx.private_get(v, key).unwrap_or(Local::undefined()))
}

pub(super) fn set_first<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    to: Local<'s>,
) -> JsResult<()> {
    let key = data.key(cx, Item::KeyFirst)?;
    cx.private_set(v, key, to);
    Ok(())
}

/// The value of the private field `#second` of `v`.
pub(super) fn second<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let key = data.key(cx, Item::KeySecond)?;
    Ok(cx.private_get(v, key).unwrap_or(Local::undefined()))
}

pub(super) fn set_second<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    to: Local<'s>,
) -> JsResult<()> {
    let key = data.key(cx, Item::KeySecond)?;
    cx.private_set(v, key, to);
    Ok(())
}

// ---- what other modules ask -----------------------------------------------------------------------

/// A part that a clone of its object shares, also in another thread.
#[derive(Clone)]
pub(crate) enum SharedKey {
    KeyObject(Arc<KeyData>),
    CryptoKey(Arc<CryptoKeyData>),
    Cert(Arc<Cert>),
}

/// The part of a KeyObject, a CryptoKey or an X509Certificate; `None` for another value.
pub(crate) fn shared_key<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<SharedKey>> {
    let Some(data) = super::data_if_there(cx)? else {
        return Ok(None);
    };
    let Some(id) = id_of(cx, data, v)? else {
        return Ok(None);
    };
    Ok(match shared(cx)?.crypto.live.borrow_mut().get(id) {
        Some(Native::KeyObject(key)) => Some(SharedKey::KeyObject(Arc::clone(key))),
        Some(Native::CryptoKey(key)) => Some(SharedKey::CryptoKey(Arc::clone(key))),
        Some(Native::Cert(cert)) => Some(SharedKey::Cert(Arc::clone(cert))),
        _ => None,
    })
}

/// A new object with this part, in the realm of `k`.
pub(crate) fn open_key<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    key: &SharedKey,
) -> JsResult<Local<'s>> {
    let data = super::data_of(cx, k)?;
    match key {
        SharedKey::KeyObject(key) => super::keys::key_object(cx, data, Arc::clone(key)),
        SharedKey::CryptoKey(key) => super::webcrypto::crypto_key(cx, data, Arc::clone(key)),
        SharedKey::Cert(cert) => {
            let cert = Cert::clone(cert);
            Ok(super::x509::object(cx, data, Local::undefined(), cert)?.into())
        }
    }
}

/// Whether two keys are the same, as `isDeepStrictEqual` sees them. `None`: `a` is no key.
pub(in crate::node) fn same_keys<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s>,
    b: Local<'s>,
) -> JsResult<Option<bool>> {
    let a = shared_key(cx, a)?;
    if !matches!(a, Some(SharedKey::KeyObject(_) | SharedKey::CryptoKey(_))) {
        return Ok(None);
    }
    Ok(Some(match (a, shared_key(cx, b)?) {
        (Some(SharedKey::KeyObject(a)), Some(SharedKey::KeyObject(b))) => a.equals(&b),
        (Some(SharedKey::CryptoKey(a)), Some(SharedKey::CryptoKey(b))) => a.equals(&b),
        _ => false,
    }))
}
