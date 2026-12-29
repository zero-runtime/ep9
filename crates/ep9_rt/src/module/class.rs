//! What each module object of `require` shares with node's class `Module`: the prototype, the keys, the
//! extensions and the parents. The class itself is `node/module/` (Rust `HostTable`), which a program
//! opens with `node:module` or with a read of a property that only the class has.
//!
//! ```text
//!  K.loader, a list made with the first module object:
//!    EXTENSIONS   Module._extensions = require.extensions; HANDLERS and NAMES: its 3 first functions and
//!                 their keys
//!    ATOMS        the names of the properties that each `require` reads or makes
//!    PROTO        Module.prototype. Before the class is open it has a lazy accessor for each property:
//!                 the first read or write opens the class, which puts the real properties there
//!    KEYS         the 5 symbols of a module object that node shows (kIsMainSymbol, …)
//!    PARENTS      a WeakMap: module ─► the module that asked for it first (`module.parent`)
//!    FOLDERS      the name of a folder ─► the list `module.paths` of a file in it, which no program sees
//!    LIKE         2 module objects that no program sees, one of `require` and one of `import`: the next one
//!                 is made from it
//!    MODULE_DATA  the `ModuleData` record of `node/module/`, then the `link` hook host function, then the
//!                 class `Module`, its first `_load`, `require`, `_resolveFilename` and their keys
//! ```
//!
//! A program that changes no step of `require` pays for these objects and for 2 questions at a
//! `require`: is the class open ([`Shared::module_class`]), are the extensions the first ones.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::path::Path;

use ep9_vm::{
    Args, Cx, DenseFind, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsSymbol,
    Local, ObjectClass, PropertyDescriptor,
};

use super::Format;
use crate::keep;
use crate::node::{self, shared};
use crate::state::Shared;

const EXTENSIONS: usize = 0;
/// The functions of `.js`, `.json` and `.node`.
const HANDLERS: usize = 1;
/// The names of the 3, as property keys.
const NAMES: usize = 4;
const ATOMS: usize = 7;
/// What each `require` reads at once: up to here.
const HEAD: usize = ATOMS + ATOM_NAMES.len();
const PROTO: usize = HEAD;
const KEYS: usize = PROTO + 1;
const PARENTS: usize = KEYS + SYMBOLS.len();
const FOLDERS: usize = PARENTS + 1;
const LIKE: usize = FOLDERS + 1;
const MODULE_DATA: usize = LIKE + 2;
const LINK_HOST: usize = MODULE_DATA + 1;
const MODULE_CTOR: usize = LINK_HOST + 1;
const FIRST_LOAD: usize = MODULE_CTOR + 1;
const FIRST_REQUIRE: usize = FIRST_LOAD + 1;
const FIRST_RESOLVE: usize = FIRST_REQUIRE + 1;
const FIRST_KEYS: usize = FIRST_RESOLVE + 1;
const LEN: usize = FIRST_KEYS + FIRST.len();

/// The keys of the functions in `Module._extensions`, in node's order.
const HANDLED: [&str; 3] = [".js", ".json", ".node"];

/// The names of [`Atom`], in its order.
const ATOM_NAMES: [&str; 10] = [
    "filename",
    "paths",
    "exports",
    "children",
    "loaded",
    "resolve",
    "main",
    "extensions",
    "cache",
    "mods",
];

/// A property name that this loader reads or makes for each module.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Atom {
    Filename,
    Paths,
    Exports,
    Children,
    Loaded,
    Resolve,
    Main,
    Extensions,
    Cache,
    /// `K.mods`, the built-in modules.
    Mods,
}

/// The symbols of a module object, in node's order.
const SYMBOLS: [&str; 5] = [
    "kIsMainSymbol",
    "kIsCachedByESMLoader",
    "kURL",
    "kFormat",
    "kIsExecuting",
];

/// A hook that `module/custom.rs` or `module/meta.rs` calls on the open class.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Hook {
    /// `import()` with hooks: runs them for the graph.
    Link,
    /// `import.meta.resolve(specifier)`, or `None` for the way in Rust.
    MetaResolve,
}

