//! `mock.module(specifier, options)`: an import or a require of a module gives other exports (node's `MockModuleContext`
//! in `lib/internal/test_runner/mock/mock.js`, and `mock/loader.js`). Only with `--experimental-test-module-mocks`.
//!
//! ```text
//!  import x ─► the hook `resolve`: url?node-test-mock=N ─► the hook `load`: a small source that reads the exports
//!  require(x) ─► `Module._load` of this file ─► the exports, or node's loader
//! ```

use std::collections::BTreeMap;
use std::fmt::Write as _;

use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local, ObjectClass, PropertyDescriptor};

use super::context::caller;
use super::mock::{Made, add_mock, no_class, own, with_own};
use super::tree::{arg_type, arg_value};
use super::{
    Data, Item, V, at, calls, caught, data, invoke, item, length, none, object, report, show,
    text_of, with,
};
use crate::node::errors::{self, Code, validate};

const PARAM: &str = "node-test-mock";
const BAD_EXPORTS: &str =
    "Cannot create mock because named exports cannot be applied to the provided default export.";
const CONTEXT: &str = "MockModuleContext";

/// What Rust knows of the mocks: by the URL of the module.
#[derive(Default)]
pub(super) struct Mocks {
    by_url: BTreeMap<String, Mock>,
    /// `options.namedExports` and `options.defaultExport` told that they are deprecated.
    told: [bool; 2],
}

#[derive(Clone, Default)]
struct Mock {
    cache: bool,
    names: Vec<String>,
    has_default: bool,
    version: u32,
    active: bool,
}

fn mocks<R: Default>(f: impl FnOnce(&mut Mocks) -> R) -> R {
    with(|s| f(&mut s.mocks.borrow_mut()))
}

/// The items of a context.
#[derive(Clone, Copy)]
#[repr(u8)]
enum M {
    BaseUrl,
    FullPath,
    CjsPath,
    /// What `Module._cache` had for the two paths; undefined: nothing.
    Cached,
    CjsCached,
    /// true: `restore` ran.
    Over,
    Count,
}

/// The items of what a require gets.
#[derive(Clone, Copy)]
#[repr(u8)]
enum C {
    Cache,
    Exports,
    Caller,
    Count,
}

fn table(t: &mut HostTable) {
    t.file("node:internal/test_runner/mock/mock");
    t.class(CONTEXT, 1, no_class);
    t.method("restore", 0, restore_fn);
}

// ---- the options ------------------------------------------------------------------------------------------

/// `normalizeModuleMockOptions(options)`: `cache` and the exports.
fn normalize<'s>(cx: &mut Cx<'s>, options: V<'s>) -> JsResult<(bool, Local<'s, JsObject>)> {
    let cache = calls::read(cx, options, "cache")?;
    if !cache.is_undefined() {
        validate::boolean(cx, cache, "options.cache".into())?;
    }
    let Some(o) = options.as_object() else {
        return Err(super::broken(cx));
    };
    let has_exports = cx.has_property(o, "exports")?;
    let has_named = cx.has_property(o, "namedExports")?;
    let has_default = cx.has_property(o, "defaultExport")?;
    for (i, has, name, instead) in [
        (0, has_named, "namedExports", "options.exports"),
        (1, has_default, "defaultExport", "options.exports.default"),
    ] {
        let told = mocks(|m| {
            m.told
                .get_mut(i)
                .is_some_and(|t| has && std::mem::replace(t, true))
        });
        if has && !told {
            let text =
                format!("mock.module(): options.{name} is deprecated. Use {instead} instead.");
            let (text, kind) = (
                calls::text(cx, &text)?,
                calls::text(cx, "DeprecationWarning")?,
            );
            let process = item(cx, Item::Process)?;
            invoke(cx, process, "emitWarning", &[text, kind])?;
        }
    }
    let exports = calls::read(cx, options, "exports")?;
    if has_exports {
        validate::object(cx, exports, "options.exports".into(), 0)?;
    }
    let named = calls::read(cx, options, "namedExports")?;
    if has_named {
        validate::object(cx, named, "options.namedExports".into(), 0)?;
    }
    if has_exports && (has_named || has_default) {
        let why = match (has_named, has_default) {
            (true, true) => "cannot be used with 'options.namedExports' or 'options.defaultExport'",
            (false, _) => "cannot be used with 'options.defaultExport'",
            _ => "cannot be used with 'options.namedExports'",
        };
        return Err(arg_value(cx, "options.exports", exports, why));
    }
    let all = object(cx, &[])?;
    for (has, from) in [(has_exports, exports), (has_named, named)] {
        if let Some(from) = from.as_object().filter(|_| has) {
            copy_own(cx, from, all)?;
        }
    }
    if let Some(own) = cx.get_own_property(o, "defaultExport")? {
        calls::define(cx, all, "default", own)?;
    }
    Ok((cache.as_bool() == Some(true), all))
}

