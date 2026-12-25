//! The module rules of the recognizer: `import` and `export` at the top of a module.
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | M1 | All code is strict, and `await` is a word of the language in it. At the top it waits | §16.2.1.1. The lexer gives `await` a token of its own, which is a name in no rule |
//! | M2 | At the top a function declaration is lexical, as an imported name is | §16.2.1.11: a second one of a name is an error |
//! | M3 | No name is exported twice, and each `export { a }` with no `from` names a declaration of the module | Early errors of §16.2.1.1 |
//! | M4 | Not taken: a name in quotes, attributes (`with { .. }`), and the phases `source` and `defer` | They are rare, and `source` and `defer` have an error of ep9 |

use super::class::ClassForm;
use super::lex::T;
use super::stmt::{Accessor, Kind, Place, Shape};
use super::{Gram, NameId, Parser, Reason};

/// The code that the pass reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Code {
    Script,
    Module,
    /// A function of a module, in the wrapper of `one.rs`.
    InModule,
}

/// The export names of a module, and what must be a declaration of it (M3).
#[derive(Default)]
pub(super) struct Exports {
    names: Vec<NameId>,
    declared: Vec<NameId>,
    /// The names that the code declares now are exported.
    pub(super) open: bool,
}

impl Exports {
    pub(super) fn add(&mut self, name: NameId) {
        self.names.push(name);
    }
}