/// The keys that [`loads_as_first`] reads (strings, from the time the class is open).
const FIRST: [&str; 4] = ["_load", "_cache", "require", "_resolveFilename"];

/// `K.loader`: the list, and what each `require` reads of it.
pub(crate) struct Class<'s> {
    list: Local<'s, JsArray>,
    head: [Local<'s>; HEAD],
}

impl<'s> Class<'s> {
    /// The class of the list that [`Class::list`] gave.
    pub(crate) fn read(cx: &mut Cx<'s>, list: Local<'s, JsArray>) -> JsResult<Self> {
        let mut head = [Local::undefined(); HEAD];
        let read = cx.dense_items(list, 0, &mut head);
        for (i, item) in head.iter_mut().enumerate().skip(read) {
            *item = cx.get_index(list, i as u64)?;
        }
        Ok(Class { list, head })
    }

    pub(crate) fn list(&self) -> Local<'s, JsArray> {
        self.list
    }

    fn head(&self, i: usize) -> Local<'s> {
        self.head.get(i).copied().unwrap_or(Local::undefined())
    }

    fn at(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s>> {
        let mut item = [Local::undefined()];
        if cx.dense_items(self.list, i as u64, &mut item) == 1 {
            let [item] = item;
            return Ok(item);
        }
        cx.get_index(self.list, i as u64)
    }

    /// `Module._extensions`.
    pub(crate) fn extensions(&self) -> Local<'s> {
        self.head(EXTENSIONS)
    }

    pub(crate) fn atom(&self, cx: &mut Cx<'s>, atom: Atom) -> JsResult<Local<'s, JsKey>> {
        let i = atom as usize;
        match cx.as_key(self.head(ATOMS + i)) {
            Some(key) => Ok(key),
            // (The list of a program that wrote to `K`.)
            None => Ok(cx.key(ATOM_NAMES.get(i).copied().unwrap_or_default())),
        }
    }

    pub(crate) fn hook(&self, cx: &mut Cx<'s>, hook: Hook) -> JsResult<Local<'s>> {
        match hook {
            Hook::Link => self.at(cx, LINK_HOST),
            Hook::MetaResolve => Ok(Local::undefined()),
        }
    }

    pub(crate) fn proto(&self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.at(cx, PROTO)?.as_object() {
            Some(proto) => Ok(proto),
            None => Err(cx.throw_type_error("ep9_rt keep table: K.loader has no prototype")),
        }
    }

    pub(crate) fn parents(&self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        self.at(cx, PARENTS)
    }

    pub(crate) fn module_data(&self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        self.at(cx, MODULE_DATA)
    }
}

/// `K.loader`: made when the first module object is. With it comes the module object of an entry that ran
/// without one. (So each way to `K.cjs` and `K.mainModule` calls this first.)
pub(crate) fn of<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Class<'s>> {
    if let Some(list) = keep::loader(cx, k)? {
        return Class::read(cx, list);
    }
    let list = make(cx, k)?;
    let class = Class::read(cx, list)?;
    super::cjs::make_late_main(cx, k, &class)?;
    Ok(class)
}

fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsArray>> {
    let mut items = [Local::undefined(); LEN];
    let mut put = |i: usize, v: Local<'s>| {
        if let Some(item) = items.get_mut(i) {
            *item = v;
        }
    };
    let proto = cx.new_object();
    for (i, name) in LAZY.into_iter().enumerate() {
        // (All 6 have one FunctionInfo: the data says which one it is.)
        let which = Local::int32(i as i32);
        let get = cx.new_builtin_closure(lazy_get, "", 0, which);
        let set = cx.new_builtin_closure(lazy_set, "", 1, which);
        let desc = PropertyDescriptor {
            value: None,
            writable: None,
            get: Some(get.into()),
            set: Some(set.into()),
            enumerable: Some(i >= SHOWN),
            configurable: Some(true),
        };
        cx.define_property_or_throw(proto, name, desc)?;
    }
    put(PROTO, proto.into());
    let extensions = cx.new_object_with_proto(Local::null());
    let k_val: Local<'s> = k.into();
    cx.define_host_members(extensions, ext_handlers, k_val)?;
    for (i, name) in HANDLED.into_iter().enumerate() {
        let name = cx.key(name);
        let f = cx.get(extensions, name)?;
        put(HANDLERS + i, f);
        put(NAMES + i, name.into());
    }
    put(EXTENSIONS, extensions.into());
    for (i, name) in ATOM_NAMES.into_iter().enumerate() {
        put(ATOMS + i, cx.key(name).into());
    }
    put(FOLDERS, cx.new_object_with_proto(Local::null()).into());
    for (i, name) in SYMBOLS.into_iter().enumerate() {
        let name = cx.new_string(name)?;
        put(KEYS + i, cx.new_symbol(name)?.into());
    }
    let weak_map = cx.intrinsic(IntrinsicId::WeakMapPrototype);
    put(
        PARENTS,
        cx.new_collection(weak_map, ObjectClass::WeakMap).into(),
    );
    let list = cx.new_record(&items);
    keep::set_loader(cx, k, list)?;
    Ok(list)
}

// ---- module objects ----------------------------------------------------------------------------

/// How a module object came into being: its symbols differ.
pub(crate) enum Origin<'s> {
    /// `-e` code.
    Eval,
    /// The entry.
    Main,
    /// `require` in a module.
    Required(Local<'s>),
    /// `import`.
    Imported,
    /// `createRequire`, with the URL that the program gave.
    Created(Option<Local<'s>>),
}

/// How many keys a module object has: 7 names and the symbols.
const FIELDS: usize = 7 + SYMBOLS.len();

/// A new module object, and what its code gets.
#[derive(Clone, Copy)]
pub(crate) struct Made<'s> {
    pub(crate) module: Local<'s, JsObject>,
    /// `__filename` and `__dirname`.
    pub(crate) filename: Local<'s>,
    pub(crate) dirname: Local<'s>,
    /// The items of `module.paths`, in a list that no program sees.
    pub(crate) folders: Local<'s, JsArray>,
}

/// A new module object, with node's own keys in node's order: `{ id, path, exports: {}, filename, loaded:
/// false, children: [], paths }`, then the symbols. `id`: another one than the file name. `format`: that of
/// the file before it was read; `runs`: its code runs next, so node's `kIsExecuting` is true.
pub(crate) fn new_module<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    id: Option<&str>,
    filename: &str,
    origin: &Origin<'s>,
    format: Format,
    runs: bool,
) -> JsResult<Made<'s>> {
    let file: Local<'s> = cx.key(filename).into();
    let id = match id {
        Some(id) => cx.new_string(id)?.into(),
        None => file,
    };
    let (folder, folders) = class.folder(cx, filename)?;
    let dir = match origin {
        Origin::Eval => cx.new_string(".")?.into(),
        _ => folder.into(),
    };
    let paths = folders;
    let paths = copy_of(cx, paths)?;
    let format = match format {
        Format::Json => cx.new_string("json")?.into(),
        Format::Cjs => cx.new_string("commonjs")?.into(),
        Format::Esm => cx.new_string("module")?.into(),
        Format::Addon => cx.new_string("addon")?.into(),
        _ => Local::undefined(),
    };
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    // (In the order of SYMBOLS.)
    let url = Some(Local::undefined());
    let [main, cached, url, format] = match origin {
        Origin::Eval => [None; 4],
        Origin::Imported => [None, Some(yes), None, Some(format)],
        Origin::Main => [Some(yes), Some(no), url, Some(format)],
        Origin::Required(_) => [Some(no), Some(no), url, Some(format)],
        Origin::Created(url) => [None, None, *url, None],
    };
    let executing = match origin {
        Origin::Eval => Some(no),
        _ => runs.then_some(yes),
    };
    let values: [Option<Local<'s>>; FIELDS] = [
        Some(id),
        Some(dir),
        Some(cx.new_object().into()),
        Some(file),
        Some(no),
        Some(cx.new_array().into()),
        Some(paths.into()),
        main,
        cached,
        url,
        format,
        executing,
    ];
    let like = match origin {
        Origin::Main | Origin::Required(_) if runs => Some(LIKE),
        Origin::Imported if runs => Some(LIKE + 1),
        _ => None,
    };
    let m = class.object(cx, &values, like)?;
    let made = Made {
        module: m,
        filename: file,
        dirname: dir,
        folders,
    };
    let parent = match origin {
        Origin::Required(parent) => *parent,
        Origin::Main => Local::null(),
        Origin::Eval | Origin::Imported | Origin::Created(_) => return Ok(made),
    };
    let parents = class.at(cx, PARENTS)?;
    cx.collection_set(parents, ObjectClass::WeakMap, m, parent)?;
    if let Some(parent) = parent.as_object() {
        add_child(cx, class, parent, m, false)?;
    }
    Ok(made)
}

