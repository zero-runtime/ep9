//! The expression rules of the recognizer.
//!
//! An expression gives a small set of flags ([`Ex`]) in place of a tree: what the tokens after it
//! may still make of it. `{a = 1}` and `[x, {y}]` are literals until an `=` (or a for-in / of
//! head) makes them patterns, so a literal says if it can be a pattern and if it must be one.
//!
//! Arrow functions are known before their parameters are read (`lex.rs` `ArrowScan`), so names
//! in them are parameters from the start.

use super::class::ClassForm;
use super::lex::{PREC, T, TemplatePart};
use super::module::Code;
use super::names::{ARGUMENTS as ARGUMENTS_NAME, EVAL};
use super::stmt::{Accessor, Shape};
use super::{Context, Gram, HOME_OBJECT, NEW_TARGET, NameId, Parser, Reason, SUPER_CALL, THIS};
use crate::regex_check::Literals;

/// What an expression can still become.
pub(super) type Ex = u8;
/// A name that can be assigned to, also in parentheses.
const NAME: Ex = 1 << 0;
/// A member access: a target too.
const MEMBER: Ex = 1 << 1;
/// An array or object literal, not in parentheses, that is also a pattern.
const PATTERN: Ex = 1 << 2;
/// `target = value`, not in parentheses: a pattern element with its default value.
const ASSIGNED: Ex = 1 << 3;
/// It holds `{a = 1}`: an error unless it becomes a pattern.
const MUST_BE_PATTERN: Ex = 1 << 4;
/// An operand with a unary operator in front: no `**` may follow.
const UNARY: Ex = 1 << 5;
/// Any name, also `eval` and `arguments`: strict code must not `delete` it.
const REFERENCE: Ex = 1 << 6;
/// The name `eval`, also in parentheses: a call of it is a direct eval.
const EVAL_NAME: Ex = 1 << 7;

/// A plain target.
const TARGET: Ex = NAME | MEMBER;

