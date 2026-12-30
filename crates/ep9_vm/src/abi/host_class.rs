//! Host classes and host modules (H20 part 2; H40 hook HH-10): the table form of a class, an object or
//! a module of the runtime crate `ep9_rt` whose functions are all host functions.
//!
//! ```text
//!  fn headers(t: &mut HostTable) {                     one function = one table; no static data
//!      t.file("node:internal/headers");                what a stack trace names
//!      t.class("Headers", 0, construct);               the constructor (not for a module or an object)
//!      t.method("get", 1, get).enumerable();           members, in the order of the keys
//!      t.getter("size", size).short_getter::<Size>();  a getter, with a form that needs no host frame
//!      t.text(WellKnownSymbol::TO_STRING_TAG, "Headers");
//!      t.on_class();                                   from here on: the static members
//!      t.method("from", 1, from);
//!  }
//!  cx.new_host_class(headers, data, None)              the constructor, with its prototype object
//!  cx.new_host_class(child, data, Some(parent))        class child extends parent
//!  cx.construct_super(args.callee(), &list, new_target)  super(...list) in the constructor of child
//!  cx.put(this, key, v)                                this[key] = v of a method, in strict code
//!  cx.define_host_members(exports, module, data)       the same members on an object that exists
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | A table is code, not a static | a static with names and functions is one relocation per pointer, which the loader of Linux applies at each start, also for a module that nobody requires |
//! | `data` is the closure data of each function of the table ([`Cx::closure_data`] of `args.callee()`) | Rust keeps no JS value between calls (H40 rule 4): private names, symbols, prototypes and model objects are the items of one record |
//! | One slice of `FunctionInfo` per table and isolate, made at the first use | a class of a second realm shares it; an isolate that does not use the table has nothing |
//! | The keys of a target are new | a table is written by the host: a key that is there already is a bug of the host and panics |
//!
//! The members run no JS when they are made: the targets are ordinary objects or functions.

use core::cell::RefCell;
use core::marker::PhantomData;

use ep9_value::JsResult;

use super::{Cx, HostFn, IntoKey, JsArray, JsFunction, JsObject, Local};
use crate::builtins::{IntrinsicId, PropAttrs, WellKnownSymbol};
use crate::frame::UNDEFINED;
use crate::function_info::{FnName, FunctionInfo, fi_flags};
use crate::leaf::{Leaf, Short, ShortData};
use crate::object::{self, attr};
use crate::runtime::Atom;
use crate::{accessor, atoms, key, property, props, symbol};

/// A table: the function that lists the members (module docs). Its address names the table.
pub type HostTableFn = fn(&mut HostTable);

/// The key of a member.
#[derive(Clone, Copy, Debug)]
pub enum HostKey {
    /// A name (no array index).
    Text(&'static str),
    Symbol(WellKnownSymbol),
    /// `Symbol.for(text)`.
    For(&'static str),
    /// Item `i` of the record `data`: a symbol or a private name of the module.
    Item(u32),
}

impl From<&'static str> for HostKey {
    fn from(text: &'static str) -> HostKey {
        HostKey::Text(text)
    }
}

impl From<WellKnownSymbol> for HostKey {
    fn from(symbol: WellKnownSymbol) -> HostKey {
        HostKey::Symbol(symbol)
    }
}

/// A second, small body of a getter or a method, which the engine calls with no host frame
/// ([`HostMember::short_getter`], [`HostMember::short_getter_gc`], [`HostMember::short`]).
pub trait HostForm {
    /// The result for the receiver `this`, or `None` with nothing changed: then the host function runs
    /// all steps. `a` and `b`: for a getter the closure data and undefined; for a method its first 2
    /// arguments, or for a 0-argument method the closure data in `a` and undefined in `b`.
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>>;
}

/// As [`HostForm`], for a method with 0 to 2 arguments that also reads the function's closure data
/// (`Cx::closure_data`; [`HostMember::short_with_data`]).
pub trait HostDataForm {
    /// The result for the closure data `data`, the receiver `this`, and up to 2 arguments (undefined
    /// past the argument count of the form), or `None` with nothing changed: then the host function
    /// runs all steps.
    fn answer<'s>(
        cx: &mut Cx<'s>,
        data: Local<'s>,
        this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>>;
}

/// [`HostForm`] as a form of `leaf.rs`.
struct Form<F>(PhantomData<F>);

impl<F: HostForm> Short for Form<F> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>> {
        F::answer(cx, this, a, b)
    }
}