impl<'s> Class<'s> {
    /// The module object with the fields `values`, in the order of [`new_module`]; `None`: it has no such
    /// field. `like`: the place of an object with the same fields, of the second one on.
    fn object(
        &self,
        cx: &mut Cx<'s>,
        values: &[Option<Local<'s>>; FIELDS],
        like: Option<usize>,
    ) -> JsResult<Local<'s, JsObject>> {
        let mut own = [Local::undefined(); FIELDS];
        let mut n = 0;
        for (place, value) in own.iter_mut().zip(values.iter().flatten()) {
            *place = *value;
            n += 1;
        }
        let own = own.get(..n).unwrap_or(&[]);
        if let Some(like) = like
            && let Some(like) = self.at(cx, like)?.as_object()
            && let Some(module) = cx.new_object_from(like, own)
        {
            return Ok(module);
        }
        let names = [
            "id", "path", "exports", "filename", "loaded", "children", "paths",
        ];
        let mut fields = [(cx.key(""), Local::undefined()); FIELDS];
        let mut place = fields.iter_mut();
        for (i, value) in values.iter().enumerate() {
            let Some(value) = value else { continue };
            let key = match names.get(i) {
                Some(name) => cx.key(name),
                None => self.symbol(cx, i - names.len())?.into(),
            };
            if let Some(place) = place.next() {
                *place = (key, *value);
            }
        }
        let Some(proto) = self.at(cx, PROTO)?.as_object() else {
            return Err(cx.throw_type_error("ep9_rt keep table: K.loader has no prototype"));
        };
        let module = cx.new_template(proto, fields.get(..n).unwrap_or(&[]));
        let none = [Local::undefined(); FIELDS];
        if let Some(like) = like
            && let Some(first) = cx.new_object_from(module, none.get(..n).unwrap_or(&[]))
        {
            cx.set_index(self.list, like as u64, first, true)?;
        }
        Ok(module)
    }

    /// The folder of the file `filename` as a string, and the items of `module.paths` of a file in it, in a
    /// list that no program sees.
    fn folder(
        &self,
        cx: &mut Cx<'s>,
        filename: &str,
    ) -> JsResult<(Local<'s, JsKey>, Local<'s, JsArray>)> {
        let from = Path::new(filename).parent().and_then(Path::to_str);
        let from = from.unwrap_or(".");
        let key = cx.key(from);
        let Some(folders) = self.at(cx, FOLDERS)?.as_object() else {
            return Err(cx.throw_type_error("ep9_rt keep table: K.loader has no folders"));
        };
        if let Some(paths) = cx.get(folders, key)?.as_array() {
            return Ok((key, paths));
        }
        let paths = self.next_folder(cx, folders, from)?;
        cx.create_data_property_or_throw(folders, key, paths)?;
        Ok((key, paths))
    }

