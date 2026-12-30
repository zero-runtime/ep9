//! The small ES modules that the loader writes itself (design 7.4), and the export names of a
//! CommonJS file.
//!
//! ```text
//!  import of a CommonJS file      the names of its text (names.rs) and of the files that it gives on
//!                                 (`module.exports = require("./x")`), found before any code runs
//!       ─► var v = k.names("<id>.<list>")  the file runs here, once; then one value for each name
//!          export { default, "module.exports", <each name> }
//!          One text is compiled for some numbers of names ([`Template`]); a file gets a copy of the
//!          next larger one with its own strings, which takes a tenth of a compile. A place with no
//!          name exports undefined as a second `default`; the first one counts.
//!  import of a built-in module    export default and a const for each of its names. If a module takes
//!                                 the default export only (`import process from "process"`), it gets a
//!                                 second module with nothing else: no other property is read, so what
//!                                 is made at its first read (process.stdout) is not made
//!  require() of an ES module      with a default export and no __esModule: its exports and
//!                                 `__esModule = true`, so that the output of a compiler takes the
//!                                 default from it
//! ```
//!
//! The values are copies, taken when the module runs, as in node: a later `exports.a = 2` does not
//! change an imported `a`. The bindings are `var`: in a cycle they are undefined, not dead.
//!
//! In node the names of a file belong to its module object. So they live here as long as that object is in
//! `require.cache` ([`Loader::settle`]): a program can change a file, delete it there and import it again
//! under a URL with another query.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ep9_bytecode::{ImportEntry, ImportName, StringId, UnitString, VerifiedUnit};

use super::builtin::{self, Builtin};
use super::{Format, Kind, Loader, ModuleId, names};

/// What the loader found in a file before its turn to run came: no second read, no second compile.
pub(crate) enum Kept {
    /// The text of a CommonJS file.
    Text(String),
    /// The compiled wrapper of a CommonJS file.
    CommonJs(Box<VerifiedUnit>),
    /// The unit of a file that `require` found to be an ES module.
    Module(Box<VerifiedUnit>),
}

/// Names in the order in which they came, each once: node reads the values in this order, and a
/// getter can run code.
#[derive(Clone, Default)]
pub(crate) struct NameSet {
    list: Vec<Rc<str>>,
    seen: HashSet<Rc<str>>,
}

impl NameSet {
    fn add(&mut self, name: Rc<str>) {
        if self.seen.insert(Rc::clone(&name)) {
            self.list.push(name);
        }
    }
}

/// Where the names of a file are.
#[derive(Clone, Copy)]
struct Known {
    /// The place in [`Facades::lists`].
    list: usize,
    /// The walk over a module graph that found them ([`Loader::walk`]).
    walk: u32,
}

/// Is the file with this name in `require.cache`? No JS runs for the answer.
pub(crate) type Cached<'a> = &'a mut dyn FnMut(&str) -> bool;

/// The state of the CommonJS files that `import` names.
#[derive(Default)]
pub(crate) struct Facades {
    names: HashMap<ModuleId, Known>,
    /// The lists of names. The module that stands for a file says which one it was made from: it keeps that
    /// one if the file gets another list before the module runs.
    lists: Vec<NameSet>,
    kept: HashMap<ModuleId, Kept>,
    /// (a module, a specifier in it): the next resolution, that of its static import, gives the module with
    /// only the default export ([`defaults_only`]). One of `import()` comes later, when the module runs.
    pub(crate) short: HashSet<(String, String)>,
    /// The template for each number of places.
    templates: HashMap<usize, Template>,
}

impl Facades {
    pub(crate) fn keep(&mut self, id: ModuleId, kept: Kept) {
        self.kept.insert(id, kept);
    }

    /// Does the text of the CommonJS file `id` wait for its turn?
    pub(crate) fn waits(&self, id: ModuleId) -> bool {
        matches!(self.kept.get(&id), Some(Kept::CommonJs(_) | Kept::Text(_)))
    }

    pub(crate) fn take(&mut self, id: ModuleId) -> Option<Kept> {
        self.kept.remove(&id)
    }

