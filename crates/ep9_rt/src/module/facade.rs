//! The small ES modules that the loader writes itself (design 7.4), and the export names of a
//! CommonJS file.
//!
//! ```text
//!  import of a CommonJS file      the names of its text (names.rs) and of the files that it gives on
//!                                 (`module.exports = require("./x")`), found before any code runs
//!       ─► var v = K.names("<id>")  the file runs here, once; then one value for each name
//!          export { default, "module.exports", <each name> }
//!          One text is compiled for each number of names ([`Template`]); a file gets a copy of that
//!          unit with its own strings, which takes a tenth of a compile.
//!  import of a built-in module    export default and a const for each of its names
//!  require() of an ES module      with a default export and no __esModule: its exports and
//!                                 `__esModule = true`, so that the output of a compiler takes the
//!                                 default from it
//! ```
//!
//! The values are copies, taken when the module runs, as in node: a later `exports.a = 2` does not
//! change an imported `a`. The bindings are `var`: in a cycle they are undefined, not dead.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ep9_bytecode::{StringId, UnitString, VerifiedUnit};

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

/// The state of the CommonJS files that `import` names.
#[derive(Default)]
pub(crate) struct Facades {
    names: HashMap<ModuleId, NameSet>,
    kept: HashMap<ModuleId, Kept>,
    /// The template for each number of names.
    templates: HashMap<usize, Template>,
}

impl Facades {
    pub(crate) fn keep(&mut self, id: ModuleId, kept: Kept) {
        self.kept.insert(id, kept);
    }

    pub(crate) fn take(&mut self, id: ModuleId) -> Option<Kept> {
        self.kept.remove(&id)
    }

    /// The names of the file `id`, found with the hooks of the program (`custom.rs`).
    pub(crate) fn set_names(&mut self, id: ModuleId, names: Vec<String>) {
        let mut own = NameSet::default();
        for name in names {
            own.add(name.into());
        }
        self.names.insert(id, own);
    }
}

impl Loader {
    /// Finds the export names of the CommonJS file `id` with the text `source`: its own, then those of
    /// each file that it gives on, in the order of the text (node's `cjsPreparseModuleExports`). Each
    /// file is read once; a file of a cycle has the names found so far. A file that is not there gives
    /// none, and no error: the code of the program can catch the one of `require`.
    pub(crate) fn find_names(&mut self, id: ModuleId, source: &str) {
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
                && let Some(names) = self.facades.names.get(&from).map(|n| n.list.clone())
                && let Some(to) = self.facades.names.get_mut(&to)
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
        let mut own = NameSet::default();
        for name in found.exports {
            own.add(name.into());
        }
        self.facades.names.insert(id, own);
        found.reexports
    }

    /// The file of `require(specifier)` in `from`, if its text can have names.
    fn gives_on(&mut self, from: ModuleId, specifier: &str) -> Option<ModuleId> {
        let to = self.resolve_from(from, specifier, Kind::Require).ok()?;
        let format = self.graph.node(to)?.format;
        (!matches!(format, Format::Builtin | Format::Json)).then_some(to)
    }
}

// ---- the module of a CommonJS file --------------------------------------------------------------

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
    /// The source of the ES module that stands for a CommonJS file with `names` names.
    pub(crate) fn text(names: usize) -> String {
        let mut values = format!(
            "var v = globalThis[Symbol.for(\"ep9.rt\")].names(\"{}\"), d = v[0]",
            mark(None)
        );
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
    /// How many names the module of the CommonJS file `id` exports next to the default export.
    pub(crate) fn count(&self, id: ModuleId) -> usize {
        self.exported(id).count()
    }

    /// The names of the exports of the module of `id`; node leaves the values of the two others to the
    /// default export.
    pub(crate) fn exported(&self, id: ModuleId) -> impl Iterator<Item = Rc<str>> {
        let names = self.names.get(&id).into_iter().flat_map(|n| n.list.iter());
        names
            .filter(|name| !matches!(&***name, "default" | "module.exports"))
            .cloned()
    }

    pub(crate) fn learn(&mut self, names: usize, template: Template) {
        self.templates.insert(names, template);
    }

    /// The unit of the module that stands for the CommonJS file `id` under `import`; `None`: there is no
    /// template for its number of names yet.
    pub(crate) fn unit(&self, id: ModuleId) -> Option<VerifiedUnit> {
        let template = self.templates.get(&self.count(id))?;
        let mut unit = template.unit.clone().into_inner();
        *unit.strings.get_mut(template.id.index())? = UnitString::new(&id.raw().to_string());
        for (at, name) in template.names.iter().zip(self.exported(id)) {
            *unit.strings.get_mut(at.index())? = UnitString::new(&name);
        }
        ep9_bytecode::verify(unit).ok()
    }
}

/// The source of the ES module that stands for the built-in module `id` under `import`: the default
/// export is the module's exports (`K.req` makes them at first use), and each of `names` is a named
/// export, a copy of the property at the first import (HH-3 makes the bindings live).
pub(crate) fn builtin(id: ModuleId, names: &[&str]) -> String {
    let mut s = format!(
        "const m = globalThis[Symbol.for(\"ep9.rt\")].req({});\nexport default m;\n",
        id.raw()
    );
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
            "var v = globalThis[Symbol.for(\"ep9.rt\")].names(\"\u{1}id\"), d = v[0], e0 = v[1], \
             e1 = v[2];\n\
             export { d as default, d as \"module.exports\", e0 as \"\u{1}0\", e1 as \"\u{1}1\" };"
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
        let mut names = NameSet::default();
        for name in list {
            names.add(name.into());
        }
        facades.names.insert(id, names);
        assert_eq!(facades.count(id), 5);
        assert!(facades.unit(id).is_none(), "no template yet");
        let unit = super::super::compile_module(&Template::text(5), crate::load::Compile::Host);
        facades.learn(
            5,
            Template::new(5, unit.expect("compiles")).expect("its strings"),
        );
        let unit = facades.unit(id).expect("a unit");
        let records = unit.module_records.as_ref().expect("a module");
        let mut exports: Vec<_> = records.local_export_entries.iter().collect();
        exports.sort_by_key(|e| e.cell);
        let exports: Vec<_> = exports
            .iter()
            .map(|e| unit.string(e.export_name).clone())
            .collect();
        for name in ["default", "module.exports", "names", "id", list[4], "7", ""] {
            assert!(
                exports.contains(&UnitString::new(name)),
                "{name:?} in {exports:?}"
            );
        }
        assert_eq!(exports.len(), 7);
        let marks = [None, Some(0), Some(4)].map(|i| UnitString::new(&mark(i)));
        assert!(unit.strings.iter().all(|s| !marks.contains(s)));
    }
}