    /// The folders of a file in the folder `from`: with those of the folder above, if a file in that one asked.
    fn next_folder(
        &self,
        cx: &mut Cx<'s>,
        folders: Local<'s, JsObject>,
        from: &str,
    ) -> JsResult<Local<'s, JsArray>> {
        let above = Path::new(from).parent().and_then(Path::to_str);
        let above = match above {
            Some(above) => cx.get(folders, above)?.as_array(),
            None => None,
        };
        let mut items = [Local::undefined(); MOST_FOLDERS];
        let [first, rest @ ..] = &mut items;
        if searched(Path::new(from))
            && let Some(above) = above
            && let Some(length) = cx.array_length(above)
            && cx.dense_items(above, 0, rest) as u64 == length
        {
            let mut path = String::new();
            put_folder(&mut path, from);
            *first = cx.new_string(&path)?.into();
            return Ok(cx.new_record(items.get(..=length as usize).unwrap_or(&[])));
        }
        paths_of(cx, from)
    }

    pub(crate) fn symbol(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s, JsSymbol>> {
        match self.at(cx, KEYS + i)?.as_symbol() {
            Some(key) => Ok(key),
            None => Err(cx.throw_type_error("ep9_rt keep table: K.loader has no symbol")),
        }
    }

    /// `module[kIsExecuting] = runs`.
    pub(crate) fn set_executing(
        &self,
        cx: &mut Cx<'s>,
        module: Local<'s, JsObject>,
        runs: bool,
    ) -> JsResult<()> {
        let key = self.symbol(cx, 4)?;
        cx.set(module, key, Local::boolean(runs), true)?;
        Ok(())
    }
}

/// How many folders of `module.paths` go through a list on the stack.
pub(crate) const MOST_FOLDERS: usize = 32;

/// A new array with the items of `list`.
pub(crate) fn copy_of<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    let length = cx.array_length(list).unwrap_or(0);
    let mut items = [Local::undefined(); MOST_FOLDERS];
    let read = cx.dense_items(list, 0, &mut items);
    if read as u64 == length
        && let Some(items) = items.get(..read)
    {
        return cx.create_array_from_list(items);
    }
    let copy = cx.new_array();
    for i in 0..length {
        let item = cx.get_index(list, i)?;
        cx.create_data_property_index_or_throw(copy, i, item)?;
    }
    Ok(copy)
}

/// node's `updateChildren`: `module` goes to `parent.children`, with `scan` only if it is not there yet.
pub(crate) fn add_child<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    parent: Local<'s, JsObject>,
    module: Local<'s, JsObject>,
    scan: bool,
) -> JsResult<()> {
    let key = class.atom(cx, Atom::Children)?;
    let children = cx.get(parent, key)?;
    match children.as_array() {
        Some(list) => put_child(cx, list, module, scan),
        None => Ok(()),
    }
}

/// `module` goes to the list `children`, with `scan` only if it is not there yet.
pub(crate) fn put_child<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    module: Local<'s, JsObject>,
    scan: bool,
) -> JsResult<()> {
    let Some(length) = cx.array_length(list) else {
        return Ok(());
    };
    if scan && find_child(cx, list, module, length)?.is_some() {
        return Ok(());
    }
    cx.set_index(list, length, module, true)?;
    Ok(())
}

fn find_child<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    module: Local<'s, JsObject>,
    length: u64,
) -> JsResult<Option<u64>> {
    let mut from = 0;
    while from < length {
        from = match cx.dense_index_of(list, module, from, length)? {
            DenseFind::Found(i) => return Ok(Some(i)),
            DenseFind::Absent => return Ok(None),
            DenseFind::Stop(i) => {
                if cx.get_index(list, i)?.is_same_bits(&module) {
                    return Ok(Some(i));
                }
                i + 1
            }
        };
    }
    Ok(None)
}