    /// `names` are the names of the file `id`, found in the walk `walk`.
    pub(crate) fn set_names(&mut self, id: ModuleId, names: Vec<String>, walk: u32) {
        let mut own = NameSet::default();
        for name in names {
            own.add(name.into());
        }
        let list = self.lists.len();
        self.lists.push(own);
        self.names.insert(id, Known { list, walk });
    }

    /// The list of the names of the file `id`.
    fn list_of(&self, id: ModuleId) -> Option<usize> {
        self.names.get(&id).map(|known| known.list)
    }
}

impl Loader {
    /// Drops what the loader knows of the CommonJS file `id` if it is out of date: its export names, a text
    /// that waits for its turn, and the format that its text decided. In node they belong to the module
    /// object in `require.cache`. A file that did not run has no object here: what this walk over the graph
    /// found counts, what an earlier one found does not.
    pub(crate) fn settle(&mut self, id: ModuleId, cached: Cached<'_>) {
        let known = self.facades.names.get(&id).map(|known| known.walk);
        let ran = self.ran.contains(&id);
        let Some(node) = self.graph.node(id) else {
            return;
        };
        if known.is_none() && !ran && !node.detected {
            return;
        }
        let now = !ran && known == Some(self.walk);
        if !now && !cached(&node.name) {
            self.forget(id);
        }
    }

    /// The CommonJS file `id` is not in `require.cache`: the next load reads it again.
    pub(crate) fn forget(&mut self, id: ModuleId) {
        self.facades.names.remove(&id);
        self.facades.kept.remove(&id);
        self.ran.remove(&id);
        self.graph.undetect(id);
    }

    /// Finds the export names of the CommonJS file `id` with the text `source` (a TypeScript file: the
    /// text without the types): its own, then those of each file that it gives on, in the order of the
    /// text (node's `cjsPreparseModuleExports`; that one too reads a TypeScript file here as it is). Each
    /// file is read once; a file of a cycle has the names found so far. A file that is not there gives
    /// none, and no error: the code of the program can catch the one of `require`.
    pub(crate) fn find_names(&mut self, id: ModuleId, source: &str, cached: Cached<'_>) {
        if self.facades.names.contains_key(&id) {
            return;
        }
        let mut open = vec![(id, self.scan(id, source).into_iter())];
        while let Some((at, rest)) = open.last_mut() {
            let at = *at;
            let done = match rest.next() {
                None => {
                    open.pop();
                    match open.last() {
                        Some(&(to, _)) => (at, to),
                        None => return,
                    }
                }
                Some(specifier) => {
                    let Some(next) = self.gives_on(at, &specifier) else {
                        continue;
                    };
                    self.settle(next, cached);
                    if !self.facades.names.contains_key(&next) {
                        let path = self.graph.node(next).and_then(|n| n.path.as_deref());
                        let text = path.and_then(|p| std::fs::read(p).ok());
                        let text = text.map(|b| String::from_utf8_lossy(&b).into_owned());
                        let more = self.scan(next, text.as_deref().unwrap_or(""));
                        open.push((next, more.into_iter()));
                        continue;
                    }
                    (next, at)
                }
            };
            let (from, to) = done;
            if from != to
                && let (Some(from), Some(to)) =
                    (self.facades.list_of(from), self.facades.list_of(to))
                && let Some(names) = self.facades.lists.get(from).map(|n| n.list.clone())
                && let Some(to) = self.facades.lists.get_mut(to)
            {
                for name in names {
                    to.add(name);
                }
            }
        }
    }

    /// Scans `source`, notes the own names of `id` and gives the specifiers of the files that it
    /// gives on.
    fn scan(&mut self, id: ModuleId, source: &str) -> Vec<String> {
        let found = names::scan(source);
        self.facades.set_names(id, found.exports, self.walk);
        found.reexports
    }