/// [`HostDataForm`] as a form of `leaf.rs`.
struct DataForm<F>(PhantomData<F>);

impl<F: HostDataForm> ShortData for DataForm<F> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        data: Local<'s>,
        this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>> {
        F::answer(cx, data, this, a, b)
    }
}

/// One function of a table.
#[derive(Clone, Copy)]
struct FnDef {
    /// `None`: the name of the key.
    name: Option<&'static str>,
    /// "get " or "set ", before the name of the key.
    prefix: &'static str,
    length: u32,
    f: HostFn,
    form: Option<Leaf>,
    constructs: bool,
}

impl FnDef {
    fn new(prefix: &'static str, length: u32, f: HostFn) -> FnDef {
        FnDef {
            name: None,
            prefix,
            length,
            f,
            form: None,
            constructs: false,
        }
    }

    /// The FunctionInfo of the function with the key `key`.
    fn info(&self, key: HostKey) -> FunctionInfo {
        let mut fi = FunctionInfo::host(self.f, "", self.length, self.constructs);
        fi.name = match (self.name, key) {
            (Some(name), _) => FnName::InUnit(name),
            (None, HostKey::Text(text)) if self.prefix.is_empty() => FnName::InUnit(text),
            (None, HostKey::Text(text)) => FnName::Own([self.prefix, text].concat()),
            (None, HostKey::For(text)) => FnName::Own([self.prefix, "[", text, "]"].concat()),
            (None, HostKey::Symbol(w)) => {
                FnName::Own([self.prefix, "[Symbol.", w.name(), "]"].concat())
            }
            // (`named` gives it one)
            (None, HostKey::Item(_)) => FnName::InUnit(""),
        };
        // (a stack trace shows its frame)
        fi.flags |= fi_flags::BUILTIN;
        if let Some(form) = self.form {
            (fi.leaf, fi.leaf_key) = form.parts();
        }
        fi
    }
}