/// `copyOwnProperties(from, to)`.
fn copy_own<'s>(
    cx: &mut Cx<'s>,
    from: Local<'s, JsObject>,
    to: Local<'s, JsObject>,
) -> JsResult<()> {
    let keys = cx.own_property_keys(from)?;
    for i in 0..length(cx, keys.into()) {
        let key = at(cx, keys.into(), i)?;
        let key = cx.to_property_key(key)?;
        if let Some(own) = cx.get_own_property(from, key)? {
            calls::define(cx, to, key, own)?;
        }
    }
    Ok(())
}

/// `ObjectKeys(exports)` with no `default`.
fn export_names<'s>(cx: &mut Cx<'s>, exports: Local<'s, JsObject>) -> JsResult<Vec<String>> {
    let keys = cx.own_property_keys(exports)?;
    let mut all = Vec::new();
    for i in 0..length(cx, keys.into()) {
        let key = at(cx, keys.into(), i)?;
        let Some(name) = text_of(cx, key)?.filter(|n| n != "default") else {
            continue;
        };
        let own = cx.get_own_property(exports, name.as_str())?;
        if own.is_some_and(|d| d.enumerable == Some(true)) {
            all.push(name);
        }
    }
    Ok(all)
}

// ---- mock.module ------------------------------------------------------------------------------------------

fn module_class<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    super::module(cx, "node:module")
}

/// `setupSharedModuleState()`.
fn set_up<'s>(cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
    let d = data(cx)?;
    if !d.item(cx, Item::MockExports).is_undefined() {
        return Ok(d);
    }
    let proto = cx.intrinsic(ep9_vm::IntrinsicId::MapPrototype);
    let shown = cx.new_collection(proto, ObjectClass::Map);
    let configs = cx.new_collection(Local::null(), ObjectClass::Map);
    d.put(cx, Item::MockConfigs, configs)?;
    let class = module_class(cx)?;
    let hooks = object(cx, &[])?;
    let resolve = calls::closure(cx, resolve_hook, "resolve", 3, none());
    let load = calls::closure(cx, load_hook, "load", 3, none());
    calls::add(cx, hooks, "load", load)?;
    calls::add(cx, hooks, "resolve", resolve)?;
    invoke(cx, class, "registerHooks", &[hooks.into()])?;
    let test = super::module(cx, "node:test")?;
    let mock = calls::read(cx, test, "mock")?;
    cx.put(mock, "_mockExports", shown)?;
    let old = calls::read(cx, class, "_load")?;
    let f = calls::closure(cx, load_cjs, "bound cjsMockModuleLoad", 3, old);
    cx.put(class, "_load", f)?;
    d.put(cx, Item::MockExports, shown)?;
    Ok(d)
}

