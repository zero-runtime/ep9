//! The statement, function and class rules of the recognizer.

use super::class::ClassForm;
use super::lex::T;
use super::module::Code;
use super::names::ARGUMENTS as ARGUMENTS_NAME;
use super::{Context, Gram, LATER, Label, NameId, Parser, Reason};

/// Where a declaration stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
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
pub(super) enum Kind {
    /// `var`, and a function declaration at the top of a body.
    Var,
    /// `let`, `const` and a catch parameter.
    Lexical,
    /// A plain function declaration in a block of sloppy code.
    BlockFunction,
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
    pub(super) is_async: bool,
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
pub(super) struct Directives {
    use_strict: bool,
    /// The end of the last one (only with one at least).
    end: u32,
}

impl<const FILE: bool> Parser<'_, FILE> {
    pub(super) fn program(&mut self) -> Gram {
        if self.code == Code::Module {
            return self.module();
        }
        self.lx.next();
        self.directives()?;
        self.statements(T::End, Place::Top)?;
        let closed = self.names.close_program();
        self.named(closed)
    }

    /// The string statements at the start of a program or a body. A `"use strict"` makes the code
    /// strict from the next statement on: that one can start with a string too and hold functions,
    /// as in `'use strict'; 'a' + function (b, b) {}`.
    pub(super) fn directives(&mut self) -> Gram<Directives> {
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
    pub(super) fn statements(&mut self, end: T, place: Place) -> Gram {
        let units = self.lx.units_before();
        while self.lx.kind != end {
            self.lx.statement_starts(units);
            self.statement(place)?;
        }
        Ok(())
    }

    pub(super) fn statement(&mut self, place: Place) -> Gram {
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
            T::Function => self.function_declaration(self.lx.start, false, place)?,
            T::Async => self.async_statement(place)?,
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
                self.class(ClassForm::Declaration)?;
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
    pub(super) fn semicolon(&mut self) -> Gram {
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
            self.lx.one_unit();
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
        let units = self.lx.units_before();
        while self.lx.kind != T::RBrace {
            self.lx.statement_starts(units);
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
                self.lx.statement_starts(units);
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
            // A simple parameter does not stop the hoist of a block function (Annex B.3.4).
            if self.names.stops_a_hoist() {
                return self.fail(Reason::SloppyBlockFunction);
            }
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
            let open = core::mem::replace(&mut self.exports.open, false);
            self.assign(no_in)?;
            self.exports.open = open;
        } else if needed {
            return self.unexpected();
        }
        Ok(())
    }

    fn for_statement(&mut self) -> Gram {
        self.lx.next();
        // `for await (x of y)`.
        let awaits = self.lx.kind == T::Await && self.cx.awaits;
        if awaits {
            self.cx.placed = self.lx.start;
            self.lx.next();
        }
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
        if awaits && !(each && self.lx.kind != T::In) {
            return self.unexpected();
        }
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
        let open = core::mem::replace(&mut self.exports.open, false);
        self.property_key()?;
        self.exports.open = open;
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
    pub(super) fn binding_name(&mut self, kind: Kind) -> Gram {
        let id = self.intern()?;
        self.declare(id, kind)?;
        self.lx.next();
        Ok(())
    }

    pub(super) fn declare(&mut self, id: NameId, kind: Kind) -> Gram {
        if id <= ARGUMENTS_NAME {
            return self.fail(Reason::EvalOrArguments);
        }
        if self.exports.open {
            self.exports.add(id);
        }
        match kind {
            Kind::Var => self.names.declare_var(id),
            Kind::Lexical => {
                let declared = self.names.declare(id);
                self.named(declared)?;
            }
            Kind::BlockFunction => {
                let declared = self.names.declare(id);
                self.named(declared)?;
                self.names.declare_block_function(id);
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

    /// `async function f() {}`, or an expression.
    #[cold]
    fn async_statement(&mut self, place: Place) -> Gram {
        let (start, mark) = (self.lx.start, self.lx.mark());
        self.lx.next();
        if self.lx.kind == T::Function {
            return self.function_declaration(start, true, place);
        }
        self.lx.reset(mark);
        self.expression(false)?;
        self.semicolon()
    }

    /// From the `function` token on. The declaration starts at `start`.
    fn function_declaration(&mut self, start: u32, is_async: bool, place: Place) -> Gram {
        self.lx.next();
        let generator = self.star();
        if !matches!(self.lx.kind, T::Ident | T::Async) {
            return self.unexpected();
        }
        let kind = match place {
            Place::Top => Kind::Var,
            // Annex B.3.3 is about plain functions only.
            Place::Block if self.cx.strict || is_async || generator => Kind::Lexical,
            Place::Block => Kind::BlockFunction,
            _ => return self.fail(Reason::SloppyBlockFunction),
        };
        self.binding_name(kind)?;
        self.exports.open = false;
        self.function(Shape {
            start,
            goal: start == self.goal,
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

    /// From the `function` token on. The expression starts at `start`.
    pub(super) fn function_expression(&mut self, start: u32, is_async: bool) -> Gram {
        let (hinted, goal) = (start == self.hint, start == self.goal);
        self.lx.next();
        let generator = self.star();
        let mut own_name = None;
        if matches!(self.lx.kind, T::Ident | T::Async) {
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
            is_async,
            accessor: Accessor::No,
            method: false,
            derived_constructor: false,
            own_name,
            hinted,
        })?;
        self.hinted = hinted;
        Ok(())
    }

    pub(super) fn star(&mut self) -> bool {
        let star = self.lx.kind == T::Star;
        if star {
            self.lx.next();
        }
        star
    }

    /// The parameters and the body of a function that is no arrow function, from its `(` on. Gives
    /// its node.
    pub(super) fn function(&mut self, shape: Shape) -> Gram<u32> {
        if self.ahead.is_some()
            && let Some(node) = self.take_far(&shape)?
        {
            return Ok(node);
        }
        let around = self.cx;
        // C2 of `class.rs`.
        let private_key = self.private.used_from(shape.start);
        let cold = self.cold(shape.start, shape.hinted);
        let root = self.root(cold, shape.goal);
        let stub = root != LATER && cold != root;
        self.cx = Context {
            strict: around.strict,
            // A `yield` in the parameters is an error, also in those of a generator, and so is an
            // `await`.
            generator: false,
            awaits: false,
            returns: true,
            new_target: true,
            super_property: shape.method,
            super_call: shape.derived_constructor,
            in_loop: false,
            in_switch: false,
            cold,
            root,
            owner: shape.start,
            labels: self.labels.len() as u32,
            uses: 0,
            placed: 0,
            classes: around.classes,
            private: false,
        };
        let units = self.lx.units_before();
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
        self.cx.awaits = shape.is_async;
        if stub {
            self.cx.root = LATER;
        }
        let node = self.open_node(shape.start, self.lx.start, false);
        self.nodes[node as usize].placed = around.placed > shape.start;
        self.expect(T::LBrace)?;
        if let Some(keep_to) = self.function_statements(list.simple, list.repeats)? {
            self.nodes[node as usize].keep_to = keep_to;
        }
        // In a class the function around it can be a joined one, which is known at the end of that.
        let needed = stub || shape.goal || self.cx.classes > 0;
        self.close_node(node, f, self.lx.end(), needed)?;
        self.nodes[node as usize].joined |= private_key;
        self.cx = Context {
            private: around.private || self.cx.private,
            ..around
        };
        // Not the hint of a function literal in it.
        self.hinted = false;
        self.lx.next();
        self.lx.brackets_closed(units);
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
}