#[derive(Clone, Copy)]
enum Value {
    Method(FnDef),
    Accessor(Option<FnDef>, Option<FnDef>),
    Text(&'static str),
    Number(f64),
    Bool(bool),
    /// Item `i` of the record `data`.
    Item(u32),
    /// The value of an earlier member of the same target.
    Same(&'static str),
    /// The constructor of the table.
    Class,
}

/// One member of a [`HostTable`], for its options.
pub struct HostMember {
    key: HostKey,
    attrs: PropAttrs,
    value: Value,
    is_static: bool,
}

impl HostMember {
    /// {enumerable: true}, as the members of a Web IDL class.
    pub fn enumerable(&mut self) -> &mut HostMember {
        self.attrs.enumerable = true;
        self
    }

    /// Other attributes than {writable, configurable}, or {configurable} for a text and an accessor.
    pub fn attrs(&mut self, attrs: PropAttrs) -> &mut HostMember {
        self.attrs = attrs;
        self
    }

    fn functions(&mut self) -> [Option<&mut FnDef>; 2] {
        match &mut self.value {
            Value::Method(f) => [Some(f), None],
            Value::Accessor(get, set) => [get.as_mut(), set.as_mut()],
            _ => [None, None],
        }
    }

    /// Another `name` than the one of the key, for the function and for both of an accessor.
    pub fn named(&mut self, name: &'static str) -> &mut HostMember {
        for f in self.functions().into_iter().flatten() {
            f.name = Some(name);
        }
        self
    }

    /// The function is one of the old kind: it has a `prototype` and a `[[Construct]]`, as each function
    /// that an API of V8 made. Its host function gets the new.target.
    pub fn constructs(&mut self) -> &mut HostMember {
        for f in self.functions().into_iter().flatten() {
            f.constructs = true;
        }
        self
    }

    /// The form `F` answers the getter with no host frame, or declines: then the host function runs. It
    /// runs no JS, throws nothing and allocates nothing (`leaf.rs`). Its first argument is `data`.
    pub fn short_getter<F: HostForm>(&mut self) -> &mut HostMember {
        if let Value::Accessor(Some(get), _) = &mut self.value {
            get.form = Some(Leaf::short_getter(PhantomData::<Form<F>>));
        }
        self
    }

    /// As [`HostMember::short_getter`], for a getter form that may allocate in the current realm. It
    /// runs no JS and throws nothing (`leaf.rs`). Its first argument is `data`.
    pub fn short_getter_gc<F: HostForm>(&mut self) -> &mut HostMember {
        if let Value::Accessor(Some(get), _) = &mut self.value {
            get.form = Some(Leaf::short_getter_gc(PhantomData::<Form<F>>));
        }
        self
    }

    /// The same for a call of the method with `argc` arguments (at most 2), which `F` gets. It may
    /// allocate; it runs no JS and throws nothing.
    pub fn short<F: HostForm>(&mut self, argc: u32) -> &mut HostMember {
        if let Value::Method(f) = &mut self.value {
            f.form = Some(Leaf::short(argc, PhantomData::<Form<F>>));
        }
        self
    }

    /// As [`HostMember::short`], for a method form that also receives `data` for 0, 1 or 2 arguments.
    /// It may allocate; it runs no JS and throws nothing.
    pub fn short_with_data<F: HostDataForm>(&mut self, argc: u32) -> &mut HostMember {
        if let Value::Method(f) = &mut self.value {
            f.form = Some(Leaf::short_data(argc, PhantomData::<DataForm<F>>));
        }
        self
    }
}

/// The head of a class ([`HostTable::class`]).
#[derive(Clone, Copy)]
struct Head {
    name: &'static str,
    length: u32,
    f: HostFn,
    /// The text of a class and a fixed `prototype`; else those of a function.
    is_class: bool,
}

/// The members that a [`HostTableFn`] lists (module docs).
#[derive(Default)]
pub struct HostTable {
    head: Option<Head>,
    members: Vec<HostMember>,
    is_static: bool,
    file: Option<&'static str>,
}

impl HostTable {
    /// The file that a stack trace names for the functions of the table, as `node:internal/url`;
    /// `<anonymous>` with none.
    pub fn file(&mut self, name: &'static str) {
        self.file = Some(name);
    }

    /// The constructor: `class name { constructor(length arguments) }`, whose `[[Call]]` and
    /// `[[Construct]]` run `f`. `f` gets the new.target, which is undefined for a call, and makes the
    /// object itself.
    pub fn class(&mut self, name: &'static str, length: u32, f: HostFn) {
        self.head = Some(Head {
            name,
            length,
            f,
            is_class: true,
        });
    }

    /// The constructor as a function of the old kind: its text is that of a function, and its
    /// `prototype` is writable.
    pub fn function_class(&mut self, name: &'static str, length: u32, f: HostFn) {
        self.class(name, length, f);
        if let Some(head) = &mut self.head {
            head.is_class = false;
        }
    }

    /// The members from here on are static: properties of the constructor.
    pub fn on_class(&mut self) {
        self.is_static = true;
    }

    /// The members from here on are properties of the prototype object, as at the start of a table.
    pub fn on_prototype(&mut self) {
        self.is_static = false;
    }

    // Not in line: a table is a list of short calls, about 40 bytes of code for each member.
    #[inline(never)]
    fn add(&mut self, key: HostKey, attrs: PropAttrs, value: Value) -> &mut HostMember {
        let i = self.members.len();
        self.members.push(HostMember {
            key,
            attrs,
            value,
            is_static: self.is_static,
        });
        &mut self.members[i]
    }

    #[inline(never)]
    fn function(&mut self, key: HostKey, length: u32, f: HostFn) -> &mut HostMember {
        let method = Value::Method(FnDef::new("", length, f));
        self.add(key, PropAttrs::METHOD, method)
    }

    /// A method, {writable, configurable}.
    #[inline(always)]
    pub fn method(&mut self, key: impl Into<HostKey>, length: u32, f: HostFn) -> &mut HostMember {
        self.function(key.into(), length, f)
    }

    #[inline(never)]
    fn pair(&mut self, key: HostKey, get: Option<HostFn>, set: Option<HostFn>) -> &mut HostMember {
        let pair = Value::Accessor(
            get.map(|f| FnDef::new("get ", 0, f)),
            set.map(|f| FnDef::new("set ", 1, f)),
        );
        self.add(key, PropAttrs::CONFIGURABLE, pair)
    }

    /// An accessor with no setter, {configurable}.
    #[inline(always)]
    pub fn getter(&mut self, key: impl Into<HostKey>, get: HostFn) -> &mut HostMember {
        self.pair(key.into(), Some(get), None)
    }

    /// An accessor, {configurable}.
    #[inline(always)]
    pub fn accessor(
        &mut self,
        key: impl Into<HostKey>,
        get: HostFn,
        set: HostFn,
    ) -> &mut HostMember {
        self.pair(key.into(), Some(get), Some(set))
    }

    /// A string, {configurable} (`Symbol.toStringTag`).
    pub fn text(&mut self, key: impl Into<HostKey>, text: &'static str) -> &mut HostMember {
        self.add(key.into(), PropAttrs::CONFIGURABLE, Value::Text(text))
    }

    /// A number, with no attribute (the constants of a Web IDL interface).
    pub fn number(&mut self, key: impl Into<HostKey>, n: f64) -> &mut HostMember {
        self.add(key.into(), PropAttrs::NONE, Value::Number(n))
    }

    /// A boolean, with no attribute.
    pub fn boolean(&mut self, key: impl Into<HostKey>, b: bool) -> &mut HostMember {
        self.add(key.into(), PropAttrs::NONE, Value::Bool(b))
    }

    /// Item `i` of the record `data`, {writable, configurable}: a class of a module, an object.
    pub fn item(&mut self, key: impl Into<HostKey>, i: u32) -> &mut HostMember {
        self.add(key.into(), PropAttrs::METHOD, Value::Item(i))
    }

    /// The value of the member `of`, which stands before, {writable, configurable}: one function with
    /// two keys (`entries` and `Symbol.iterator`).
    pub fn same(&mut self, key: impl Into<HostKey>, of: &'static str) -> &mut HostMember {
        self.add(key.into(), PropAttrs::METHOD, Value::Same(of))
    }

    /// The place of the key `constructor` among the members; else it is the first one.
    pub fn constructor(&mut self) -> &mut HostMember {
        self.add(
            HostKey::Text("constructor"),
            PropAttrs::METHOD,
            Value::Class,
        )
    }
}

/// The FunctionInfos of the tables that an isolate used (`Runtime::host_tables`): the constructor, if
/// the table has one, then the functions of the members in order, a getter before its setter. Function
/// cells point into the slices, which are never freed while the isolate lives.
#[derive(Default)]
pub(crate) struct HostTables(RefCell<Vec<TableInfos>>);

struct TableInfos {
    table: HostTableFn,
    /// The first info is that of the constructor of a class.
    is_class: bool,
    file: Option<&'static str>,
    infos: Box<[FunctionInfo]>,
}

impl HostTables {
    /// The infos of `table`, whose members are `t`: made at the first use.
    fn infos(&self, table: HostTableFn, t: &HostTable) -> *const [FunctionInfo] {
        let mut all = self.0.borrow_mut();
        let same = |of: &TableInfos| core::ptr::fn_addr_eq(of.table, table);
        let i = all.iter().position(same).unwrap_or_else(|| {
            let mut infos = Vec::with_capacity(2 * t.members.len() + 1);
            if let Some(head) = &t.head {
                let mut fi = FunctionInfo::host(head.f, head.name, head.length, true);
                fi.flags |= fi_flags::BUILTIN;
                infos.push(fi);
            }
            for m in &t.members {
                match &m.value {
                    Value::Method(f) => infos.push(f.info(m.key)),
                    Value::Accessor(get, set) => {
                        infos.extend([get, set].into_iter().flatten().map(|f| f.info(m.key)));
                    }
                    _ => {}
                }
            }
            all.push(TableInfos {
                table,
                is_class: t.head.is_some_and(|h| h.is_class),
                file: t.file,
                infos: infos.into(),
            });
            all.len() - 1
        });
        &raw const *all[i].infos
    }

    /// Whether `fi` is that of the constructor of a class ([`HostTable::class`]).
    pub(crate) fn is_class(&self, fi: &FunctionInfo) -> bool {
        let is =
            |t: &TableInfos| t.is_class && t.infos.first().is_some_and(|c| core::ptr::eq(c, fi));
        self.0.borrow().iter().any(is)
    }

    /// The source text of the function of `fi` if it is the constructor of a class: code that tests the
    /// text for `class` takes it for one.
    pub(crate) fn text(&self, fi: &FunctionInfo) -> Option<String> {
        (self.is_class(fi)).then(|| format!("class {} {{ [native code] }}", fi.name.as_str()))
    }

    /// The file of the function of `fi` ([`HostTable::file`]), if a table made it.
    pub(crate) fn file(&self, fi: &FunctionInfo) -> Option<&'static str> {
        let has = |t: &&TableInfos| t.infos.as_ptr_range().contains(&core::ptr::from_ref(fi));
        self.0.borrow().iter().find(has)?.file
    }
}

/// The next FunctionInfo of a table: the members take them in the order of [`HostTables::infos`].
struct Infos {
    all: *const [FunctionInfo],
    next: usize,
}

impl Infos {
    fn take(&mut self) -> *const FunctionInfo {
        assert!(
            self.next < self.all.len(),
            "a table gives the same members each time"
        );
        self.next += 1;
        self.all.cast::<FunctionInfo>().wrapping_add(self.next - 1)
    }
}

impl<'s> Cx<'s> {
    /// The class of `table` (module docs): the constructor, whose `prototype` object has the members.
    /// `data` is the closure data of each function. With `parent`, a constructor: the class extends it
    /// (its `prototype` property must be an object). GC point.
    ///
    /// ```
    /// # use ep9_vm::{Args, Cx, HostTable, Isolate, IsolateConfig, JsResult, Local};
    /// fn make<'s>(
    ///     cx: &mut Cx<'s>,
    ///     _this: Local<'s>,
    ///     args: Args<'s>,
    ///     new_target: Local<'s>,
    /// ) -> JsResult<Local<'s>> {
    ///     let Some(target) = new_target.as_object() else {
    ///         return Err(cx.throw_type_error("Class constructor C cannot be invoked without 'new'"));
    ///     };
    ///     let proto = cx.get(target, "prototype")?;
    ///     let _name = cx.closure_data(args.callee());
    ///     Ok(cx.new_object_with_proto(proto).into())
    /// }
    /// fn two<'s>(
    ///     _cx: &mut Cx<'s>,
    ///     _this: Local<'s>,
    ///     _args: Args<'s>,
    ///     _nt: Local<'s>,
    /// ) -> JsResult<Local<'s>> {
    ///     Ok(Local::int32(2))
    /// }
    /// fn table(t: &mut HostTable) {
    ///     t.class("C", 0, make);
    ///     t.getter("size", two).enumerable();
    ///     t.on_class();
    ///     t.method("of", 1, two);
    /// }
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let c = cx.new_host_class(table, Local::undefined(), None)?;
    ///     let o = cx.construct(c, &[], c)?;
    ///     assert_eq!(cx.get(o, "size")?.as_int32(), Some(2));
    ///     assert!(cx.get(c, "of")?.is_callable());
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn new_host_class(
        &mut self,
        table: HostTableFn,
        data: impl Into<Local<'s>>,
        parent: Option<Local<'s, JsFunction>>,
    ) -> JsResult<Local<'s, JsFunction>> {
        let data = data.into();
        let mut t = HostTable::default();
        table(&mut t);
        let Some(head) = t.head else {
            return Err(self.throw_type_error("ep9_vm: this host table has no class"));
        };
        let above = match parent {
            None => self.intrinsic(IntrinsicId::ObjectPrototype),
            Some(parent) => match self.get(parent, "prototype")?.as_object() {
                Some(above) => above,
                None => return Err(self.throw_type_error("ep9_vm: a parent with no prototype")),
            },
        };
        let rt = self.rt();
        let mut infos = Infos {
            all: rt.host_tables.infos(table, &t),
            next: 0,
        };
        // GC points from here on: each object lives in a Rust local (CSS).
        let of_proto = t.members.iter().filter(|m| !m.is_static).count();
        let proto = object::new_object_with_capacity(rt, above.bits(), of_proto + 1);
        let class = object::new_function(rt, infos.take(), data.bits());
        let fixed = if head.is_class { 0 } else { attr::WRITABLE };
        props::own_add(rt, class, rt.atom(Atom::Prototype), proto, fixed);
        if !t.members.iter().any(|m| matches!(m.value, Value::Class)) {
            props::own_add(rt, proto, rt.atom(Atom::Constructor), class, attr::HIDDEN);
        }
        let class = Self::local(class);
        if let Some(parent) = parent {
            self.set_prototype_of(class, parent)?;
        }
        self.host_members(&t, &mut infos, proto, class.bits(), data)?;
        Ok(class)
    }