/// `mock.module(specifier, options)`.
pub(super) fn module<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !with(|s| s.modules_told.replace(true)) {
        super::experimental_warning(cx, "Module mocking")?;
    }
    let given = args.get(0);
    let specifier = match text_of(cx, given)? {
        Some(text) => text,
        None => {
            // (node's `isURL`)
            let mut is_url = given.is_object() && !given.is_callable();
            for name in ["href", "protocol"] {
                is_url = is_url && {
                    let v = calls::read(cx, given, name)?;
                    cx.to_boolean(v)
                };
            }
            if !is_url {
                return Err(arg_type(cx, "specifier", &["string", "URL"], given));
            }
            show(cx, given)?
        }
    };
    let options = match args.get(1).is_undefined() {
        true => object(cx, &[])?.into(),
        false => args.get(1),
    };
    validate::object(cx, options, "options".into(), 0)?;
    own(cx, this, "MockTracker")?;
    let (cache, exports) = normalize(cx, options)?;
    let shared = set_up(cx)?;
    let wanted = specifier.strip_prefix("node:").unwrap_or(&specifier);
    let caller = caller(cx, &args)
        .map(|l| l.file.clone())
        .unwrap_or_default();
    let url = crate::module::meta::resolve_in(cx, &caller, wanted)?;
    let url = show(cx, url)?;
    let (base, mocked) = without_version(&url);
    let active = mocks(|m| m.by_url.get(&base).is_some_and(|m| m.active));
    let full = match base.starts_with("file://") {
        true => {
            let url = calls::text(cx, &base)?;
            let path = super::call_of(cx, "node:url", "fileURLToPath", &[url])?;
            check_file(cx, path, &caller)?;
            path
        }
        false => Local::null(),
    };
    if let Some(format) = [(".wasm", "wasm"), (".node", "addon")]
        .iter()
        .find_map(|(end, format)| url.ends_with(end).then_some(*format))
    {
        let format = calls::text(cx, format)?;
        let allowed = [
            "builtin",
            "commonjs-typescript",
            "commonjs",
            "json",
            "module-typescript",
            "module",
        ];
        let allowed = calls::texts(cx, &mut allowed.into_iter())?;
        validate::one_of(cx, format, "format".into(), allowed)?;
    }
    let cjs = resolve_cjs(cx, wanted, &caller, full)?;
    let config = Data::new::<{ C::Count as usize }>(cx);
    config.put(cx, C::Cache as u64, Local::boolean(cache))?;
    config.put(cx, C::Exports as u64, exports)?;
    let caller = calls::text(cx, &caller)?;
    config.put(cx, C::Caller as u64, caller)?;
    if mocked || active {
        let text = format!("Cannot mock '{wanted}'. The module is already mocked.");
        return Err(errors::throw_with(cx, Code::InvalidState, &[&text]));
    }
    let base_text = calls::text(cx, &base)?;
    let configs = shared.item(cx, Item::MockConfigs);
    for key in [base_text, full, cjs] {
        if key.is_string() {
            cx.collection_set(configs, ObjectClass::Map, key, config.value())?;
        }
    }
    let names = export_names(cx, exports)?;
    let has_default = cx.has_property(exports, "default")?;
    mocks(|m| {
        let mock = m.by_url.entry(base.clone()).or_default();
        *mock = Mock {
            cache,
            names,
            has_default,
            version: mock.version,
            active: true,
        };
    });
    let context = Data::new::<{ M::Count as usize }>(cx);
    for (place, v) in [
        (M::BaseUrl, base_text),
        (M::FullPath, full),
        (M::CjsPath, cjs),
    ] {
        context.put(cx, place as u64, v)?;
    }
    for (place, key) in [(M::Cached, full), (M::CjsCached, cjs)] {
        if key.is_string() {
            let old = take_cached(cx, key)?;
            context.put(cx, place as u64, old)?;
        }
    }
    let shown = shared.item(cx, Item::MockExports);
    let entry = object(cx, &[("moduleExports", exports.into())])?;
    cx.collection_set(shown, ObjectClass::Map, base_text, entry)?;
    let context: V<'s> = with_own(cx, Item::MockModule, table, context)?.into();
    add_mock(cx, this, context, Made::Module)?;
    Ok(context)
}

/// Takes `Module._cache[key]` out.
fn take_cached<'s>(cx: &mut Cx<'s>, key: V<'s>) -> JsResult<V<'s>> {
    let class = module_class(cx)?;
    let Some(cache) = calls::read(cx, class, "_cache")?.as_object() else {
        return Ok(none());
    };
    let key = cx.to_property_key(key)?;
    let old = cx.get(cache, key)?;
    cx.delete(cache, key)?;
    Ok(old)
}