impl<const FILE: bool> Parser<'_, FILE> {
    pub(super) fn module(&mut self) -> Gram {
        self.cx.strict = true;
        self.cx.awaits = true;
        self.lx.next();
        self.directives()?;
        while self.lx.kind != T::End {
            match self.lx.kind {
                T::Import => self.import()?,
                T::Export => self.export()?,
                // M2.
                _ => self.statement(Place::Block)?,
            }
        }
        let closed = self.names.close_program();
        self.named(closed)?;
        self.exports.names.sort_unstable();
        let twice = self.exports.names.windows(2).any(|w| w[0] == w[1]);
        let mut declared = self.exports.declared.iter();
        if twice || !declared.all(|&name| self.names.is_declared(name)) {
            return self.fail(Reason::ModuleSyntax);
        }
        Ok(())
    }

    /// An import declaration, or a statement that starts with `import(` or `import.meta`.
    fn import(&mut self) -> Gram {
        let mark = self.lx.mark();
        self.lx.next();
        if matches!(self.lx.kind, T::LParen | T::Dot) {
            self.lx.reset(mark);
            return self.statement(Place::Block);
        }
        let around = self.enter()?;
        if self.lx.kind != T::Str {
            let mut more = true;
            if self.lx.kind == T::Ident {
                self.binding_name(Kind::Lexical)?;
                more = self.lx.kind == T::Comma;
                if more {
                    self.lx.next();
                }
            }
            if more && self.star() {
                self.word(b"as")?;
                self.imported_name()?;
            } else if more {
                self.expect(T::LBrace)?;
                self.import_list()?;
            }
            self.word(b"from")?;
        }
        self.expect(T::Str)?;
        self.semicolon()?;
        self.leave(around)
    }

    /// `a, b as c }`.
    fn import_list(&mut self) -> Gram {
        while self.lx.kind != T::RBrace {
            let (kind, start, end) = (self.lx.kind, self.lx.start, self.lx.end());
            self.name_of_module()?;
            if self.at_word(b"as") {
                self.lx.next();
                self.imported_name()?;
            } else if kind == T::Ident {
                let id = self.names.intern(start, end);
                let id = self.named(id)?;
                self.declare(id, Kind::Lexical)?;
            } else {
                return self.unexpected();
            }
            if self.lx.kind != T::Comma {
                break;
            }
            self.lx.next();
        }
        self.expect(T::RBrace)
    }

    fn imported_name(&mut self) -> Gram {
        if self.lx.kind != T::Ident {
            return self.unexpected();
        }
        self.binding_name(Kind::Lexical)
    }

    /// Any word as the name of an import or an export.
    fn name_of_module(&mut self) -> Gram<NameId> {
        if !self.lx.kind.is_word() {
            return self.unexpected();
        }
        let id = self.intern()?;
        self.lx.next();
        Ok(id)
    }

    fn at_word(&self, word: &[u8]) -> bool {
        self.lx.kind == T::Ident && self.lx.text() == word
    }

    fn word(&mut self, word: &[u8]) -> Gram {
        if !self.at_word(word) {
            return self.unexpected();
        }
        self.lx.next();
        Ok(())
    }

    /// `from ".."` and the end of the declaration.
    fn from(&mut self) -> Gram {
        self.word(b"from")?;
        self.expect(T::Str)?;
        self.semicolon()
    }

    fn export(&mut self) -> Gram {
        let around = self.enter()?;
        self.lx.next();
        match self.lx.kind {
            T::Star => {
                self.lx.next();
                if self.at_word(b"as") {
                    self.lx.next();
                    let name = self.name_of_module()?;
                    self.exports.add(name);
                }
                self.from()?;
            }
            T::LBrace => {
                self.lx.next();
                self.export_list()?;
            }
            T::Default => {
                let name = self.intern()?;
                self.exports.add(name);
                self.lx.next();
                self.export_default()?;
            }
            T::Var | T::Let | T::Const | T::Class | T::Function => self.exported_declaration()?,
            T::Async => {
                let mark = self.lx.mark();
                self.lx.next();
                if self.lx.kind != T::Function {
                    return self.unexpected();
                }
                self.lx.reset(mark);
                self.exported_declaration()?;
            }
            _ => return self.unexpected(),
        }
        self.leave(around)
    }

    /// `a, b as c }`, and `from ".."` if it stands there.
    fn export_list(&mut self) -> Gram {
        let first = self.exports.declared.len();
        let mut names_only = true;
        while self.lx.kind != T::RBrace {
            names_only &= matches!(self.lx.kind, T::Ident | T::Async);
            let local = self.name_of_module()?;
            let mut name = local;
            if self.at_word(b"as") {
                self.lx.next();
                name = self.name_of_module()?;
            }
            self.exports.declared.push(local);
            self.exports.add(name);
            if self.lx.kind != T::Comma {
                break;
            }
            self.lx.next();
        }
        self.expect(T::RBrace)?;
        if self.at_word(b"from") {
            // They are names of the other module.
            self.exports.declared.truncate(first);
            return self.from();
        }
        if !names_only {
            return self.unexpected();
        }
        self.semicolon()
    }

    /// The declaration after `export`: each name of it is an export name. The names in the values,
    /// the functions and the classes of it are none: their rules close the list.
    fn exported_declaration(&mut self) -> Gram {
        self.exports.open = true;
        self.statement(Place::Block)?;
        self.exports.open = false;
        Ok(())
    }

    /// `function () {}` or `function f() {}` after `export default`, from the `function` token on.
    fn default_function(&mut self, start: u32, is_async: bool) -> Gram {
        self.lx.next();
        let generator = self.star();
        if matches!(self.lx.kind, T::Ident | T::Async) {
            self.binding_name(Kind::Lexical)?;
        }
        self.function(Shape {
            start,
            goal: false,
            generator,
            is_async,
            accessor: Accessor::No,
            method: false,
            derived_constructor: false,
            own_name: None,
            hinted: false,
        })?;
        Ok(())
    }

    /// What stands after `export default`.
    fn export_default(&mut self) -> Gram {
        let start = self.lx.start;
        match self.lx.kind {
            T::Function => self.default_function(start, false),
            T::Class => self.class(ClassForm::Default),
            T::Async => {
                let mark = self.lx.mark();
                self.lx.next();
                if self.lx.kind == T::Function {
                    return self.default_function(start, true);
                }
                self.lx.reset(mark);
                self.assign(false)?;
                self.semicolon()
            }
            _ => {
                self.assign(false)?;
                self.semicolon()
            }
        }
    }
}