impl<const FILE: bool> Parser<'_, FILE> {
    /// Expression: assignment expressions with commas between them.
    pub(super) fn expression(&mut self, no_in: bool) -> Gram {
        loop {
            self.assign(no_in)?;
            if self.lx.kind != T::Comma {
                return Ok(());
            }
            self.lx.next();
        }
    }

    /// AssignmentExpression, as a value.
    #[inline]
    pub(super) fn assign(&mut self, no_in: bool) -> Gram<Ex> {
        let e = self.assign_or_pattern(no_in)?;
        self.value(e)?;
        Ok(e)
    }

    /// `e` is a value: it holds nothing that only a pattern may hold.
    #[inline(always)]
    pub(super) fn value(&mut self, e: Ex) -> Gram {
        if e & MUST_BE_PATTERN != 0 {
            return self.fail(Reason::CoverInit);
        }
        Ok(())
    }

    /// The left side of a for-in / of head, before the `in` or `of`. The expression is a plain
    /// value when the bool is false.
    pub(super) fn for_head_expression(&mut self) -> Gram<bool> {
        let (start, first) = (self.lx.start, self.lx.text());
        let e = self.assign_or_pattern(true)?;
        let names_a_target = e & (TARGET | PATTERN) != 0;
        let of = self.lx.kind == T::Ident && self.lx.text() == b"of";
        // `for (async of ..` is an error, whatever stands between the two words.
        if of && first == b"async" && self.lx.prev_end == start + 5 {
            return self.fail(Reason::Async);
        }
        if names_a_target && (of || self.lx.kind == T::In) {
            return Ok(true);
        }
        self.value(e)?;
        if self.lx.kind == T::Comma {
            self.lx.next();
            self.expression(true)?;
        }
        Ok(false)
    }

    /// AssignmentExpression, or a literal that must become a pattern (the caller looks).
    fn assign_or_pattern(&mut self, no_in: bool) -> Gram<Ex> {
        let around = self.enter()?;
        let e = self.assign_step(no_in)?;
        self.leave(around)?;
        Ok(e)
    }

    #[inline(always)]
    fn assign_step(&mut self, no_in: bool) -> Gram<Ex> {
        match self.lx.kind {
            T::Ident if self.lx.arrow_follows() => {
                return self.arrow_of_one(self.lx.start, false, no_in);
            }
            T::LParen if self.arrows.is_head(&self.lx) => {
                return self.arrow_of_list(self.lx.start, false, no_in);
            }
            T::Yield if self.cx.generator => return self.yield_expression(no_in),
            T::Async => {
                if let Some(e) = self.async_arrow(no_in)? {
                    return Ok(e);
                }
            }
            _ => {}
        }
        let mut left = self.operand(0, no_in)?;
        if PREC[self.lx.kind as usize] != 0 {
            left = self.binary(left, 0, no_in)?;
        }
        match self.lx.kind {
            T::Assign => {
                if left & (TARGET | PATTERN) == 0 {
                    return self.fail(Reason::Target);
                }
                self.lx.next();
                self.assign(no_in)?;
                self.height += 1;
                Ok(ASSIGNED)
            }
            T::Question => {
                self.value(left)?;
                self.lx.next();
                self.assign(false)?;
                self.expect(T::Colon)?;
                self.assign(no_in)?;
                self.height += 1;
                Ok(0)
            }
            T::OpAssign | T::SlashAssign => {
                if left & TARGET == 0 {
                    return self.fail(Reason::Target);
                }
                self.lx.next();
                self.assign(no_in)?;
                self.height += 1;
                Ok(0)
            }
            _ => Ok(left),
        }
    }

    /// The binary operators of a precedence over `min` after the operand `left`.
    fn binary(&mut self, mut left: Ex, min: u8, no_in: bool) -> Gram<Ex> {
        // The last operator here that is `??`, `||` or `&&`.
        let mut logical = T::Bad;
        loop {
            let op = self.lx.kind;
            let prec = PREC[op as usize];
            if prec <= min || (op == T::In && no_in) {
                return Ok(left);
            }
            self.value(left)?;
            // `**` binds to the right, and nothing binds stronger: its right side goes on with
            // the next `**` at once.
            let mut stop = prec;
            if op == T::Power {
                if left & UNARY != 0 {
                    return self.fail(Reason::UnaryPower);
                }
                stop -= 1;
            } else if prec <= PREC[T::AndAnd as usize] {
                // `??` stands beside `||` and `&&` only with parentheses. Its right side stops
                // at a `&&`, so that this loop sees it.
                let coalesce = op == T::Nullish;
                if logical != T::Bad && coalesce != (logical == T::Nullish) {
                    return self.fail(Reason::Nullish);
                }
                logical = op;
                stop = if coalesce {
                    PREC[T::AndAnd as usize]
                } else {
                    stop
                };
            }
            self.lx.next();
            let mut right = self.operand(stop, no_in)?;
            if PREC[self.lx.kind as usize] > stop {
                let around = self.enter()?;
                right = self.binary(right, stop, no_in)?;
                self.leave(around)?;
            }
            self.value(right)?;
            self.height += 1;
            left = 0;
        }
    }

    /// An operand of an operator with the precedence `min`: a unary expression, or `#x` before `in`.
    #[inline(always)]
    fn operand(&mut self, min: u8, no_in: bool) -> Gram<Ex> {
        if self.lx.kind == T::Private {
            return self.private_operand(min, no_in);
        }
        self.unary()
    }

    #[cold]
    fn private_operand(&mut self, min: u8, no_in: bool) -> Gram<Ex> {
        self.private_use()?;
        if self.lx.kind != T::In || no_in || min >= PREC[T::In as usize] {
            return self.fail(Reason::PrivateName);
        }
        Ok(0)
    }

    fn unary(&mut self) -> Gram<Ex> {
        match self.lx.kind {
            T::Not | T::Tilde | T::Plus | T::Minus | T::Typeof | T::Void | T::Delete => {
                let deletes = self.lx.kind == T::Delete;
                let private = self.private.count;
                let around = self.enter()?;
                self.lx.next();
                self.hint = self.lx.start;
                let e = self.unary()?;
                self.value(e)?;
                if deletes && e & REFERENCE != 0 {
                    return self.fail(Reason::DeleteName);
                }
                // `delete a.#x` is an error.
                if deletes && self.private.count != private {
                    return self.fail(Reason::PrivateName);
                }
                self.leave(around)?;
                Ok(UNARY)
            }
            T::Await if self.cx.awaits => {
                let around = self.enter()?;
                self.cx.placed = self.lx.start;
                self.lx.next();
                let e = self.unary()?;
                self.value(e)?;
                self.leave(around)?;
                Ok(UNARY)
            }
            T::PlusPlus | T::MinusMinus => {
                let around = self.enter()?;
                self.lx.next();
                let e = self.unary()?;
                if e & TARGET == 0 {
                    return self.fail(Reason::Target);
                }
                self.leave(around)?;
                Ok(0)
            }
            _ => {
                let e = self.call_or_member()?;
                if matches!(self.lx.kind, T::PlusPlus | T::MinusMinus) && !self.lx.nl {
                    if e & TARGET == 0 {
                        return self.fail(Reason::Target);
                    }
                    self.lx.next();
                    self.height += 1;
                    return Ok(0);
                }
                Ok(e)
            }
        }
    }

    /// LeftHandSideExpression: a primary expression, then members, calls and templates.
    pub(super) fn call_or_member(&mut self) -> Gram<Ex> {
        self.hinted = false;
        let mut e = match self.lx.kind {
            T::Ident => self.name()?,
            T::New => {
                let e = self.new_expression()?;
                // `new a?.b`: an optional chain starts at a call or a member.
                if self.lx.kind == T::OptionalDot && self.bare_new {
                    return self.fail(Reason::OptionalChain);
                }
                e
            }
            T::Super => self.super_expression(true)?,
            _ => self.primary()?,
        };
        let mut hinted = self.hinted;
        // After a `?.` nothing is a target, and no template may follow.
        let mut chain = false;
        loop {
            let now = match self.lx.kind {
                T::Dot | T::LBracket => {
                    self.value(e)?;
                    self.member()?;
                    if chain { 0 } else { MEMBER }
                }
                T::LParen => {
                    self.value(e)?;
                    self.arguments(core::mem::take(&mut hinted))?;
                    0
                }
                T::Template if chain => return self.fail(Reason::OptionalChain),
                T::Template => {
                    self.value(e)?;
                    self.template()?;
                    0
                }
                T::OptionalDot => {
                    self.value(e)?;
                    chain = true;
                    self.optional()?;
                    0
                }
                _ => {
                    // For a `)` around it.
                    self.hinted = hinted;
                    return Ok(e);
                }
            };
            e = now;
            self.height += 1;
        }
    }

    /// `.name` or `[expression]`.
    #[inline(always)]
    fn member(&mut self) -> Gram {
        if self.lx.kind == T::Dot {
            self.lx.next_name();
            if self.lx.kind != T::Ident {
                if self.lx.kind == T::Private {
                    return self.private_use();
                }
                return self.unexpected();
            }
            self.lx.next();
            return Ok(());
        }
        self.lx.next();
        self.expression(false)?;
        self.expect(T::RBracket)
    }

    /// `?.name`, `?.[expression]` or `?.( .. )`.
    fn optional(&mut self) -> Gram {
        self.lx.next_name();
        match self.lx.kind {
            T::Ident => {
                self.lx.next();
                Ok(())
            }
            T::LBracket => self.member(),
            T::LParen => self.arguments(false),
            T::Private => self.private_use(),
            _ => self.unexpected(),
        }
    }

    /// `( .. )` of a call. `hinted`: a function literal in it is probably called at once, as in
    /// `(function (f) { f(); })(function () { .. })`.
    fn arguments(&mut self, hinted: bool) -> Gram {
        let units = self.lx.units_before();
        self.lx.next();
        while self.lx.kind != T::RParen {
            if self.lx.kind == T::Ellipsis {
                self.lx.next();
            }
            if hinted {
                self.hint = self.lx.start;
            }
            self.assign(false)?;
            if self.lx.kind != T::Comma {
                break;
            }
            self.lx.next();
            self.lx.element_starts(units);
        }
        self.expect(T::RParen)?;
        self.lx.brackets_closed(units);
        Ok(())
    }

    /// `new.target`, or `new` with its member expression and arguments.
    fn new_expression(&mut self) -> Gram<Ex> {
        let around = self.enter()?;
        self.lx.next();
        if self.lx.kind == T::Dot {
            self.lx.next();
            if self.lx.kind != T::Ident || self.lx.text() != b"target" {
                return self.unexpected();
            }
            if !self.cx.new_target {
                return self.fail(Reason::NewTarget);
            }
            self.cx.uses |= NEW_TARGET;
            self.cx.placed = self.lx.start;
            self.lx.next();
            self.leave(around)?;
            self.bare_new = false;
            return Ok(0);
        }
        let e = match self.lx.kind {
            T::Ident => self.name()?,
            T::New => self.new_expression()?,
            T::Super => self.super_expression(false)?,
            // `new import(a)` is an error.
            T::Import => return self.unexpected(),
            _ => self.primary()?,
        };
        self.value(e)?;
        let mut bare = true;
        loop {
            match self.lx.kind {
                T::Dot | T::LBracket => self.member()?,
                T::Template => self.template()?,
                T::LParen => {
                    self.arguments(false)?;
                    bare = false;
                    break;
                }
                _ => break,
            }
            self.height += 1;
        }
        self.leave(around)?;
        self.bare_new = bare;
        Ok(0)
    }

    /// `super.x`, `super[x]`, or (`may_call`) `super(..)`.
    fn super_expression(&mut self, may_call: bool) -> Gram<Ex> {
        self.cx.placed = self.lx.start;
        self.lx.next();
        match self.lx.kind {
            T::Dot | T::LBracket if self.cx.super_property => {
                self.cx.uses |= HOME_OBJECT | THIS;
                let private = self.private.count;
                let named = self.lx.kind == T::Dot;
                self.member()?;
                if named && self.private.count != private {
                    // `super.#x`.
                    return self.fail(Reason::PrivateName);
                }
                Ok(MEMBER)
            }
            T::LParen if may_call && self.cx.super_call => {
                self.cx.uses |= SUPER_CALL | NEW_TARGET | THIS;
                self.arguments(false)?;
                Ok(0)
            }
            _ => self.fail(Reason::Super),
        }
    }

    /// The id of the current token, a name.
    #[inline(always)]
    pub(super) fn intern(&mut self) -> Gram<NameId> {
        let r = self.names.intern(self.lx.start, self.lx.end());
        self.named(r)
    }

    /// An identifier reference.
    #[inline(always)]
    fn name(&mut self) -> Gram<Ex> {
        let start = self.lx.start;
        let id = self.intern()?;
        self.names.reference(id);
        self.lx.next();
        if id <= ARGUMENTS_NAME {
            return self.eval_or_arguments(id, start);
        }
        Ok(NAME | REFERENCE)
    }

    /// A reference to `eval` or `arguments`: no target, and `eval` is not called. `(eval)(x)` is
    /// a direct eval too ([`Parser::parentheses`]); `(0, eval)(x)` and `f(eval)` are none.
    #[cold]
    fn eval_or_arguments(&mut self, id: NameId, start: u32) -> Gram<Ex> {
        self.names.found_at(id, start);
        if id != EVAL {
            return Ok(REFERENCE);
        }
        if self.lx.kind == T::LParen {
            return self.fail(Reason::DirectEval);
        }
        Ok(REFERENCE | EVAL_NAME)
    }

    fn primary(&mut self) -> Gram<Ex> {
        match self.lx.kind {
            T::Number | T::Str | T::Null | T::True | T::False => self.lx.next(),
            T::This => {
                self.cx.uses |= THIS;
                self.lx.next();
            }
            T::LParen => return self.parentheses(),
            T::LBrace => return self.object(),
            T::LBracket => return self.array(),
            T::Function => self.function_expression(self.lx.start, false)?,
            T::Class => self.class(ClassForm::Expression)?,
            T::Async => return self.async_primary(),
            T::Import => return self.dynamic_import(),
            T::Slash | T::SlashAssign => self.regex()?,
            T::Template => self.template()?,
            _ => return self.unexpected(),
        }
        Ok(0)
    }

    /// `( expression )`: no arrow parameters (see [`Parser::assign_step`]).
    fn parentheses(&mut self) -> Gram<Ex> {
        let units = self.lx.units_before();
        self.lx.next();
        self.hint = self.lx.start;
        let mut e = self.assign(false)?;
        if self.lx.kind == T::Comma {
            self.lx.next();
            self.expression(false)?;
            e = 0;
        }
        self.expect(T::RParen)?;
        self.lx.brackets_closed(units);
        if e & EVAL_NAME != 0 && self.lx.kind == T::LParen {
            return self.fail(Reason::DirectEval);
        }
        Ok(e & (TARGET | REFERENCE | EVAL_NAME))
    }

    /// The parts of a template literal, holes and all.
    fn template(&mut self) -> Gram {
        loop {
            match self.lx.template_part() {
                TemplatePart::Tail => break,
                TemplatePart::Hole => {
                    self.lx.one_unit();
                    self.lx.next();
                    self.expression(false)?;
                    // Nothing after the `}` is read yet: the characters go on there.
                    if self.lx.kind != T::RBrace {
                        return self.unexpected();
                    }
                }
                TemplatePart::Bad => return self.unexpected(),
            }
        }
        self.lx.next();
        Ok(())
    }

    fn regex(&mut self) -> Gram {
        if !self.lx.regex() {
            return self.unexpected();
        }
        if self.literals == Literals::Unknown {
            let arena = self.arena.get_or_insert_default();
            self.regexes += 1;
            if self.regexes.is_multiple_of(64) {
                arena.reset();
            }
            let (start, end) = (self.lx.start, self.lx.end());
            if !crate::regex_check::check_one(arena, self.text, start, end, super::MAX_NEST) {
                return self.fail(Reason::Regex);
            }
        }
        self.lx.next();
        Ok(())
    }

    fn array(&mut self) -> Gram<Ex> {
        let units = self.lx.units_before();
        self.lx.next();
        let (mut pattern, mut must) = (true, 0);
        loop {
            match self.lx.kind {
                T::RBracket => break,
                T::Comma => {
                    self.lx.next();
                    continue;
                }
                T::Ellipsis => {
                    self.lx.next();
                    let e = self.assign_or_pattern(false)?;
                    must |= e & MUST_BE_PATTERN;
                    // A rest element has no default value and is the last one.
                    pattern &= e & (TARGET | PATTERN) != 0 && self.lx.kind == T::RBracket;
                }
                _ => {
                    let e = self.assign_or_pattern(false)?;
                    must |= e & MUST_BE_PATTERN;
                    pattern &= e & (TARGET | PATTERN | ASSIGNED) != 0;
                }
            }
            if self.lx.kind != T::Comma {
                break;
            }
            self.lx.next();
            self.element_starts(units)?;
        }
        self.expect(T::RBracket)?;
        self.lx.brackets_closed(units);
        self.literal(pattern, must)
    }

    fn literal(&mut self, pattern: bool, must: Ex) -> Gram<Ex> {
        if pattern {
            return Ok(PATTERN | must);
        }
        self.value(must)?;
        Ok(0)
    }

    fn object(&mut self) -> Gram<Ex> {
        let units = self.lx.units_before();
        self.lx.next();
        let (mut pattern, mut must, mut proto) = (true, 0, false);
        while self.lx.kind != T::RBrace {
            match self.lx.kind {
                T::Ellipsis => {
                    self.lx.next();
                    let e = self.assign_or_pattern(false)?;
                    must |= e & MUST_BE_PATTERN;
                    pattern &= e & TARGET != 0 && self.lx.kind == T::RBrace;
                }
                T::Star => {
                    let start = self.lx.start;
                    self.lx.next();
                    self.property_key()?;
                    self.method(start, true, false, Accessor::No)?;
                    pattern = false;
                }
                _ => {
                    let e = self.property(&mut proto)?;
                    must |= e & MUST_BE_PATTERN;
                    pattern &= e & PATTERN != 0;
                }
            }
            if self.lx.kind != T::Comma {
                break;
            }
            self.lx.next();
            self.element_starts(units)?;
        }
        self.expect(T::RBrace)?;
        self.lx.brackets_closed(units);
        self.literal(pattern, must)
    }

    /// `name`, `name = value`, `key: value`, a method or an accessor. [`PATTERN`]: also a
    /// property of a pattern.
    fn property(&mut self, proto: &mut bool) -> Gram<Ex> {
        let (kind, start, end) = (self.lx.kind, self.lx.start, self.lx.end());
        if kind == T::Ident && matches!(self.lx.text(), b"get" | b"set") {
            let accessor = if self.lx.text() == b"get" {
                Accessor::Get
            } else {
                Accessor::Set
            };
            self.lx.next();
            if !matches!(
                self.lx.kind,
                T::Comma | T::RBrace | T::Colon | T::LParen | T::Assign
            ) {
                self.property_key()?;
                self.method(start, false, false, accessor)?;
                return Ok(0);
            }
        } else {
            if kind == T::Async {
                // `async() {}` is plain; anything else is an async method.
                self.lx.next();
                if self.lx.kind != T::LParen {
                    let generator = self.star();
                    self.property_key()?;
                    self.method(start, generator, true, Accessor::No)?;
                    return Ok(0);
                }
            } else {
                let is_proto = self.property_key()?;
                if is_proto && self.lx.kind == T::Colon && core::mem::replace(proto, true) {
                    return self.fail(Reason::DuplicateProto);
                }
            }
        }
        match self.lx.kind {
            T::Colon => {
                self.lx.next();
                let e = self.assign_or_pattern(false)?;
                let pattern = e & (TARGET | PATTERN | ASSIGNED) != 0;
                Ok(e & MUST_BE_PATTERN | if pattern { PATTERN } else { 0 })
            }
            T::LParen => {
                self.method(start, false, false, Accessor::No)?;
                Ok(0)
            }
            T::Comma | T::RBrace | T::Assign if kind == T::Ident => {
                let r = self.names.intern(start, end);
                let id = self.named(r)?;
                self.names.reference(id);
                let mut e = PATTERN;
                if id <= ARGUMENTS_NAME {
                    self.names.found_at(id, start);
                    e = 0;
                }
                if self.lx.kind == T::Assign {
                    self.lx.next();
                    self.assign(false)?;
                    e |= MUST_BE_PATTERN;
                }
                Ok(e)
            }
            _ => self.unexpected(),
        }
    }

    /// A property name, computed or not. True: it can be `__proto__`.
    pub(super) fn property_key(&mut self) -> Gram<bool> {
        let mut proto = false;
        match self.lx.kind {
            T::LBracket => {
                self.lx.next();
                self.assign(false)?;
                if self.lx.kind != T::RBracket {
                    return self.unexpected();
                }
            }
            T::Str => {
                let raw = self.lx.text();
                proto = super::lex::string_is(&raw[1..raw.len() - 1], b"__proto__");
            }
            T::Number => {}
            kind if kind.is_word() => proto = self.lx.text() == b"__proto__",
            _ => return self.unexpected(),
        }
        self.lx.next();
        Ok(proto)
    }

    /// The parameters and the body of a method of an object literal.
    fn method(&mut self, start: u32, generator: bool, is_async: bool, accessor: Accessor) -> Gram {
        self.function(Shape {
            start,
            goal: start == self.goal,
            generator,
            is_async,
            accessor,
            method: true,
            derived_constructor: false,
            own_name: None,
            hinted: false,
        })?;
        Ok(())
    }

    fn yield_expression(&mut self, no_in: bool) -> Gram<Ex> {
        self.cx.placed = self.lx.start;
        self.lx.next();
        if self.lx.nl
            || matches!(
                self.lx.kind,
                T::RParen
                    | T::RBracket
                    | T::RBrace
                    | T::Comma
                    | T::Semi
                    | T::Colon
                    | T::In
                    | T::End
            )
        {
            return Ok(0);
        }
        if self.lx.kind == T::Star {
            self.lx.next();
        }
        self.assign(no_in)?;
        Ok(0)
    }

    /// The current token is `async`. An async arrow function, or `None`: the token is as before.
    #[cold]
    fn async_arrow(&mut self, no_in: bool) -> Gram<Option<Ex>> {
        let (start, mark) = (self.lx.start, self.lx.mark());
        // No line end stands between the two (`T::Async`).
        self.lx.next();
        match self.lx.kind {
            T::Ident if self.lx.arrow_follows() => self.arrow_of_one(start, true, no_in).map(Some),
            T::LParen if self.arrows.is_head(&self.lx) => {
                self.arrow_of_list(start, true, no_in).map(Some)
            }
            _ => {
                self.lx.reset(mark);
                Ok(None)
            }
        }
    }

    /// `async function`, or the name `async` where an operand can end.
    #[cold]
    fn async_primary(&mut self) -> Gram<Ex> {
        let (start, end) = (self.lx.start, self.lx.end());
        self.lx.next();
        match self.lx.kind {
            T::Function => {
                self.function_expression(start, true)?;
                Ok(0)
            }
            // What may follow a name is for the caller.
            _ => {
                let r = self.names.intern(start, end);
                let id = self.named(r)?;
                self.names.reference(id);
                Ok(NAME | REFERENCE)
            }
        }
    }

    /// `import(specifier)`, `import(specifier, options)`.
    #[cold]
    fn dynamic_import(&mut self) -> Gram<Ex> {
        self.lx.next();
        if self.lx.kind == T::Dot && self.code != Code::Script {
            self.lx.next_name();
            if self.lx.kind != T::Ident || self.lx.text() != b"meta" {
                return self.fail(Reason::ModuleSyntax);
            }
            self.lx.next();
            return Ok(0);
        }
        if self.lx.kind != T::LParen {
            return self.fail(Reason::ModuleSyntax);
        }
        self.lx.next();
        self.assign(false)?;
        if self.lx.kind == T::Comma {
            self.lx.next();
            if self.lx.kind != T::RParen {
                self.assign(false)?;
                if self.lx.kind == T::Comma {
                    self.lx.next();
                }
            }
        }
        self.expect(T::RParen)?;
        Ok(0)
    }

    /// `x => ..`, or `async x => ..`: the function starts at `start`.
    fn arrow_of_one(&mut self, start: u32, is_async: bool, no_in: bool) -> Gram<Ex> {
        let around = self.cx;
        let f = self.names.open_function(None);
        let node = self.arrow_context(start);
        let id = self.intern()?;
        if id <= ARGUMENTS_NAME {
            return self.fail(Reason::EvalOrArguments);
        }
        self.names.declare_parameter(id);
        self.lx.next();
        self.arrow_body(node, around, f, (true, is_async), no_in)
    }

    /// `(..) => ..`, or `async (..) => ..`: the function starts at `start`.
    fn arrow_of_list(&mut self, start: u32, is_async: bool, no_in: bool) -> Gram<Ex> {
        let around = self.cx;
        let f = self.names.open_function(None);
        let node = self.arrow_context(start);
        let list = self.parameters()?;
        if list.repeats {
            return self.fail(Reason::Parameters);
        }
        self.arrow_body(node, around, f, (list.simple, is_async), no_in)
    }

    /// An arrow function keeps `this`, `super`, `new.target` and `arguments` of the function
    /// around it. Gives its node.
    fn arrow_context(&mut self, start: u32) -> u32 {
        let cold = self.cold(start, start == self.hint);
        self.cx = Context {
            private: false,
            cold,
            root: self.root(cold, start == self.goal),
            generator: false,
            // An `await` in the parameters is an error, also in those of an async function.
            awaits: false,
            returns: true,
            in_loop: false,
            in_switch: false,
            labels: self.labels.len() as u32,
            ..self.cx
        };
        self.open_node(start, start, true)
    }

    fn arrow_body(
        &mut self,
        node: u32,
        around: Context,
        f: super::names::Function,
        (simple, is_async): (bool, bool),
        no_in: bool,
    ) -> Gram<Ex> {
        if self.lx.kind != T::Arrow || self.lx.nl {
            return self.unexpected();
        }
        self.lx.next();
        self.names.open_body();
        self.cx.awaits = is_async;
        if self.lx.kind == T::LBrace {
            let units = self.lx.units_before();
            self.lx.next();
            self.function_statements(simple, false)?;
            self.lx.next();
            self.lx.brackets_closed(units);
        } else {
            self.assign(no_in)?;
        }
        // The code around an arrow function compiles it, so only its own compile needs its names.
        let needed = self.nodes[node as usize].start == self.goal;
        self.close_node(node, f, self.lx.prev_end, needed)?;
        self.cx = Context {
            uses: self.cx.uses,
            placed: self.cx.placed,
            private: around.private || self.cx.private,
            ..around
        };
        Ok(0)
    }
}