/// node's `finalizeResolution`: the file of a mocked module must be there.
fn check_file<'s>(cx: &mut Cx<'s>, path: V<'s>, caller: &str) -> JsResult<()> {
    let path = show(cx, path)?;
    let caller = super::context::path_of(caller.to_owned());
    let found = std::fs::metadata(&path);
    let (text, code) = match found {
        Ok(found) if !found.is_dir() => return Ok(()),
        Ok(_) => (
            format!(
                "Directory import '{path}' is not supported resolving ES modules imported from {caller}"
            ),
            "ERR_UNSUPPORTED_DIR_IMPORT",
        ),
        Err(_) => (
            format!("Cannot find module '{path}' imported from {caller}"),
            "ERR_MODULE_NOT_FOUND",
        ),
    };
    Err(crate::node::throw_code(
        cx,
        ep9_vm::ErrorKind::Error,
        &text,
        code,
    ))
}

/// `resolveAsCJS(specifier, callerURL, esmFullPath)`.
fn resolve_cjs<'s>(cx: &mut Cx<'s>, specifier: &str, caller: &str, full: V<'s>) -> JsResult<V<'s>> {
    let class = module_class(cx)?;
    let name = calls::text(cx, specifier)?;
    let is_builtin = invoke(cx, class, "isBuiltin", &[name])?;
    let is_path = std::path::Path::new(caller).is_absolute();
    if is_builtin.as_bool() == Some(true) || specifier.starts_with("data:") || !is_path {
        return Ok(Local::null());
    }
    let parent = calls::text(cx, caller)?;
    let found = calls::construct(cx, class, &[parent, Local::null()]).and_then(|module| {
        let paths = invoke(cx, class, "_nodeModulePaths", &[parent])?;
        cx.put(module, "paths", paths)?;
        invoke(
            cx,
            class,
            "_resolveFilename",
            &[name, module, Local::boolean(false)],
        )
    });
    let Ok(found) = caught(cx, found)? else {
        return Ok(Local::null());
    };
    let Some(text) = text_of(cx, found)? else {
        return Ok(Local::null());
    };
    if Some(&text) == text_of(cx, full)?.as_ref() || !text.contains(['/', '\\']) {
        return Ok(Local::null());
    }
    Ok(found)
}

fn restore_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    restore(cx, this)?;
    Ok(none())
}

pub(super) fn restore<'s>(cx: &mut Cx<'s>, context: V<'s>) -> JsResult<()> {
    let own = own(cx, context, CONTEXT)?;
    if own.item(cx, M::Over as u64).as_bool() == Some(true) {
        return Ok(());
    }
    let class = module_class(cx)?;
    let configs = item(cx, Item::MockConfigs)?;
    for (place, cached) in [(M::FullPath, M::Cached), (M::CjsPath, M::CjsCached)] {
        let path = own.item(cx, place as u64);
        if !path.is_string() {
            continue;
        }
        take_cached(cx, path)?;
        let old = own.item(cx, cached as u64);
        if !old.is_undefined()
            && let Some(cache) = calls::read(cx, class, "_cache")?.as_object()
        {
            let key = cx.to_property_key(path)?;
            cx.set(cache, key, old, true)?;
        }
        cx.collection_delete(configs, ObjectClass::Map, path)?;
    }
    let base = own.item(cx, M::BaseUrl as u64);
    cx.collection_delete(configs, ObjectClass::Map, base)?;
    let base = show(cx, base)?;
    mocks(|m| {
        if let Some(mock) = m.by_url.get_mut(&base) {
            mock.active = false;
            mock.version += 1;
        }
    });
    own.put(cx, M::Over as u64, Local::boolean(true))
}

// ---- the hooks --------------------------------------------------------------------------------------------

