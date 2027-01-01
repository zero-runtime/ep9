//! Compiles a program, runs the step on it, and finds the records of a line.
#![allow(dead_code, reason = "each test file uses a part")]

use ep9_aot::{LinkFacts, LinkOptions, LinkUnit, link};
use ep9_bytecode::{Constant, Instructions, Opcode, OperandKind, VerifiedUnit};
use ep9_facts::{SlotFacts, SlotKey};

/// A program and its facts.
pub struct Linked {
    pub units: Vec<VerifiedUnit>,
    pub facts: LinkFacts,
}

/// One module.
pub fn module(text: &str) -> Linked {
    modules(&[("main", text)])
}

/// A graph: the first module is the entry, and a specifier is the name of a module.
pub fn modules(files: &[(&str, &str)]) -> Linked {
    let units: Vec<VerifiedUnit> = files
        .iter()
        .map(|(name, text)| match ep9_frontend::compile_module(text) {
            Ok(u) => u,
            Err(e) => panic!("{name}: {e:?}"),
        })
        .collect();
    let facts = link_modules(files, &units);
    Linked { units, facts }
}

pub fn link_modules(files: &[(&str, &str)], units: &[VerifiedUnit]) -> LinkFacts {
    let list: Vec<LinkUnit<'_>> = units
        .iter()
        .map(|unit| LinkUnit {
            unit,
            imports: imports(files, unit),
        })
        .collect();
    link(&list, 0, &LinkOptions::default())
}

fn imports(files: &[(&str, &str)], unit: &VerifiedUnit) -> Vec<Option<usize>> {
    let Some(records) = &unit.module_records else {
        return Vec::new();
    };
    let text = |s: ep9_bytecode::StringId| String::from_utf16_lossy(&unit.string(s).to_utf16());
    let find = |name: String| files.iter().position(|f| f.0 == name);
    records
        .requested_modules
        .iter()
        .map(|r| find(text(r.specifier)))
        .collect()
}

/// A script.
pub fn script(text: &str) -> Linked {
    let unit =
        ep9_frontend::compile_script(text, ep9_frontend::Strictness::Sloppy).expect("a script");
    let units = vec![unit];
    let list = [LinkUnit {
        unit: &units[0],
        imports: Vec::new(),
    }];
    let facts = link(&list, 0, &LinkOptions::default());
    Linked { units, facts }
}

impl Linked {
    /// The function with this name in unit `u`.
    pub fn function(&self, u: usize, name: &str) -> u32 {
        let unit = &self.units[u];
        let is = |f: &ep9_bytecode::Function| {
            f.name
                .is_some_and(|n| String::from_utf16_lossy(&unit.string(n).to_utf16()) == name)
        };
        let at = unit.functions.iter().position(is);
        at.unwrap_or_else(|| panic!("no function {name}")) as u32
    }

    /// The slots of the lines of `f` for which `want` is true: the instruction, and the name it has.
    fn slots(&self, u: usize, f: u32, want: impl Fn(Opcode, &str) -> bool) -> Vec<SlotKey> {
        let unit = &self.units[u];
        let func = &unit.functions[f as usize];
        let mut out = Vec::new();
        for insn in Instructions::new(&func.bytecode).map(|i| i.expect("a verified unit")) {
            let mut name = String::new();
            let mut slot = None;
            for i in 0..insn.operand_count() {
                match insn.operand_kind(i) {
                    OperandKind::Const => {
                        if let Constant::String(s) = &func.constants[insn.unsigned(i) as usize] {
                            name = String::from_utf16_lossy(&unit.string(*s).to_utf16());
                        }
                    }
                    OperandKind::Slot if slot.is_none() => slot = Some(insn.unsigned(i)),
                    _ => {}
                }
            }
            if let Some(slot) = slot
                && want(insn.opcode, &name)
            {
                out.push(SlotKey { function: f, slot });
            }
        }
        out
    }

    fn records(&self, u: usize, keys: Vec<SlotKey>) -> Vec<Option<SlotFacts>> {
        let s = &self.facts.snapshots[u];
        keys.iter()
            .map(|k| s.get(k.function, k.slot).cloned())
            .collect()
    }

    /// The records of the reads of the field `name` in the function `f`, in the order of the code.
    pub fn loads(&self, f: &str, name: &str) -> Vec<Option<SlotFacts>> {
        self.loads_in(0, f, name)
    }

    pub fn loads_in(&self, u: usize, f: &str, name: &str) -> Vec<Option<SlotFacts>> {
        let f = self.id(u, f);
        let load = [Opcode::GetNamedProperty, Opcode::GetNamedPropertyStar];
        self.records(u, self.slots(u, f, |o, n| load.contains(&o) && n == name))
    }

    pub fn stores(&self, f: &str, name: &str) -> Vec<Option<SlotFacts>> {
        let f = self.id(0, f);
        let store = [Opcode::SetNamedProperty, Opcode::DefineNamedOwnProperty];
        self.records(0, self.slots(0, f, |o, n| store.contains(&o) && n == name))
    }

    /// The records of all lines of `f` whose instruction has this name (`Add`, `CallProperty1`).
    pub fn ops(&self, f: &str, op: &str) -> Vec<Option<SlotFacts>> {
        self.ops_in(0, f, op)
    }

    pub fn ops_in(&self, u: usize, f: &str, op: &str) -> Vec<Option<SlotFacts>> {
        let f = self.id(u, f);
        self.records(u, self.slots(u, f, |o, _| format!("{o:?}").starts_with(op)))
    }

    /// Function 0 is the module itself.
    fn id(&self, u: usize, f: &str) -> u32 {
        if f.is_empty() { 0 } else { self.function(u, f) }
    }
}