/// Takes `module`, whose load failed, out of `parent.children` (node: a splice).
pub(crate) fn drop_child<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    parent: Local<'s, JsObject>,
    module: Local<'s, JsObject>,
) -> JsResult<()> {
    let key = class.atom(cx, Atom::Children)?;
    let Some(list) = cx.get(parent, key)?.as_array() else {
        return Ok(());
    };
    let Some(length) = cx.array_length(list) else {
        return Ok(());
    };
    let Some(at) = find_child(cx, list, module, length)? else {
        return Ok(());
    };
    for i in at + 1..length {
        let next = cx.get_index(list, i)?;
        cx.set_index(list, i - 1, next, true)?;
    }
    cx.set(list, "length", Local::number((length - 1) as f64), true)?;
    Ok(())
}

// ---- module.paths ------------------------------------------------------------------------------

/// Is `dir` a folder that gets a `node_modules` in the search?
fn searched(dir: &Path) -> bool {
    dir.file_name().is_none_or(|name| name != "node_modules")
}

/// The `node_modules` folders that a file in `from` (an absolute path) searches, nearest first (node's
/// `Module._nodeModulePaths`), each once in `item`.
fn each_folder<E>(from: &str, mut item: impl FnMut(&str) -> Result<(), E>) -> Result<(), E> {
    let mut text = String::with_capacity(from.len() + "/node_modules".len());
    for dir in Path::new(from).ancestors().filter(|dir| searched(dir)) {
        // (A part of a `&str`.)
        let Some(dir) = dir.to_str() else { continue };
        put_folder(&mut text, dir);
        item(&text)?;
    }
    Ok(())
}

/// `text` = the folder `node_modules` in `dir`.
fn put_folder(text: &mut String, dir: &str) {
    text.clear();
    text.push_str(dir);
    if !dir.ends_with(std::path::is_separator) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    text.push_str("node_modules");
}

/// The folders of [`each_folder`] as an array of strings.
pub(crate) fn paths_of<'s>(cx: &mut Cx<'s>, from: &str) -> JsResult<Local<'s, JsArray>> {
    let mut items = [Local::undefined(); MOST_FOLDERS];
    let mut n = 0;
    each_folder(from, |path| {
        let path = cx.new_string(path)?.into();
        // (A deeper folder: the loop below.)
        if let Some(item) = items.get_mut(n) {
            *item = path;
        }
        n += 1;
        Ok(())
    })?;
    if let Some(items) = items.get(..n) {
        return Ok(cx.new_record(items));
    }
    let list = cx.new_array();
    let mut i = 0;
    each_folder(from, |path| {
        let path = cx.new_string(path)?;
        i += 1;
        cx.create_data_property_index_or_throw(list, i - 1, path)
    })?;
    Ok(list)
}

// ---- the class ---------------------------------------------------------------------------------

/// Are the extensions no more the 3 functions of a new program? No JS runs.
pub(crate) fn extensions_changed<'s>(cx: &mut Cx<'s>, class: &Class<'s>) -> bool {
    let Some(extensions) = class.extensions().as_object() else {
        return true;
    };
    let mut own = [(cx.key(""), Local::undefined()); HANDLED.len()];
    if cx.own_data_fields(extensions, &mut own) != Some(own.len()) {
        return true;
    }
    own.iter().enumerate().any(|(i, (name, f))| {
        !name.is_same_bits(&class.head(NAMES + i)) || !f.is_same_bits(&class.head(HANDLERS + i))
    })
}

/// Opens the class (`node:module`), if it is not open.
pub(crate) fn open<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Class<'s>> {
    if !shared(cx)?.module_class.get() {
        node::get(cx, k, "node:module")?;
    }
    of(cx, k)
}

/// The class is open: `node/module/` registers its record, link host function, constructor and
/// first functions for fast-path checks.
#[allow(clippy::too_many_arguments)]
pub(crate) fn opened<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    module_data: Local<'s>,
    link_host: Local<'s>,
    module_ctor: Local<'s>,
    first_load: Local<'s>,
    first_require: Local<'s>,
    first_resolve: Local<'s>,
) -> JsResult<()> {
    let class = of(cx, k)?;
    for (slot, val) in [
        (MODULE_DATA, module_data),
        (LINK_HOST, link_host),
        (MODULE_CTOR, module_ctor),
        (FIRST_LOAD, first_load),
        (FIRST_REQUIRE, first_require),
        (FIRST_RESOLVE, first_resolve),
    ] {
        cx.set_index(class.list, slot as u64, val, true)?;
    }
    for (i, name) in FIRST.into_iter().enumerate() {
        let key = cx.key(name);
        cx.set_index(class.list, (FIRST_KEYS + i) as u64, key, true)?;
    }
    shared(cx)?.module_class.set(true);
    Ok(())
}