    /// Defines the members of `table`, which has no class, on `target`: an ordinary object that has none
    /// of the keys, as the exports of a module or a prototype object. `data` is the closure data of each
    /// function. GC point.
    pub fn define_host_members(
        &mut self,
        target: impl Into<Local<'s, JsObject>>,
        table: HostTableFn,
        data: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let mut t = HostTable::default();
        table(&mut t);
        let mut infos = Infos {
            all: self.rt().host_tables.infos(table, &t),
            next: 0,
        };
        self.host_members(&t, &mut infos, target.into().bits(), UNDEFINED, data.into())
    }

    /// `super(...args)` in the constructor `class` of a host class: `Construct` of its
    /// `[[GetPrototypeOf]]`, with the new.target of the call (sec-super-keyword). JS can run.
    pub fn construct_super(
        &mut self,
        class: impl Into<Local<'s, JsObject>>,
        args: &[Local<'s>],
        new_target: Local<'s>,
    ) -> JsResult<Local<'s, JsObject>> {
        let parent = self.get_prototype_of(class)?;
        if !self.is_constructor(parent) {
            let text = self.display(parent);
            return Err(
                self.throw_type_error(&format!("Super constructor {text} is not a constructor"))
            );
        }
        if !new_target.is_object() {
            return Err(self.throw_type_error("ep9_vm: super() with no new.target"));
        }
        // (`new_target` as a plain `Local`, as the other callers give it: one copy of `construct`)
        self.construct(parent, args, new_target)
    }