    /// The file of `require(specifier)` in `from`, if its text can have names.
    fn gives_on(&mut self, from: ModuleId, specifier: &str) -> Option<ModuleId> {
        let (to, _) = self.resolve_from(from, specifier, Kind::Require).ok()?;
        let format = self.graph.node(to)?.format;
        (!matches!(format, Format::Builtin | Format::Json)).then_some(to)
    }
}

// ---- the module of a CommonJS file --------------------------------------------------------------

/// The start of the modules that need the functions of the loader. Only the main context has them.
const HOST: &str = "const k = globalThis[Symbol.for(\"ep9.rt\")]; \
     if (!k) throw new TypeError(\"import() of a CommonJS or built-in module from a node:vm context is \
     not supported yet\"); ";

/// The unit of [`Template::text`], and the places of the strings in it that each file has its own of.
pub(crate) struct Template {
    unit: VerifiedUnit,
    id: StringId,
    names: Vec<StringId>,
}

/// The string that stands for name `i`, or for the id. No other string of the text has U+0001 in it.
fn mark(i: Option<usize>) -> String {
    match i {
        Some(i) => format!("\u{1}{i}"),
        None => "\u{1}id".to_string(),
    }
}

impl Template {
    /// The source of the ES module that stands for a CommonJS file with up to `names` names.
    pub(crate) fn text(names: usize) -> String {
        let mut values = format!("{HOST}var v = k.names(\"{}\"), d = v[0]", mark(None));
        let mut exports = "export { d as default, d as \"module.exports\"".to_string();
        for i in 0..names {
            values.push_str(&format!(", e{i} = v[{}]", i + 1));
            exports.push_str(&format!(", e{i} as \"{}\"", mark(Some(i))));
        }
        format!("{values};\n{exports} }};")
    }

    /// `unit`: the compiled [`Template::text`] of `names`. `None`: a string is not there.
    pub(crate) fn new(names: usize, unit: VerifiedUnit) -> Option<Template> {
        let marks: HashMap<&UnitString, usize> = unit
            .strings
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty() && s.code_unit(0) == 1)
            .map(|(at, s)| (s, at))
            .collect();
        let place = |i: Option<usize>| {
            let at = *marks.get(&UnitString::new(&mark(i)))?;
            u32::try_from(at).ok().map(StringId)
        };
        Some(Template {
            id: place(None)?,
            names: (0..names).map(|i| place(Some(i))).collect::<Option<_>>()?,
            unit,
        })
    }
}

impl Facades {
    /// The size of the template for the list `list` of names: their number, or the next one of 4
    /// steps between two powers of 2. So files with all numbers of names need few templates, and less
    /// than a quarter of the places is empty.
    pub(crate) fn places(&self, list: usize) -> usize {
        let names = self.exported(list).count();
        names.next_multiple_of((names.next_power_of_two() / 8).max(1))
    }

    /// The names in the list `list` that the module of the file exports; node leaves the values of the two
    /// others to the default export.
    pub(crate) fn exported(&self, list: usize) -> impl Iterator<Item = Rc<str>> {
        let names = self.lists.get(list).into_iter().flat_map(|n| n.list.iter());
        names
            .filter(|name| !matches!(&***name, "default" | "module.exports"))
            .cloned()
    }

    /// The file and the list of names that the text of [`Facades::unit`] says.
    pub(crate) fn said(text: &str) -> Option<(ModuleId, usize)> {
        let (id, list) = text.split_once('.')?;
        Some((ModuleId::from_raw(id.parse().ok()?), list.parse().ok()?))
    }

    pub(crate) fn learn(&mut self, names: usize, template: Template) {
        self.templates.insert(names, template);
    }

    /// The number of places that the module of the CommonJS file `id` needs.
    pub(crate) fn needs(&self, id: ModuleId) -> usize {
        self.list_of(id).map_or(0, |list| self.places(list))
    }