/// The call of `hook` of the open class with `args`: its answer, or `None` for the way in Rust.
pub(crate) fn ask<'s>(
    cx: &mut Cx<'s>,
    class: &Class<'s>,
    hook: Hook,
    args: &[Local<'s>],
) -> JsResult<Option<Local<'s>>> {
    match hook {
        Hook::MetaResolve => {
            if !shared(cx)?.module_hooks.get() {
                return Ok(None);
            }
            let referrer = args.first().copied().unwrap_or(Local::undefined());
            let spec = args.get(1).copied().unwrap_or(Local::undefined());
            node::module::meta_resolve(cx, class, referrer, spec)
        }
        Hook::Link => Ok(None),
    }
}

/// With the class open: are the steps that node takes for a specifier that `module` asked for before still the
/// first ones? For a file that is `module.require`, `Module._load` and `Module._cache`; `finds`: a built-in
/// module is in no table of node's, so its steps are also `Module._resolveFilename` and the hooks. `cache`: the
/// first `Module._cache`. No JS of the program runs for a program that changed none. `None`: a module object
/// that no program saw.
pub(crate) fn loads_as_first<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    class: &Class<'s>,
    (module, cache): (Option<Local<'s, JsObject>>, Local<'s>),
    finds: bool,
) -> JsResult<bool> {
    if finds && rt.module_hooks.get() {
        return Ok(false);
    }
    // The class, the first 3 functions, then the keys: one read of the list.
    let mut items = [Local::undefined(); 4 + FIRST.len()];
    let at = MODULE_CTOR as u64;
    let read = cx.dense_items(class.list, at, &mut items);
    let [of, first_load, first_require, first_resolve, keys @ ..] = items;
    let [load, table, require, resolve] = keys.map(|key| cx.as_key(key));
    let (Some(of), Some(load), Some(table), Some(require), Some(resolve), Some(proto)) = (
        of.as_object(),
        load,
        table,
        require,
        resolve,
        class.at(cx, PROTO)?.as_object(),
    ) else {
        return Ok(false);
    };
    // The own properties of the module, then its prototype, which has to be the first one.
    if let Some(module) = module
        && (cx.has_own_property(module, require)?
            || !cx.get_prototype_of(module)?.is_same_bits(&proto))
    {
        return Ok(false);
    }
    Ok(read == items.len()
        && cx.own_is(of, load, first_load)
        && cx.own_is(of, table, cache)
        && cx.own_is(proto, require, first_require)
        && (!finds || cx.own_is(of, resolve, first_resolve)))
}

/// Is a module object for the file `name` in the table where node looks before it loads a file? No JS of the
/// program runs: the table is an ordinary object, and a getter in it counts as an object.
pub(crate) fn is_cached(cx: &mut Cx<'_>, rt: &Shared, name: &str) -> JsResult<bool> {
    let k = keep::of_global(cx)?;
    // (It makes the module object of the entry if no one asked for that one.)
    let class = of(cx, k)?;
    let cache = keep::cjs_cache(cx, k)?;
    if is_open(rt) {
        // `Module._cache` of the program: what this loader knows is not from there.
        let mut module = [Local::undefined()];
        cx.dense_items(class.list, MODULE_CTOR as u64, &mut module);
        let [module] = module;
        let key = cx.key("_cache");
        if !module.as_object().is_some_and(|m| cx.own_is(m, key, cache)) {
            return Ok(false);
        }
    }
    let Some(cache) = cache.as_object() else {
        return Ok(false);
    };
    let own = cx.get_own_property(cache, name)?;
    Ok(own.is_some_and(|own| own.value.is_none_or(|v| v.as_object().is_some())))
}