    /// `base[key] = v` of strict JS code (PutValue, sec-putvalue) for any value `base`, with the
    /// TypeError that names the object and the reason when it fails. A setter runs JS.
    pub fn put(
        &mut self,
        base: impl Into<Local<'s>>,
        key: impl IntoKey<'s>,
        v: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let (base, v) = (base.into().bits(), v.into().bits());
        let key = key.into_key(self).bits();
        property::set(self.cx, base, key, v, true)
    }

    /// The key bits of `k`; the record of its items is `data`. GC point.
    fn host_key(&mut self, k: HostKey, data: Local<'s>) -> JsResult<u64> {
        Ok(match k {
            HostKey::Text(text) => atoms::intern_str(self.rt(), text),
            HostKey::Symbol(w) => symbol::well_known(self.rt(), w.0),
            HostKey::For(text) => {
                let text = self.new_string(text)?;
                self.symbol_for(text)?.bits()
            }
            HostKey::Item(i) => self.host_item(data, i).bits(),
        })
    }

    /// Item `i` of the record `data`.
    fn host_item(&self, data: Local<'s>, i: u32) -> Local<'s> {
        let item = data
            .as_array()
            .and_then(|a: Local<'s, JsArray>| self.dense_element(a, u64::from(i)));
        item.expect("the data of a host table has the items that it names")
    }

    /// Defines the members `t`: the static ones on `class`, the others on `target`. GC point.
    fn host_members(
        &mut self,
        t: &HostTable,
        infos: &mut Infos,
        target: u64,
        class: u64,
        data: Local<'s>,
    ) -> JsResult<()> {
        for m in &t.members {
            let to = if m.is_static { class } else { target };
            let k = self.host_key(m.key, data)?;
            assert!(
                key::array_index_of(k).is_none() && props::own_get(to, k).is_none(),
                "a host table has each key once: {:?}",
                m.key
            );
            let rt = self.rt();
            // GC points: `to`, `k` and the new cells live in Rust locals (CSS).
            let v = match m.value {
                Value::Method(_) => object::new_function(rt, infos.take(), data.bits()),
                Value::Accessor(get, set) => {
                    let mut make = |f: Option<FnDef>| match f {
                        Some(_) => object::new_function(rt, infos.take(), data.bits()),
                        None => UNDEFINED,
                    };
                    let (get, set) = (make(get), make(set));
                    let pair = accessor::new_pair(rt, get, set);
                    let ec = m.attrs.bits() & (attr::ENUMERABLE | attr::CONFIGURABLE);
                    props::own_add(rt, to, k, pair, attr::ACCESSOR | ec);
                    continue;
                }
                Value::Text(text) => atoms::intern_str(rt, text),
                Value::Number(n) => crate::conv::num(n),
                Value::Bool(b) => Local::<super::JsValue>::boolean(b).bits(),
                Value::Item(i) => self.host_item(data, i).bits(),
                Value::Same(of) => {
                    let of = atoms::intern_str(rt, of);
                    let (v, attrs) = props::own_get(to, of).expect("the member stands before");
                    assert!(attrs & attr::ACCESSOR == 0, "the value of an accessor");
                    v
                }
                Value::Class => class,
            };
            props::own_add(rt, to, k, v, m.attrs.bits());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