    /// The unit of the module that stands for the CommonJS file `id` under `import`; `None`: there is no
    /// template of its size yet.
    pub(crate) fn unit(&self, id: ModuleId) -> Option<VerifiedUnit> {
        let list = self.list_of(id)?;
        let template = self.templates.get(&self.places(list))?;
        let mut unit = template.unit.clone().into_inner();
        *unit.strings.get_mut(template.id.index())? =
            UnitString::new(&format!("{}.{list}", id.raw()));
        let mut exported = self.exported(list);
        for at in &template.names {
            let name = exported.next();
            *unit.strings.get_mut(at.index())? =
                UnitString::new(name.as_deref().unwrap_or("default"));
        }
        ep9_bytecode::verify(unit).ok()
    }
}

/// The source of the ES module that stands for the built-in module `id` under `import`: the default
/// export is the module's exports (`K.req` makes them at first use), and each of `names` is a named
/// export, a copy of the property at the first import (HH-3 makes the bindings live).
pub(crate) fn builtin(id: ModuleId, names: &[&str]) -> String {
    let mut s = format!("{HOST}const m = k.req({});\nexport default m;\n", id.raw());
    if !names.is_empty() {
        let list = names
            .iter()
            .map(|n| format!("{n} = m.{n}"))
            .collect::<Vec<String>>()
            .join(", ");
        s.push_str(&format!("export const {list};\n"));
    }
    s
}

// ---- a built-in module of which only the default export is taken -------------------------------

/// Behind the name of a built-in module: the name of its module with only the default export. No
/// specifier resolves to such a name.
const DEFAULT_ONLY: &str = "?default";

/// The name of the module with only the default export of the built-in module `name`.
pub(crate) fn default_only(name: &str) -> String {
    format!("{name}{DEFAULT_ONLY}")
}

/// The built-in module of which `name` has only the default export, if [`default_only`] made `name`.
pub(crate) fn whole(name: &str) -> Option<&str> {
    name.strip_suffix(DEFAULT_ONLY)
        .filter(|n| n.starts_with("node:"))
}

/// The specifiers of the built-in modules of which the module `unit` takes only the default export, by
/// static imports with no attribute.
pub(crate) fn defaults_only(unit: &VerifiedUnit) -> Vec<String> {
    let Some(m) = &unit.module_records else {
        return Vec::new();
    };
    let text = |id: StringId| match unit.strings.get(id.index()) {
        // (the names of all built-in modules are ASCII)
        Some(UnitString::Latin1(s)) => std::str::from_utf8(s).ok(),
        _ => None,
    };
    let mut found = Vec::new();
    for (i, request) in (0u32..).zip(&m.requested_modules) {
        let mut taken = m.import_entries.iter().filter(|e| e.module_request == i);
        let only = |e: &ImportEntry| match e.import_name {
            ImportName::Name(name) => text(name) == Some("default"),
            ImportName::Namespace => false,
        };
        if request.attributes.is_empty()
            && taken.clone().next().is_some()
            && taken.all(only)
            && !m.star_export_entries.contains(&i)
            && !m
                .indirect_export_entries
                .iter()
                .any(|e| e.module_request == i)
            && let Some(specifier) = text(request.specifier)
            && let Builtin::Known(_) = builtin::lookup(specifier)
        {
            found.push(specifier.to_string());
        }
    }
    found
}

/// Whether `source` is the text of a module that stands for a CommonJS file or a built-in module: it has no
/// line in a stack trace.
pub(crate) fn stands_for_another(_name: &str, source: &str) -> bool {
    source.starts_with(HOST)
}

// ---- require() of an ES module -----------------------------------------------------------------

/// In front of the name of an ES module: the name of the module that stands for it under `require`.
/// No specifier resolves to such a name.
const REQUIRED: &str = "[ep9rt require] ";

/// The specifier of the ES module in [`REQUIRED_SOURCE`].
pub(crate) const ORIGINAL: &str = "original";

/// node's text of that module.
pub(crate) const REQUIRED_SOURCE: &str = "export * from 'original';\n\
     export { default } from 'original';\n\
     export const __esModule = true;";

/// The name of the module that stands for the ES module `name` under `require`.
pub(crate) fn required(name: &str) -> String {
    format!("{REQUIRED}{name}")
}