/// Is the class open, with a program that can have changed it?
pub(crate) fn is_open(rt: &Shared) -> bool {
    rt.module_class.get()
}

// ---- the lazy properties of the prototype --------------------------------------------------------

/// The properties of node's `Module.prototype`, in its order.
const LAZY: [&str; 6] = [
    "constructor",
    "isPreloading",
    "parent",
    "load",
    "require",
    "_compile",
];

/// The index of the first name of [`LAZY`] that a `for`-`in` shows.
const SHOWN: usize = 3;

/// The item of `names` that the data of the host function says.
fn named<'s, T: Copy>(cx: &mut Cx<'s>, args: &Args<'s>, names: &[T]) -> JsResult<T> {
    let i = cx.closure_data(args.callee()).as_int32();
    match i.and_then(|i| names.get(usize::try_from(i).ok()?)) {
        Some(name) => Ok(*name),
        None => Err(cx.throw_type_error("ep9_rt: a function of the loader has no name")),
    }
}

/// Opens the class and reads the property of `this` again: the prototype has the real property now.
fn lazy_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = named(cx, &args, &LAZY)?;
    let k = keep::of_global(cx)?;
    open(cx, k)?;
    cx.get_v(this, name)
}

fn lazy_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = named(cx, &args, &LAZY)?;
    let k = keep::of_global(cx)?;
    open(cx, k)?;
    if let Some(this) = this.as_object() {
        // (`isPreloading` and `constructor` have no setter: a TypeError in node's strict code only.)
        cx.set(this, name, args.get(0), false)?;
    }
    Ok(Local::undefined())
}

fn ext_handlers(t: &mut HostTable) {
    t.file("node:internal/modules/cjs/loader");
    t.method(".js", 2, handle_js)
        .enumerable()
        .named("")
        .constructs();
    t.method(".json", 2, handle_json)
        .enumerable()
        .named("")
        .constructs();
    t.method(".node", 2, handle_addon)
        .enumerable()
        .named("")
        .constructs();
}

fn ext_open<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Class<'s>> {
    let k = match cx.closure_data(args.callee()).as_object() {
        Some(k) => k,
        None => keep::of_global(cx)?,
    };
    open(cx, k)
}

crate::node::buffer::check::old_kind! {
    handle_js => handle_js_steps;
    handle_json => handle_json_steps;
    handle_addon => handle_addon_steps;
}

fn handle_js_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let class = ext_open(cx, &args)?;
    node::module::load_js(cx, &class, args.get(0), args.get(1))
}

fn handle_json_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let class = ext_open(cx, &args)?;
    node::module::load_json(cx, &class, args.get(0), args.get(1))
}

fn handle_addon_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let class = ext_open(cx, &args)?;
    node::module::load_addon(cx, &class, args.get(0), args.get(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_of_a_file() {
        let paths = |from: &str| {
            let mut list = Vec::new();
            let r: Result<(), ()> = each_folder(from, |path| {
                list.push(path.to_string());
                Ok(())
            });
            assert_eq!(r, Ok(()));
            list
        };
        if cfg!(windows) {
            assert_eq!(
                paths(r"C:\a\node_modules\b"),
                [
                    r"C:\a\node_modules\b\node_modules",
                    r"C:\a\node_modules",
                    r"C:\node_modules"
                ]
            );
            assert_eq!(paths(r"C:\"), [r"C:\node_modules"]);
        } else {
            assert_eq!(
                paths("/a/node_modules/b"),
                [
                    "/a/node_modules/b/node_modules",
                    "/a/node_modules",
                    "/node_modules"
                ]
            );
            assert_eq!(paths("/"), ["/node_modules"]);
            assert_eq!(
                paths("/x/not_node_modules"),
                [
                    "/x/not_node_modules/node_modules",
                    "/x/node_modules",
                    "/node_modules"
                ]
            );
        }
    }
}
