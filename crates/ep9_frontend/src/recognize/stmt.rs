//! The statement, function and class rules of the recognizer.

use super::lex::T;
use super::names::ARGUMENTS as ARGUMENTS_NAME;
use super::{ClassNode, Context, Gram, LATER, Label, NameId, Parser, Reason};

/// Where a declaration stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The top of the program or of a function body: a function declaration is like a `var`.
    Top,
    /// In a block or a switch: in strict code a function declaration is lexical; in sloppy code
    /// it is refused (Annex B.3.3).
    Block,
    /// The one statement of an `if`, a loop or a label: no declaration.
    Single,
}

/// What a declared name is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Var,
    /// A function declaration at the top of a body.
    Function,
    /// `let`, `const` and a catch parameter.
    Lexical,
    Parameter,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Accessor {
    No,
    Get,
    Set,
}

/// The form of a function that is no arrow function.
pub(super) struct Shape {
    /// Its first byte ([`super::Node::start`]).
    pub(super) start: u32,
    /// The pass is for the compile of this function alone ([`Parser::goal`]).
    pub(super) goal: bool,
    pub(super) generator: bool,
    pub(super) accessor: Accessor,
    /// A method, an accessor or a constructor: `super.x`, and no parameter twice.
    pub(super) method: bool,
    /// `super()`.
    pub(super) derived_constructor: bool,
    /// The name of a function expression.
    pub(super) own_name: Option<NameId>,
    /// It is probably called at once ([`super::Recognized::eager`]).
    pub(super) hinted: bool,
}

/// What a later `"use strict"` needs to know of a parameter list.
#[derive(Clone, Copy)]
pub(super) struct Parameters {
    /// Names only: no pattern, no default value, no rest.
    pub(super) simple: bool,
    /// One name twice.
    pub(super) repeats: bool,
    /// The parameters without a rest.
    count: u32,
    /// A rest parameter or a `,` at the end.
    more: bool,
}

/// What the directives at the start of a body say.
struct Directives {
    use_strict: bool,
    /// The end of the last one (only with one at least).
    end: u32,
}