/// A URL without the parameter of the mocks, and whether it had it.
fn without_version(url: &str) -> (String, bool) {
    let (rest, hash) = match url.split_once('#') {
        Some((rest, _)) => (rest, url.get(rest.len()..).unwrap_or_default()),
        None => (url, ""),
    };
    let Some((path, query)) = rest.split_once('?') else {
        return (url.to_owned(), false);
    };
    let is_ours = |p: &&str| p.split('=').next() == Some(PARAM);
    if !query.split('&').any(|p| is_ours(&p)) {
        return (url.to_owned(), false);
    }
    let others: Vec<&str> = query.split('&').filter(|p| !is_ours(p)).collect();
    let mark = if others.is_empty() { "" } else { "?" };
    (format!("{path}{mark}{}{hash}", others.join("&")), true)
}

fn with_version(url: &str, version: u32) -> String {
    let (rest, hash) = match url.split_once('#') {
        Some((rest, _)) => (rest, url.get(rest.len()..).unwrap_or_default()),
        None => (url, ""),
    };
    let mark = if rest.contains('?') { '&' } else { '?' };
    format!("{rest}{mark}{PARAM}={version}{hash}")
}

/// `resolve(specifier, context, nextResolve)`.
fn resolve_hook<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let found = calls::call(cx, args.get(2), none(), &[args.get(0), args.get(1)])?;
    let url = calls::read(cx, found, "url")?;
    let Some(url) = text_of(cx, url)? else {
        return Ok(found);
    };
    let version = mocks(|m| {
        let mock = m.by_url.get_mut(&url).filter(|m| m.active)?;
        let version = mock.version;
        // (a module that was loaded stays loaded: the next import needs a new URL)
        mock.version += u32::from(!mock.cache);
        Some(version)
    });
    let Some(version) = version else {
        return Ok(found);
    };
    let format = calls::read(cx, found, "format")?;
    let url = calls::text(cx, &with_version(&url, version))?;
    Ok(object(cx, &[("url", url), ("format", format)])?.into())
}

/// `load(url, context, nextLoad)`.
fn load_hook<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let url = show(cx, args.get(0))?;
    let (base, _) = without_version(&url);
    let original = calls::call(cx, args.get(2), none(), &[args.get(0), args.get(1)])?;
    let Some(mock) = mocks(|m| m.by_url.get(&base).filter(|m| m.active).cloned()) else {
        return Ok(original);
    };
    let given = calls::read(cx, original, "format")?;
    let format = match text_of(cx, given)?.as_deref() {
        // (the hooks cannot replace a built-in module, so it is one of CommonJS)
        Some("builtin" | "commonjs-sync" | "require-commonjs") => calls::text(cx, "commonjs")?,
        Some("json") => calls::text(cx, "module")?,
        _ => given,
    };
    let is_esm = matches!(
        text_of(cx, format)?.as_deref(),
        Some("module" | "module-typescript")
    );
    let source = source_of(cx, &base, &mock, is_esm)?;
    let source = calls::text(cx, &source)?;
    let yes = Local::boolean(true);
    Ok(object(
        cx,
        &[
            ("format", format),
            ("shortCircuit", yes),
            ("source", source),
        ],
    )?
    .into())
}

fn quoted(cx: &mut Cx<'_>, text: &str) -> JsResult<String> {
    let text = calls::text(cx, text)?;
    let text = report::json(cx, "stringify", &[text])?;
    show(cx, text)
}

