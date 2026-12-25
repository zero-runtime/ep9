//! The class rules of the recognizer: methods, fields, static blocks and private names.
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | C1 | A method, an accessor or a constructor is a function with a node. A field initializer and a static block have none: they compile with the code around the class | The class has one hidden function for its fields and one for its static elements. It runs as soon as an object is made, and alone it has no text of its own |
//! | C2 | A function that uses a private name of a class around it is joined ([`super::Node::joined`]): it compiles with the code around it | The code for `#x` depends on what `#x` is (a field, a method, an accessor), and no table of a unit has that. A method with a private name, or with such a name in its computed key, is joined too: its text alone is not valid |
//! | C3 | So is the constructor of a class with an instance field, a private method or a private accessor, and each arrow function that has its `this` | It runs the initializer of the class. Alone it does not see that the class has one. The constructor of a class that uses a private name of a class around it, also in its heritage, is joined too: its text alone is the class, which is not valid there |
//! | C4 | A private name must be a name of an open class at the end of that class. Two of one name are an error, but for a getter and a setter that are both static or both not | An early error (AllPrivateIdentifiersValid, PrivateBoundIdentifiers) |
//! | C5 | `arguments` in a field or a static block, and `delete` of code with a private name, are not taken | Each is an early error, or is near one |

use super::lex::T;
use super::names::ARGUMENTS as ARGUMENTS_NAME;
use super::stmt::{Accessor, Kind, Place, Shape};
use super::{ClassNode, Context, Gram, NameId, Parser, Reason};

/// The private names of the open classes, the innermost last.
#[derive(Default)]
pub(super) struct PrivateNames {
    /// What each class declares.
    declared: Vec<(NameId, What)>,
    /// The names that the code of each class uses, and the place of each use. A use of a name that a
    /// class declares leaves the list at the end of that class.
    uses: Vec<(NameId, u32)>,
    /// All uses in the text.
    pub(super) count: usize,
}