impl Parser<'_> {
    pub(super) fn program(&mut self) -> Gram {
        self.lx.next();
        self.directives()?;
        self.statements(T::End, Place::Top)?;
        let closed = self.names.close_program();
        self.named(closed)
    }

    /// The string statements at the start of a program or a body. A `"use strict"` makes the code
    /// strict from the next statement on: that one can start with a string too and hold functions,
    /// as in `'use strict'; 'a' + function (b, b) {}`.
    fn directives(&mut self) -> Gram<Directives> {
        let mut out = Directives {
            use_strict: false,
            end: 0,
        };
        while self.lx.kind == T::Str {
            let end = self.lx.end();
            let use_strict = self.lx.text()[1..].starts_with(b"use strict")
                && self.lx.text().len() == b"'use strict'".len();
            let around = self.enter()?;
            self.expression(false)?;
            // The statement is the string alone when no token came after it.
            let alone = self.lx.prev_end == end;
            self.semicolon()?;
            self.leave(around)?;
            if !alone {
                break;
            }
            out.use_strict |= use_strict;
            self.cx.strict |= use_strict;
            out.end = self.lx.prev_end;
        }
        Ok(out)
    }

    /// Statements up to `end`, which stays the current token.
    fn statements(&mut self, end: T, place: Place) -> Gram {
        while self.lx.kind != end {
            self.statement(place)?;
        }
        Ok(())
    }

    fn statement(&mut self, place: Place) -> Gram {
        let around = self.enter()?;
        match self.lx.kind {
            T::LBrace => self.block()?,
            T::Semi => self.lx.next(),
            T::Var => {
                self.lx.next();
                self.declarators(Kind::Var, false)?;
                self.semicolon()?;
            }
            T::If => {
                self.lx.next();
                self.condition()?;
                self.statement(Place::Single)?;
                if self.lx.kind == T::Else {
                    self.lx.next();
                    self.statement(Place::Single)?;
                }
            }
            T::Return => self.return_statement()?,
            T::Function => self.function_declaration(place)?,
            T::Let | T::Const => {
                let constant = self.lx.kind == T::Const;
                if place == Place::Single {
                    return self.unexpected();
                }
                self.lx.next();
                self.declarators(Kind::Lexical, constant)?;
                self.semicolon()?;
            }
            T::For => self.for_statement()?,
            T::Switch => self.switch()?,
            T::Break | T::Continue => self.jump()?,
            T::Throw => {
                self.lx.next();
                if self.lx.nl {
                    return self.unexpected();
                }
                self.expression(false)?;
                self.semicolon()?;
            }
            T::Class => {
                if place == Place::Single {
                    return self.unexpected();
                }
                self.class(true)?;
            }
            T::While => {
                self.lx.next();
                self.condition()?;
                self.loop_body()?;
            }
            T::Do => {
                self.lx.next();
                self.loop_body()?;
                self.expect(T::While)?;
                self.condition()?;
                // The `;` after it is always optional.
                if self.lx.kind == T::Semi {
                    self.lx.next();
                }
            }
            T::Try => self.try_statement()?,
            T::Debugger => {
                self.lx.next();
                self.semicolon()?;
            }
            T::With => return self.fail(Reason::With),
            T::Ident if self.lx.colon_follows() => self.labelled()?,
            _ => {
                self.expression(false)?;
                self.semicolon()?;
            }
        }
        self.leave(around)
    }

    /// `;`, or a place where the grammar puts one.
    #[inline(always)]
    fn semicolon(&mut self) -> Gram {
        match self.lx.kind {
            T::Semi => {
                self.lx.next();
                Ok(())
            }
            T::RBrace | T::End => Ok(()),
            _ if self.lx.nl => Ok(()),
            _ => self.unexpected(),
        }
    }

    /// `{ .. }` with a scope of its own.
    fn block(&mut self) -> Gram {
        let around = self.names.open();
        self.block_in(around)
    }

    /// The rest of a block whose scope is open.
    fn block_in(&mut self, around: super::names::Scope) -> Gram {
        self.expect(T::LBrace)?;
        self.statements(T::RBrace, Place::Block)?;
        let closed = self.names.close(around);
        self.named(closed)?;
        self.lx.next();
        Ok(())
    }

    /// `( expression )` of an `if`, a loop or a `switch`.
    fn condition(&mut self) -> Gram {
        self.expect(T::LParen)?;
        self.expression(false)?;
        self.expect(T::RParen)
    }

    fn loop_body(&mut self) -> Gram {
        let around = core::mem::replace(&mut self.cx.in_loop, true);
        self.statement(Place::Single)?;
        self.cx.in_loop = around;
        Ok(())
    }

    fn return_statement(&mut self) -> Gram {
        if !self.cx.returns {
            return self.fail(Reason::Jump);
        }
        self.lx.next();
        if !matches!(self.lx.kind, T::Semi | T::RBrace | T::End) && !self.lx.nl {
            self.expression(false)?;
        }
        self.semicolon()
    }

    /// `break` and `continue`.
    fn jump(&mut self) -> Gram {
        let continues = self.lx.kind == T::Continue;
        self.lx.next();
        let allowed = if self.lx.kind == T::Ident && !self.lx.nl {
            let name = self.intern()?;
            self.lx.next();
            self.labels[self.cx.labels as usize..]
                .iter()
                .any(|l| l.name == name && (l.looped || !continues))
        } else {
            self.cx.in_loop || (self.cx.in_switch && !continues)
        };
        if !allowed {
            return self.fail(Reason::Jump);
        }
        self.semicolon()
    }

    /// The labels of a statement, and the statement.
    fn labelled(&mut self) -> Gram {
        let first = self.labels.len();
        while self.lx.kind == T::Ident && self.lx.colon_follows() {
            let name = self.intern()?;
            if self.labels[self.cx.labels as usize..]
                .iter()
                .any(|l| l.name == name)
            {
                return self.fail(Reason::Label);
            }
            self.labels.push(Label {
                name,
                looped: false,
            });
            self.lx.next();
            self.lx.next();
            if self.labels.len() - self.cx.labels as usize > super::MAX_NEST as usize {
                return self.fail(Reason::Depth);
            }
        }
        if matches!(self.lx.kind, T::For | T::While | T::Do) {
            for l in &mut self.labels[first..] {
                l.looped = true;
            }
        }
        let labels = (self.labels.len() - first) as u32;
        self.statement(Place::Single)?;
        // One AST level each.
        self.height += labels;
        self.labels.truncate(first);
        Ok(())
    }

    fn switch(&mut self) -> Gram {
        self.lx.next();
        self.condition()?;
        self.expect(T::LBrace)?;
        let around = self.names.open();
        let in_switch = core::mem::replace(&mut self.cx.in_switch, true);
        let mut default = false;
        while self.lx.kind != T::RBrace {
            if self.lx.kind == T::Default {
                if core::mem::replace(&mut default, true) {
                    return self.unexpected();
                }
                self.lx.next();
            } else {
                self.expect(T::Case)?;
                self.expression(false)?;
            }
            self.expect(T::Colon)?;
            while !matches!(self.lx.kind, T::Case | T::Default | T::RBrace) {
                self.statement(Place::Block)?;
            }
        }
        self.cx.in_switch = in_switch;
        let closed = self.names.close(around);
        self.named(closed)?;
        self.lx.next();
        Ok(())
    }

    fn try_statement(&mut self) -> Gram {
        self.lx.next();
        self.block()?;
        let catches = self.lx.kind == T::Catch;
        if catches {
            self.lx.next();
            let around = self.names.open();
            if self.lx.kind == T::LParen {
                self.lx.next();
                self.binding_target(Kind::Lexical)?;
                self.expect(T::RParen)?;
            }
            let block = self.names.open_catch_block();
            self.block_in(block)?;
            // A `var` with the name of the parameter (Annex B.3.4) is refused here.
            let closed = self.names.close(around);
            self.named(closed)?;
        }
        if self.lx.kind == T::Finally {
            self.lx.next();
            self.block()?;
        } else if !catches {
            return self.unexpected();
        }
        Ok(())
    }

    /// The declarators of a `var`, `let` or `const` statement, after the keyword.
    fn declarators(&mut self, kind: Kind, constant: bool) -> Gram {
        loop {
            let pattern = self.binding_target(kind)?;
            self.initializer(pattern || constant, false)?;
            if self.lx.kind != T::Comma {
                return Ok(());
            }
            self.lx.next();
        }
    }

    fn initializer(&mut self, needed: bool, no_in: bool) -> Gram {
        if self.lx.kind == T::Assign {
            self.lx.next();
            self.assign(no_in)?;
        } else if needed {
            return self.unexpected();
        }
        Ok(())
    }

    fn for_statement(&mut self) -> Gram {
        self.lx.next();
        self.expect(T::LParen)?;
        // The names of the head have a scope around the head and the body.
        let around = self.names.open();
        let start = self.lx.kind;
        // `in` or `of` comes next.
        let each = match start {
            T::Semi => false,
            T::Var | T::Let | T::Const => {
                self.lx.next();
                let kind = if start == T::Var {
                    Kind::Var
                } else {
                    Kind::Lexical
                };
                let pattern = self.binding_target(kind)?;
                let each = self.lx.kind == T::In || self.at_of();
                if !each {
                    self.initializer(pattern || start == T::Const, true)?;
                    while self.lx.kind == T::Comma {
                        self.lx.next();
                        let pattern = self.binding_target(kind)?;
                        self.initializer(pattern || start == T::Const, true)?;
                    }
                }
                each
            }
            _ => self.for_head_expression()?,
        };
        if each {
            let of = self.lx.kind != T::In;
            self.lx.next();
            if of {
                self.assign(false)?;
            } else {
                self.expression(false)?;
            }
        } else {
            self.expect(T::Semi)?;
            if self.lx.kind != T::Semi {
                self.expression(false)?;
            }
            self.expect(T::Semi)?;
            if self.lx.kind != T::RParen {
                self.expression(false)?;
            }
        }
        self.expect(T::RParen)?;
        self.loop_body()?;
        let closed = self.names.close(around);
        self.named(closed)
    }

    fn at_of(&self) -> bool {
        self.lx.kind == T::Ident && self.lx.text() == b"of"
    }

    /// A name or a pattern that declares names. True: a pattern.
    fn binding_target(&mut self, kind: Kind) -> Gram<bool> {
        if self.lx.kind == T::Ident {
            self.binding_name(kind)?;
            return Ok(false);
        }
        let around = self.enter()?;
        match self.lx.kind {
            T::LBracket => {
                self.lx.next();
                while self.lx.kind != T::RBracket {
                    if self.lx.kind == T::Comma {
                        self.lx.next();
                        continue;
                    }
                    if self.lx.kind == T::Ellipsis {
                        self.lx.next();
                        self.binding_target(kind)?;
                        break;
                    }
                    self.binding_target(kind)?;
                    self.initializer(false, false)?;
                    if self.lx.kind != T::Comma {
                        break;
                    }
                    self.lx.next();
                }
                self.expect(T::RBracket)?;
            }
            T::LBrace => {
                self.lx.next();
                while self.lx.kind != T::RBrace {
                    if self.lx.kind == T::Ellipsis {
                        self.lx.next();
                        if self.lx.kind != T::Ident {
                            return self.unexpected();
                        }
                        self.binding_name(kind)?;
                        break;
                    }
                    self.binding_property(kind)?;
                    if self.lx.kind != T::Comma {
                        break;
                    }
                    self.lx.next();
                }
                self.expect(T::RBrace)?;
            }
            _ => return self.unexpected(),
        }
        self.leave(around)?;
        Ok(true)
    }

    /// `name`, `name = value`, `key: target` or `key: target = value`.
    fn binding_property(&mut self, kind: Kind) -> Gram {
        let (token, start, end) = (self.lx.kind, self.lx.start, self.lx.end());
        self.property_key()?;
        if self.lx.kind == T::Colon {
            self.lx.next();
            self.binding_target(kind)?;
        } else if token == T::Ident {
            let r = self.names.intern(start, end);
            let id = self.named(r)?;
            self.declare(id, kind)?;
        } else {
            return self.unexpected();
        }
        self.initializer(false, false)
    }

    /// Declares the current token, a name.
    fn binding_name(&mut self, kind: Kind) -> Gram {
        let id = self.intern()?;
        self.declare(id, kind)?;
        self.lx.next();
        Ok(())
    }

    fn declare(&mut self, id: NameId, kind: Kind) -> Gram {
        if id <= ARGUMENTS_NAME {
            return self.fail(Reason::EvalOrArguments);
        }
        match kind {
            Kind::Var => self.names.declare_var(id),
            Kind::Function => self.names.declare_function(id),
            Kind::Lexical => {
                let declared = self.names.declare(id);
                self.named(declared)?;
            }
            Kind::Parameter => self.repeats |= !self.names.declare_parameter(id),
        }
        Ok(())
    }

    /// `( .. )` of a function; the token after the `)` is current.
    pub(super) fn parameters(&mut self) -> Gram<Parameters> {
        self.expect(T::LParen)?;
        // A default value can hold a function with a list of its own.
        let around = core::mem::replace(&mut self.repeats, false);
        let mut list = Parameters {
            simple: true,
            repeats: false,
            count: 0,
            more: false,
        };
        while self.lx.kind != T::RParen {
            if self.lx.kind == T::Ellipsis {
                self.lx.next();
                self.binding_target(Kind::Parameter)?;
                (list.simple, list.more) = (false, true);
                break;
            }
            list.count += 1;
            list.simple &= !self.binding_target(Kind::Parameter)?;
            if self.lx.kind == T::Assign {
                list.simple = false;
                self.initializer(false, false)?;
            }
            if self.lx.kind != T::Comma {
                break;
            }
            self.lx.next();
            list.more = self.lx.kind == T::RParen;
        }
        self.expect(T::RParen)?;
        list.repeats = core::mem::replace(&mut self.repeats, around);
        if list.repeats && !list.simple {
            return self.fail(Reason::Parameters);
        }
        Ok(list)
    }

    fn function_declaration(&mut self, place: Place) -> Gram {
        let start = self.lx.start;
        self.lx.next();
        let generator = self.star();
        if self.lx.kind != T::Ident {
            return self.unexpected();
        }
        let kind = match place {
            Place::Top => Kind::Function,
            Place::Block if self.cx.strict => Kind::Lexical,
            _ => return self.fail(Reason::SloppyBlockFunction),
        };
        self.binding_name(kind)?;
        self.function(Shape {
            start,
            goal: start == self.goal,
            generator,
            accessor: Accessor::No,
            method: false,
            derived_constructor: false,
            own_name: None,
            hinted: false,
        })?;
        Ok(())
    }

    pub(super) fn function_expression(&mut self) -> Gram {
        let start = self.lx.start;
        let (hinted, goal) = (start == self.hint, start == self.goal);
        self.lx.next();
        let generator = self.star();
        let mut own_name = None;
        if self.lx.kind == T::Ident {
            let id = self.intern()?;
            if id <= ARGUMENTS_NAME {
                return self.fail(Reason::EvalOrArguments);
            }
            own_name = (!goal || !self.declaration).then_some(id);
            self.lx.next();
        }
        self.function(Shape {
            start,
            goal,
            generator,
            accessor: Accessor::No,
            method: false,
            derived_constructor: false,
            own_name,
            hinted,
        })?;
        self.hinted = hinted;
        Ok(())
    }

    fn star(&mut self) -> bool {
        let star = self.lx.kind == T::Star;
        if star {
            self.lx.next();
        }
        star
    }

    /// The parameters and the body of a function that is no arrow function, from its `(` on. Gives
    /// its node.
    pub(super) fn function(&mut self, shape: Shape) -> Gram<u32> {
        let around = self.cx;
        let cold = self.cold(shape.start, shape.hinted);
        let root = self.root(cold, shape.goal);
        let stub = root != LATER && cold != root;
        self.cx = Context {
            strict: around.strict,
            // A `yield` in the parameters is an error, also in those of a generator.
            generator: false,
            returns: true,
            new_target: true,
            super_property: shape.method,
            super_call: shape.derived_constructor,
            in_loop: false,
            in_switch: false,
            cold,
            root,
            labels: self.labels.len() as u32,
            uses: 0,
            placed: 0,
        };
        let f = self.names.open_function(shape.own_name);
        let list = self.parameters()?;
        let fits = match shape.accessor {
            Accessor::No => true,
            Accessor::Get => list.count == 0 && !list.more,
            Accessor::Set => list.count == 1 && !list.more,
        };
        if !fits || (list.repeats && (shape.method || self.cx.strict)) {
            return self.fail(Reason::Parameters);
        }
        self.names.open_body();
        // The facts are of the body alone: oxc reads the parameters.
        self.cx.uses = 0;
        self.cx.generator = shape.generator;
        if stub {
            self.cx.root = LATER;
        }
        let node = self.open_node(shape.start, self.lx.start, false);
        self.nodes[node as usize].placed = around.placed > shape.start;
        self.expect(T::LBrace)?;
        if let Some(keep_to) = self.function_statements(list.simple, list.repeats)? {
            self.nodes[node as usize].keep_to = keep_to;
        }
        self.close_node(node, f, self.lx.end(), stub || shape.goal)?;
        self.cx = around;
        self.lx.next();
        Ok(node)
    }

    /// The directives and statements of a function body, up to its `}`. With a `"use strict"`
    /// directive: the end of the directives.
    pub(super) fn function_statements(&mut self, simple: bool, repeats: bool) -> Gram<Option<u32>> {
        let directives = self.directives()?;
        if directives.use_strict && (!simple || repeats) {
            return self.fail(Reason::Parameters);
        }
        self.statements(T::RBrace, Place::Top)?;
        Ok(directives.use_strict.then_some(directives.end))
    }

    /// A class, from the `class` token to after its `}`.
    pub(super) fn class(&mut self, declaration: bool) -> Gram {
        let around_step = self.enter()?;
        let strict = core::mem::replace(&mut self.cx.strict, true);
        let start = self.lx.start;
        self.lx.next();
        let mut name = None;
        if self.lx.kind == T::Ident {
            let id = self.intern()?;
            if declaration {
                self.declare(id, Kind::Lexical)?;
            }
            name = Some(id);
            self.lx.next();
        } else if declaration {
            return self.unexpected();
        }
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
        self.expect(T::LBrace)?;
        let mut constructor = None;
        while self.lx.kind != T::RBrace {
            if self.lx.kind == T::Semi {
                self.lx.next();
            } else {
                self.class_element(derived, start == self.goal, &mut constructor)?;
            }
        }
        self.classes.push(ClassNode {
            start,
            end: self.lx.end(),
            constructor,
            placed: self.cx.placed > start,
        });
        let closed = self.names.close(around);
        self.named(closed)?;
        self.cx.strict = strict;
        self.lx.next();
        self.leave(around_step)
    }

    /// A method, an accessor or the constructor of a class. `goal`: the pass is for the compile of
    /// that constructor. `constructor`: its node.
    fn class_element(&mut self, derived: bool, goal: bool, constructor: &mut Option<u32>) -> Gram {
        let mut start = self.lx.start;
        let mut is_static = false;
        // The word that is the name of the element after all: `static() {}`, `get() {}`.
        let mut named = false;
        if self.lx.kind == T::Static {
            self.lx.next();
            match self.lx.kind {
                T::LParen => named = true,
                T::LBrace => return self.fail(Reason::StaticBlock),
                _ => (is_static, start) = (true, self.lx.start),
            }
        }
        let mut accessor = Accessor::No;
        let generator = !named && self.star();
        if !named && !generator {
            let word = match self.lx.kind {
                T::Ident => self.lx.text(),
                T::Async => b"async",
                _ => b"",
            };
            if matches!(word, b"get" | b"set" | b"async") {
                self.lx.next();
                named = self.lx.kind == T::LParen;
                if !named {
                    accessor = match word {
                        b"get" => Accessor::Get,
                        b"set" => Accessor::Set,
                        _ => return self.fail(Reason::Async),
                    };
                    if matches!(self.lx.kind, T::Assign | T::Semi | T::RBrace) {
                        return self.fail(Reason::ClassField);
                    }
                }
            }
        }
        let mut is_constructor = false;
        if !named {
            let name = match self.lx.kind {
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
            is_constructor = !is_static && name == b"constructor";
            if is_static && name == b"prototype" {
                return self.fail(Reason::ClassElement);
            }
            self.property_key()?;
        }
        if self.lx.kind != T::LParen {
            return self.fail(Reason::ClassField);
        }
        if is_constructor {
            let plain = accessor == Accessor::No && !generator;
            if !plain || constructor.is_some() {
                return self.fail(Reason::ClassElement);
            }
        }
        let node = self.function(Shape {
            start,
            goal: start == self.goal || (goal && is_constructor),
            generator,
            accessor,
            method: true,
            derived_constructor: is_constructor && derived,
            own_name: None,
            hinted: false,
        })?;
        if is_constructor {
            *constructor = Some(node);
        }
        Ok(())
    }
}