/// The ES module that the module `name` stands for, if [`required`] made `name`.
pub(crate) fn original(name: &str) -> Option<&str> {
    name.strip_prefix(REQUIRED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_of_a_commonjs_file() {
        assert_eq!(
            Template::text(2),
            format!(
                "{HOST}var v = k.names(\"\u{1}id\"), d = v[0], e0 = v[1], e1 = v[2];\n\
                 export {{ d as default, d as \"module.exports\", e0 as \"\u{1}0\", \
                 e1 as \"\u{1}1\" }};"
            )
        );
        let id = ModuleId::from_raw(7);
        let mut facades = Facades::default();
        // Names that are also strings of the text, and names that are no identifiers.
        let list = [
            "names",
            "default",
            "names",
            "id",
            "x\"\\\n\u{2028}\u{e9}",
            "module.exports",
            "7",
            "",
        ];
        facades.set_names(id, vec!["an old name".to_string()], 0);
        facades.set_names(id, list.map(str::to_string).to_vec(), 0);
        assert_eq!((facades.needs(id), facades.places(0)), (5, 1));
        assert!(facades.unit(id).is_none(), "no template yet");
        learn(&mut facades, 5);
        let unit = facades.unit(id).expect("a unit");
        let exports = exports_of(&unit);
        for name in ["default", "module.exports", "names", "id", list[4], "7", ""] {
            assert!(exports.contains(&UnitString::new(name)), "{name:?}");
        }
        assert_eq!(exports.len(), 7);
        let marks = [None, Some(0), Some(4)].map(|i| UnitString::new(&mark(i)));
        assert!(unit.strings.iter().all(|s| !marks.contains(s)));
        assert!(unit.strings.contains(&UnitString::new("7.1")));
        assert_eq!(Facades::said("7.1"), Some((id, 1)));
    }

    fn learn(facades: &mut Facades, places: usize) {
        let text = Template::text(places);
        let unit = super::super::compile_module(&text, crate::load::Compile::Host);
        let template = Template::new(places, unit.expect("compiles"));
        facades.learn(places, template.expect("its strings"));
    }

    /// The names of the exports in the order of their cells.
    fn exports_of(unit: &VerifiedUnit) -> Vec<UnitString> {
        let records = unit.module_records.as_ref().expect("a module");
        let mut exports: Vec<_> = records.local_export_entries.iter().collect();
        exports.sort_by_key(|e| e.cell);
        let name = |e: &&_| -> UnitString {
            let e: &ep9_bytecode::LocalExportEntry = e;
            unit.string(e.export_name).clone()
        };
        exports.iter().map(name).collect()
    }

    /// Files with every number of names take few templates, and an empty place is a second `default`.
    #[test]
    fn a_template_serves_the_numbers_below_it() {
        let mut facades = Facades::default();
        let mut sizes = Vec::new();
        for n in 0..=2000 {
            let id = ModuleId::from_raw(n);
            facades.set_names(id, (0..n).map(|i| format!("n{i}")).collect(), 0);
            let (n, places) = (n as usize, facades.needs(id));
            assert!(places >= n && places - n < n / 4 + 1, "{n} names: {places}");
            if sizes.last() != Some(&places) {
                sizes.push(places);
            }
        }
        assert_eq!(
            sizes[..18],
            [
                0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40
            ]
        );
        assert_eq!(sizes.len(), 41);
        learn(&mut facades, 20);
        for n in [17, 18, 20] {
            let unit = facades.unit(ModuleId::from_raw(n)).expect("a unit");
            let exports = exports_of(&unit);
            let named = |i: u32| {
                if i < n {
                    format!("n{i}")
                } else {
                    "default".into()
                }
            };
            let want = (0..20).map(|i| UnitString::new(&named(i)));
            assert_eq!(exports[0], UnitString::new("default"));
            assert_eq!(exports[1], UnitString::new("module.exports"));
            assert!(
                exports[2..].iter().cloned().eq(want),
                "{n} names: {exports:?}"
            );
        }
        assert!(facades.unit(ModuleId::from_raw(21)).is_none());
    }
}