impl PrivateNames {
    /// The code from `start` to here has a private name of a class that is open now.
    pub(super) fn used_from(&self, start: u32) -> bool {
        self.uses.last().is_some_and(|&(_, at)| at > start)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    Getter { is_static: bool },
    Setter { is_static: bool },
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ClassForm {
    Expression,
    Declaration,
    /// `export default class`, with or without a name.
    Default,
}

/// What a class body has so far.
#[derive(Default)]
struct Elements {
    /// The node of the constructor.
    constructor: Option<u32>,
    /// C3.
    initializer: bool,
}

impl<const FILE: bool> Parser<'_, FILE> {
    /// A class, from the `class` token to after its `}`.
    pub(super) fn class(&mut self, form: ClassForm) -> Gram {
        let around_step = self.enter()?;
        let strict = core::mem::replace(&mut self.cx.strict, true);
        let start = self.lx.start;
        self.lx.next();
        let mut name = None;
        if matches!(self.lx.kind, T::Ident | T::Async) {
            let id = self.intern()?;
            if form != ClassForm::Expression {
                self.declare(id, Kind::Lexical)?;
            }
            name = Some(id);
            self.lx.next();
        } else if form == ClassForm::Declaration {
            return self.unexpected();
        }
        self.exports.open = false;
        // The class sees its own name in a scope of its own.
        let around = self.names.open();
        if let Some(id) = name {
            self.declare(id, Kind::Lexical)?;
        }
        let derived = self.lx.kind == T::Extends;
        if derived {
            self.lx.next();
            let e = self.call_or_member()?;
            self.value(e)?;
        }
        let private_heritage = self.private.used_from(start);
        let units = self.lx.units_before();
        self.expect(T::LBrace)?;
        // The private names in the heritage are those of the classes around this one.
        let (declared, uses) = (self.private.declared.len(), self.private.uses.len());
        self.cx.classes += 1;
        let first = self.nodes.len();
        let mut elements = Elements::default();
        while self.lx.kind != T::RBrace {
            if self.lx.kind == T::Semi {
                self.lx.next();
            } else {
                self.class_element(derived, start == self.goal, &mut elements)?;
            }
        }
        self.cx.classes -= 1;
        let private = self.close_private(declared, uses)?;
        let mut joined = private || private_heritage || elements.initializer;
        if let Some(constructor) = elements.constructor {
            if joined {
                self.join_constructor(constructor, first);
            }
            joined = self.nodes[constructor as usize].joined;
        }
        self.classes.push(ClassNode {
            start,
            end: self.lx.end(),
            constructor: elements.constructor,
            joined,
            placed: self.cx.placed > start,
        });
        let closed = self.names.close(around);
        self.named(closed)?;
        self.cx.strict = strict;
        self.lx.next();
        self.lx.brackets_closed(units);
        self.leave(around_step)
    }

    /// A method, an accessor, the constructor, a field or a static block of a class. `goal`: the pass
    /// is for the compile of that constructor.
    fn class_element(&mut self, derived: bool, goal: bool, elements: &mut Elements) -> Gram {
        let mut start = self.lx.start;
        let mut is_static = false;
        // The word that is the name of the element after all: `static() {}`, `get = 1`.
        let mut named = false;
        let ends_name = |kind| matches!(kind, T::LParen | T::Assign | T::Semi | T::RBrace);
        if self.lx.kind == T::Static {
            self.lx.next();
            match self.lx.kind {
                T::LBrace => return self.static_block(),
                kind if ends_name(kind) => named = true,
                _ => (is_static, start) = (true, self.lx.start),
            }
        }
        let mut accessor = Accessor::No;
        let mut is_async = false;
        if !named && self.lx.kind == T::Async {
            self.lx.next();
            (named, is_async) = match self.lx.kind {
                T::LParen => (true, false),
                _ => (false, true),
            };
        }
        let generator = !named && self.star();
        if !named && !generator && !is_async {
            let word = match self.lx.kind {
                T::Ident => self.lx.text(),
                _ => b"",
            };
            if matches!(word, b"get" | b"set") {
                self.lx.next();
                named = ends_name(self.lx.kind);
                if !named {
                    accessor = match word {
                        b"get" => Accessor::Get,
                        _ => Accessor::Set,
                    };
                }
            }
        }
        // `constructor` and `prototype`, also in quotes.
        let mut name: &[u8] = b"";
        let mut private = None;
        if !named {
            name = match self.lx.kind {
                T::Str => {
                    let raw = self.lx.text();
                    if raw.contains(&b'\\') {
                        return self.fail(Reason::ClassElement);
                    }
                    &raw[1..raw.len() - 1]
                }
                kind if kind.is_word() => self.lx.text(),
                _ => b"",
            };
            if is_static && name == b"prototype" {
                return self.fail(Reason::ClassElement);
            }
            if self.lx.kind == T::Private {
                if self.lx.text() == b"#constructor" {
                    return self.fail(Reason::PrivateName);
                }
                private = Some(self.intern()?);
                self.lx.next();
            } else {
                self.property_key()?;
            }
        }
        if let Some(id) = private {
            let what = match accessor {
                Accessor::Get => What::Getter { is_static },
                Accessor::Set => What::Setter { is_static },
                Accessor::No => What::Other,
            };
            self.private.declared.push((id, what));
            elements.initializer |= !is_static;
        }
        let is_constructor = !is_static && name == b"constructor";
        if self.lx.kind != T::LParen {
            // A field.
            if accessor != Accessor::No || generator || is_async {
                return self.unexpected();
            }
            if name == b"constructor" {
                return self.fail(Reason::ClassElement);
            }
            elements.initializer |= !is_static;
            return self.field();
        }
        if is_constructor {
            let plain = accessor == Accessor::No && !generator && !is_async;
            if !plain || elements.constructor.is_some() {
                return self.fail(Reason::ClassElement);
            }
        }
        let node = self.function(Shape {
            start,
            goal: start == self.goal || (goal && is_constructor),
            generator,
            is_async,
            accessor,
            method: true,
            derived_constructor: is_constructor && derived,
            own_name: None,
            hinted: false,
        })?;
        if is_constructor {
            elements.constructor = Some(node);
        }
        self.nodes[node as usize].joined |= private.is_some();
        Ok(())
    }

    /// The rest of a field after its name (C1).
    fn field(&mut self) -> Gram {
        if self.lx.kind == T::Assign {
            self.lx.next();
            self.in_class_code(|p| {
                p.assign(false)?;
                Ok(())
            })?;
        }
        match self.lx.kind {
            T::Semi => self.lx.next(),
            T::RBrace => {}
            _ if self.lx.nl => {}
            _ => return self.unexpected(),
        }
        Ok(())
    }

    /// `static { .. }`, from its `{` on (C1).
    #[cold]
    fn static_block(&mut self) -> Gram {
        self.lx.next();
        self.in_class_code(|p| p.statements(T::RBrace, Place::Top))?;
        self.lx.next();
        Ok(())
    }

    /// `code` with `this`, `super.x` and `new.target` as in a method, and with a scope of its own for
    /// `var`. It is no function of the text: its functions have `cold` and `root` of the code around
    /// the class.
    fn in_class_code(&mut self, code: impl FnOnce(&mut Self) -> Gram) -> Gram {
        let step = self.enter()?;
        let around = self.cx;
        self.cx = Context {
            generator: false,
            awaits: false,
            returns: false,
            new_target: true,
            super_property: true,
            super_call: false,
            in_loop: false,
            in_switch: false,
            owner: 0,
            labels: self.labels.len() as u32,
            uses: 0,
            ..around
        };
        let f = self.names.open_function(None);
        self.names.open_body();
        code(self)?;
        let closed = self.names.close_function::<false>(f, false, &mut self.free);
        if self.named(closed)?.arguments {
            return self.fail(Reason::EvalOrArguments);
        }
        self.cx = Context {
            private: self.cx.private,
            ..around
        };
        self.leave(step)
    }

    /// The current token is a private name that the code uses.
    pub(super) fn private_use(&mut self) -> Gram {
        let id = self.intern()?;
        debug_assert!(id > ARGUMENTS_NAME);
        if self.cx.classes == 0 {
            return self.fail(Reason::PrivateName);
        }
        self.private.uses.push((id, self.lx.start));
        self.private.count += 1;
        self.cx.private = true;
        self.lx.next();
        Ok(())
    }

    /// C4, at the end of a class. The names that it does not declare are for the class around it, and
    /// then the result is true.
    fn close_private(&mut self, declared: usize, uses: usize) -> Gram<bool> {
        let own = &mut self.private.declared[declared..];
        own.sort_unstable();
        let clash = own.windows(2).any(|w| {
            let pair = match (w[0].1, w[1].1) {
                (What::Getter { is_static: a }, What::Setter { is_static: b }) => a == b,
                _ => false,
            };
            w[0].0 == w[1].0 && !pair
        });
        // A getter, a setter and one more: the first and the last of 3.
        let three = own.windows(3).any(|w| w[0].0 == w[2].0);
        if clash || three {
            return self.fail(Reason::PrivateName);
        }
        let mut kept = uses;
        for i in uses..self.private.uses.len() {
            let (id, at) = self.private.uses[i];
            if own.binary_search_by_key(&id, |&(name, _)| name).is_err() {
                self.private.uses[kept] = (id, at);
                kept += 1;
            }
        }
        self.private.uses.truncate(kept);
        self.private.declared.truncate(declared);
        if self.cx.classes == 0 && kept != 0 {
            return self.fail(Reason::PrivateName);
        }
        Ok(kept != uses)
    }

    /// C3. `first`: the first node of the class.
    fn join_constructor(&mut self, constructor: u32, first: usize) {
        let constructor = constructor as usize;
        let node = &mut self.nodes[constructor];
        node.joined = true;
        let (start, next) = (node.start, node.next as usize);
        // The arrow functions in its parameters stand before it. Those in the parameters of a function
        // in it are not its own.
        let mut i = first;
        while i < next {
            let n = &mut self.nodes[i];
            if n.arrow {
                n.joined |= n.keep_to == start;
            }
            i = if n.arrow || i == constructor {
                i + 1
            } else {
                n.next as usize
            };
        }
    }
}