/// `createSourceFromMock(mock, format)`.
fn source_of(cx: &mut Cx<'_>, url: &str, mock: &Mock, is_esm: bool) -> JsResult<String> {
    let head = match is_esm {
        true => "import $__test from 'node:test';",
        false => "const $__test = require('node:test');",
    };
    let message = quoted(cx, &format!("mock exports not found for \"{url}\""))?;
    let url = quoted(cx, url)?;
    let mut text = format!(
        "{head}\nif (!$__test.mock._mockExports.has({url})) {{\n  throw new Error({message});\n}}\n\n\
         const $__exports = $__test.mock._mockExports.get({url});\n"
    );
    if mock.has_default {
        text.push_str(match is_esm {
            true => "export default $__exports.moduleExports.default;",
            false => "module.exports = $__exports.moduleExports.default;",
        });
    }
    text.push('\n');
    if !is_esm && !mock.names.is_empty() {
        let bad = quoted(cx, BAD_EXPORTS)?;
        let _ = write!(
            text,
            "\nif (module.exports === null || typeof module.exports !== 'object') {{\n  \
             throw new Error('{bad}');\n}}\n"
        );
    }
    for name in &mock.names {
        let key = quoted(cx, name)?;
        let _ = match is_esm {
            true => writeln!(text, "export let {name} = $__exports.moduleExports[{key}];"),
            false => writeln!(
                text,
                "module.exports[{key}] = $__exports.moduleExports[{key}];"
            ),
        };
    }
    text.push('\n');
    Ok(text)
}

/// `cjsMockModuleLoad(request, parent, isMain)`; the closure data is the `Module._load` of before.
fn load_cjs<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let old = cx.closure_data(args.callee());
    let class = module_class(cx)?;
    let mut request = args.get(0);
    if let Some(text) = text_of(cx, request)? {
        let (base, had) = without_version(&text);
        if had {
            request = calls::text(cx, &base)?;
        }
    }
    let given = [request, args.get(1), args.get(2)];
    let is_builtin = invoke(cx, class, "isBuiltin", &[request])?;
    let resolved = if is_builtin.as_bool() == Some(true) {
        let name = show(cx, request)?;
        match name.starts_with("node:") {
            true => request,
            false => calls::text(cx, &format!("node:{name}"))?,
        }
    } else {
        invoke(cx, class, "_resolveFilename", &given)?
    };
    let configs = item(cx, Item::MockConfigs)?;
    let found = cx.collection_get(configs, ObjectClass::Map, resolved)?;
    let Some(config) = found.and_then(Data::from) else {
        return calls::call(cx, old, class, &given);
    };
    let Some(cached) = calls::read(cx, class, "_cache")?.as_object() else {
        return Err(super::broken(cx));
    };
    let key = cx.to_property_key(resolved)?;
    let caches = config.item(cx, C::Cache as u64).as_bool() == Some(true);
    if caches {
        let made = cx.get(cached, key)?;
        if cx.to_boolean(made) {
            return calls::read(cx, made, "exports");
        }
    }
    let exports = config.object(cx, C::Exports as u64)?;
    let made = match cx.has_property(exports, "default")? {
        true => cx.get(exports, "default")?,
        false => cx.new_object().into(),
    };
    let names = export_names(cx, exports)?;
    // (`typeof`: a function is no object)
    let target = made.as_object().filter(|_| !made.is_callable());
    if target.is_none() && !names.is_empty() {
        return Err(calls::error(cx, BAD_EXPORTS));
    }
    if let Some(target) = target {
        for name in &names {
            let own = cx.get_own_property(exports, name.as_str())?;
            let own = own.unwrap_or(PropertyDescriptor::default());
            calls::define(cx, target, name.as_str(), own)?;
        }
    }
    if caches {
        let caller = config.item(cx, C::Caller as u64);
        let entry = calls::construct(cx, class, &[resolved, caller])?;
        cx.put(entry, "exports", made)?;
        cx.put(entry, "filename", resolved)?;
        cx.put(entry, "loaded", Local::boolean(true))?;
        let path = calls::read(cx, entry, "path")?;
        let paths = invoke(cx, class, "_nodeModulePaths", &[path])?;
        cx.put(entry, "paths", paths)?;
        cx.set(cached, key, entry, true)?;
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_goes_on_a_url_and_off_again() {
        for (url, with) in [
            ("file:///a.js", "file:///a.js?node-test-mock=2"),
            ("file:///a.js?x=1#h", "file:///a.js?x=1&node-test-mock=2#h"),
            ("node:fs", "node:fs?node-test-mock=2"),
        ] {
            assert_eq!(with_version(url, 2), with);
            assert_eq!(without_version(with), (url.to_owned(), true));
            assert_eq!(without_version(url), (url.to_owned(), false));
        }
    }
}
