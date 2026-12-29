//! ToPropertyKey once for a computed member target that is read and then written: `o[k] op= v`,
//! `o[k] &&= v` (and `||=`, `??=`), `o[k]++` and the other update forms. GetValue converts the
//! key and keeps the result in the reference (ECMA-262 §6.2.5.5 GetValue step 3.c), so the
//! PutValue that follows uses that key and does not convert it again. An object key runs its
//! `toString` (or `valueOf`, or `@@toPrimitive`) once (test262 S11.13.2_A7.*_T4,
//! S11.3.1_A6_T3 and the other update forms, staging/sm `property-reference-self-assignment.js`).
//!
//! `GetKeyedProperty` and `SetKeyedProperty` each convert the key they get. So the key is
//! converted before the read, and only when it is an object (ToPropertyKey of a primitive runs
//! no code, so a Smi key stays a Smi and keeps the fast element paths). A null or undefined
//! base throws first (GetValue step 3.a, ToObject), with no conversion:
//!
//! ```text
//!           Ldar r_key; JumpIfJSReceiver L_object; Jump L_done
//! L_object: Ldar r_obj; JumpIfUndefinedOrNull L_done
//!           Ldar r_key; ToName; Star r_key
//! L_done:   ... GetKeyedProperty r_obj ... SetKeyedProperty r_obj, r_key
//! ```
//!
//! The check is left out when the key is never an object:
//!
//! | Key | Why |
//! |---|---|
//! | [`always_primitive`]: a literal (not a regular expression), a template, a unary, update or binary operator, an arithmetic compound assignment, and `,` `?:` `&&` `\|\|` `??` `=` of such parts | the value of the operator is a primitive |
//! | a `var`, `let` or `const` in a register that this function sets only to such values, and that does not start with a value: not a body `var` that starts with its parameter's value (split scope, `Binding::init_from`), not `var arguments` (the arguments object) | a register local has no closure, no eval and no `with` that could write it ([`BindingLocation::Register`]) |
//!
//! The second form needs a scan of the function: every write of the name ([`ObjectNames`]). It
//! runs once per function, at the first target that needs it. The scan works on names, not on
//! bindings: a name that any write in the function (or in a class body or default value in it)
//! may set to an object counts for every binding of that name. That misses some keys, never the
//! reverse. It does not enter nested functions, because they cannot write a register local.
//!
//! JSC converts the key with `op_to_property_key_or_number` after a RequireObjectCoercible;
//! SpiderMonkey with `JSOp::ToPropertyKey`. V8 (node v26.14.0) converts twice.
//!
//! The same scan tells [`FnGen::primitive_without_code`] that a value runs no JS code (an
//! operator on such register locals and literals), for the strict store to a name that no
//! scope declares (`lookup.rs` `resolve_unresolvable`).
//!
//! Callers: `expr.rs` (`get_prepared`, for `assignment` and `update`; `assignment`).

use ep9_bytecode::Register;
use ep9_bytecode::intern::HashKeys;
use ep9_mem::{Arena, hashbrown::HashSet};
use oxc_ast::ast::{
    ArrowFunctionExpression, AssignmentExpression, AssignmentOperator, AssignmentTarget,
    BinaryOperator, BindingPattern, CatchParameter, Class, Expression, ForInStatement,
    ForOfStatement, ForStatementLeft, Function, IdentifierReference, MemberExpression, Program,
    SimpleAssignmentTarget, Statement, UnaryOperator, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::ScopeFlags;
use oxc_span::{GetSpan, Span};

use super::CodegenError;
use super::func::{FnGen, Gen};
use crate::scope::{BindingKind, BindingLocation, Resolution};
use crate::{CompileError, RangeError};

fn stack_limit(source: &str, at: u32) -> Box<CodegenError> {
    Box::new(CodegenError::Compile(CompileError::Range(
        RangeError::stack_limit(source, Some(at)),
    )))
}

/// The AST of the function being generated, for the scan.
#[derive(Clone, Copy)]
pub(crate) enum KeyRoot<'a> {
    /// No scan: every key that is not [`always_primitive`] gets the check.
    None,
    /// Function 0 of a script, a module or eval code.
    Program(&'a Program<'a>),
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
    /// A synthetic function of a class (default constructor, member initializers).
    Class(&'a Class<'a>),
}

/// The value of `e` is never an object, so ToPropertyKey of it runs no code.
/// Returns `Err(offset)` when the layer-1 backstop stops the walk (`l1.rs`).
fn always_primitive(e: &Expression<'_>, depth: u32) -> Result<bool, u32> {
    if crate::l1::backstop(depth) {
        return Err(e.span().start);
    }
    let next = depth + 1;
    match e {
        Expression::NumericLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::UnaryExpression(_)
        | Expression::UpdateExpression(_)
        | Expression::BinaryExpression(_)
        | Expression::PrivateInExpression(_) => Ok(true),
        Expression::ParenthesizedExpression(p) => always_primitive(&p.expression, next),
        Expression::SequenceExpression(s) => match s.expressions.last() {
            Some(last) => always_primitive(last, next),
            None => Ok(false),
        },
        Expression::ConditionalExpression(c) => {
            Ok(always_primitive(&c.consequent, next)? && always_primitive(&c.alternate, next)?)
        }
        Expression::LogicalExpression(l) => {
            Ok(always_primitive(&l.left, next)? && always_primitive(&l.right, next)?)
        }
        Expression::AssignmentExpression(a) => match a.operator {
            AssignmentOperator::Assign => always_primitive(&a.right, next),
            // The old value may be the result.
            AssignmentOperator::LogicalOr
            | AssignmentOperator::LogicalAnd
            | AssignmentOperator::LogicalNullish => Ok(false),
            // ApplyStringOrNumericBinaryOperator gives a Number, a BigInt or a String.
            _ => Ok(true),
        },
        _ => Ok(false),
    }
}

/// The key expression of a computed member target `o[k]` (not `super[k]`: its reference
/// converts the key in `get_prepared`, expr.rs).
pub(crate) fn computed_key<'a>(t: &'a SimpleAssignmentTarget<'a>) -> Option<&'a Expression<'a>> {
    let m = match t {
        SimpleAssignmentTarget::TSAsExpression(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        SimpleAssignmentTarget::TSSatisfiesExpression(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        SimpleAssignmentTarget::TSNonNullExpression(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        SimpleAssignmentTarget::TSTypeAssertion(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        other => other.as_member_expression()?,
    };
    match m {
        MemberExpression::ComputedMemberExpression(c)
            if !matches!(c.object, Expression::Super(_)) =>
        {
            Some(&c.expression)
        }
        _ => None,
    }
}

impl<'a> FnGen<'a, '_> {
    /// GetValue's key conversion for a computed member target read before a write (module
    /// doc): converts the key in `key` once if it is an object and `obj` is not null or
    /// undefined. `key_expr` is the source of `key`.
    pub(crate) fn key_once(
        &mut self,
        obj: Register,
        key: Register,
        key_expr: &'a Expression<'a>,
    ) -> Gen {
        if !self.key_may_be_object(key_expr)? {
            return Ok(());
        }
        let (object, done) = (self.b.new_label(), self.b.new_label());
        self.b.ldar(key);
        self.b.jump_if_js_receiver(object);
        self.b.jump(done);
        self.b.bind(object);
        self.b.ldar(obj);
        self.b.jump_if_undefined_or_null(done);
        self.b.ldar(key);
        self.expr_pos(key_expr.span().start);
        self.b.to_name();
        self.b.star(key);
        self.b.bind(done);
        Ok(())
    }

    /// Evaluating `e` runs no JS code and gives a primitive: a number, string, boolean, null or
    /// BigInt literal, a register local that is never an object (the second row of the module
    /// doc table), and the template, unary (not `delete`), binary (not `in`, `instanceof`),
    /// logical, conditional and `,` forms of such parts. These operators run no code on
    /// primitives (ToPrimitive of a primitive is the value; a Symbol or a BigInt mix throws, and
    /// then nothing is stored). So no binding can come or go while `e` runs.
    pub(crate) fn primitive_without_code(&mut self, e: &'a Expression<'a>) -> Gen<bool> {
        self.primitive_without_code_at(e, 0)
    }

    fn primitive_without_code_at(&mut self, e: &'a Expression<'a>, depth: u32) -> Gen<bool> {
        if crate::l1::backstop(depth) {
            return Err(stack_limit(self.cx.source, e.span().start));
        }
        let next = depth + 1;
        match e {
            Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_) => Ok(true),
            Expression::Identifier(_) => Ok(!self.key_may_be_object(e)?),
            Expression::ParenthesizedExpression(p) => {
                self.primitive_without_code_at(&p.expression, next)
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    if !self.primitive_without_code_at(x, next)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Expression::UnaryExpression(u) => Ok(u.operator != UnaryOperator::Delete
                && self.primitive_without_code_at(&u.argument, next)?),
            Expression::BinaryExpression(b) => Ok(!matches!(
                b.operator,
                BinaryOperator::In | BinaryOperator::Instanceof
            ) && self
                .primitive_without_code_at(&b.left, next)?
                && self.primitive_without_code_at(&b.right, next)?),
            Expression::LogicalExpression(l) => Ok(self
                .primitive_without_code_at(&l.left, next)?
                && self.primitive_without_code_at(&l.right, next)?),
            Expression::ConditionalExpression(c) => Ok(self
                .primitive_without_code_at(&c.test, next)?
                && self.primitive_without_code_at(&c.consequent, next)?
                && self.primitive_without_code_at(&c.alternate, next)?),
            Expression::SequenceExpression(q) => {
                for x in &q.expressions {
                    if !self.primitive_without_code_at(x, next)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// `false` if the value of `e` is never an object (module doc table).
    fn key_may_be_object(&mut self, e: &'a Expression<'a>) -> Gen<bool> {
        if always_primitive(e, 0).map_err(|at| stack_limit(self.cx.source, at))? {
            return Ok(false);
        }
        let Expression::Identifier(id) = e.without_parentheses() else {
            return Ok(true);
        };
        let Some(r) = id.reference_id.get().and_then(|i| self.sa.reference(i)) else {
            return Ok(true);
        };
        let Resolution::Binding { binding, .. } = r.resolution else {
            return Ok(true);
        };
        let b = self.binding(binding);
        if !matches!(b.location, BindingLocation::Register(_))
            || !matches!(
                b.kind,
                BindingKind::Var | BindingKind::Let | BindingKind::Const
            )
            // FunctionDeclarationInstantiation sets these, not a write in the AST: a body `var`
            // of a split scope starts with its parameter's value (or the arguments object), and
            // `var arguments` of a simple parameter list is the arguments object.
            || b.init_from.is_some()
            || self.info.arguments == Some(binding)
        {
            return Ok(true);
        }
        let sa = self.sa;
        let name = sa.name(b.name);
        if self.object_names.is_none() {
            let scanned = ObjectNames::scan(self.key_root, self.cx.arena)
                .map_err(|at| stack_limit(self.cx.source, at))?;
            self.object_names = Some(scanned);
        }
        Ok(self
            .object_names
            .as_ref()
            .is_none_or(|n| n.all || n.names.contains(name)))
    }
}

/// The names that some write in a function may set to an object (module doc).
pub(crate) struct ObjectNames<'a, 's> {
    /// No AST to scan: every name.
    all: bool,
    names: HashSet<&'a str, HashKeys, &'s Arena>,
}

impl<'a, 's> ObjectNames<'a, 's> {
    fn scan(root: KeyRoot<'a>, arena: &'s Arena) -> Result<Self, u32> {
        if matches!(root, KeyRoot::None) {
            return Ok(Self {
                all: true,
                names: HashSet::with_hasher_in(HashKeys::default(), arena),
            });
        }
        let mut s = ObjectNamesScan {
            names: HashSet::with_hasher_in(HashKeys::default(), arena),
            depth: 0,
            stopped: None,
        };
        match root {
            KeyRoot::None => unreachable!(),
            KeyRoot::Program(p) => walk::walk_program(&mut s, p),
            KeyRoot::Function(f) => {
                walk::walk_formal_parameters(&mut s, &f.params);
                if s.stopped.is_none()
                    && let Some(body) = &f.body
                {
                    walk::walk_function_body(&mut s, body);
                }
            }
            KeyRoot::Arrow(f) => {
                walk::walk_formal_parameters(&mut s, &f.params);
                if s.stopped.is_none() {
                    walk::walk_arrow_function_body(&mut s, &f.body);
                }
            }
            KeyRoot::Class(c) => walk::walk_class(&mut s, c),
        }
        if let Some(at) = s.stopped {
            return Err(at);
        }
        Ok(Self {
            all: false,
            names: s.names,
        })
    }
}

struct ObjectNamesScan<'a, 's> {
    names: HashSet<&'a str, HashKeys, &'s Arena>,
    depth: u32,
    /// Layer-1 backstop stopped the walk at this byte offset (`l1.rs`).
    stopped: Option<u32>,
}

impl<'a, 's> ObjectNamesScan<'a, 's> {
    #[inline]
    fn enter(&mut self, span: Span) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        if crate::l1::backstop(self.depth) {
            self.stopped = Some(span.start);
            return false;
        }
        self.depth += 1;
        true
    }

    #[inline]
    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn always_primitive(&mut self, e: &Expression<'_>) -> bool {
        match always_primitive(e, self.depth) {
            Ok(v) => v,
            Err(at) => {
                self.stopped = Some(at);
                false
            }
        }
    }

    /// Every name bound or written inside `f` (a pattern or a target).
    fn all_in(&mut self, f: impl FnOnce(&mut NamesIn<'a, '_, 's>)) {
        if self.stopped.is_some() {
            return;
        }
        f(&mut NamesIn {
            names: &mut self.names,
            depth: &mut self.depth,
            stopped: &mut self.stopped,
        });
    }
}

impl<'a> Visit<'a> for ObjectNamesScan<'a, '_> {
    // Cycle points: layer-1 backstop (l1.rs).

    fn visit_expression(&mut self, it: &Expression<'a>) {
        if self.enter(it.span()) {
            walk::walk_expression(self, it);
            self.leave();
        }
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if self.enter(it.span()) {
            walk::walk_statement(self, it);
            self.leave();
        }
    }

    fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
        if self.enter(it.span()) {
            walk::walk_assignment_target(self, it);
            self.leave();
        }
    }

    fn visit_binding_pattern(&mut self, it: &BindingPattern<'a>) {
        if self.enter(it.span()) {
            walk::walk_binding_pattern(self, it);
            self.leave();
        }
    }

    /// A function declaration binds a function. A nested function cannot write a register
    /// local of this one, so its body is not scanned.
    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        if let Some(id) = &it.id {
            self.names.insert(id.name.as_str());
        }
    }

    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, it: &Class<'a>) {
        if self.stopped.is_some() {
            return;
        }
        if let Some(id) = &it.id {
            self.names.insert(id.name.as_str());
        }
        walk::walk_class(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if self.stopped.is_some() {
            return;
        }
        match &it.id {
            BindingPattern::BindingIdentifier(id) => {
                // No initializer: undefined, or a for-in key (a for-of head is marked below).
                if let Some(e) = &it.init
                    && !self.always_primitive(e)
                {
                    if self.stopped.is_some() {
                        return;
                    }
                    self.names.insert(id.name.as_str());
                }
            }
            pattern => self.all_in(|n| n.visit_binding_pattern(pattern)),
        }
        if self.stopped.is_none() {
            walk::walk_variable_declarator(self, it);
        }
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if self.stopped.is_some() {
            return;
        }
        match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                if matches!(
                    it.operator,
                    AssignmentOperator::Assign
                        | AssignmentOperator::LogicalOr
                        | AssignmentOperator::LogicalAnd
                        | AssignmentOperator::LogicalNullish
                ) && !self.always_primitive(&it.right)
                {
                    if self.stopped.is_some() {
                        return;
                    }
                    self.names.insert(id.name.as_str());
                }
            }
            target if target.as_member_expression().is_some() => {}
            target => self.all_in(|n| n.visit_assignment_target(target)),
        }
        if self.stopped.is_none() {
            walk::walk_assignment_expression(self, it);
        }
    }

    /// For-of values can be anything.
    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        if self.stopped.is_some() {
            return;
        }
        self.head(&it.left, true);
        if self.stopped.is_none() {
            walk::walk_for_of_statement(self, it);
        }
    }

    /// For-in keys are strings; a pattern head reads properties of them.
    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        if self.stopped.is_some() {
            return;
        }
        self.head(&it.left, false);
        if self.stopped.is_none() {
            walk::walk_for_in_statement(self, it);
        }
    }

    fn visit_catch_parameter(&mut self, it: &CatchParameter<'a>) {
        if self.stopped.is_some() {
            return;
        }
        self.all_in(|n| n.visit_binding_pattern(&it.pattern));
        if self.stopped.is_none() {
            walk::walk_catch_parameter(self, it);
        }
    }
}

impl<'a> ObjectNamesScan<'a, '_> {
    /// A for-in or for-of head: every name for for-of; for for-in only the names of a pattern.
    fn head(&mut self, left: &ForStatementLeft<'a>, any: bool) {
        if let ForStatementLeft::VariableDeclaration(d) = left {
            for decl in &d.declarations {
                if self.stopped.is_some() {
                    return;
                }
                if any || !matches!(decl.id, BindingPattern::BindingIdentifier(_)) {
                    self.all_in(|n| n.visit_binding_pattern(&decl.id));
                }
            }
        } else if let Some(target) = left.as_assignment_target()
            && (any || !matches!(target, AssignmentTarget::AssignmentTargetIdentifier(_)))
        {
            self.all_in(|n| n.visit_assignment_target(target));
        }
    }
}

/// Collects every identifier of a pattern or target, read or bound (a default value's names
/// too: more names, never fewer).
struct NamesIn<'a, 'n, 's> {
    names: &'n mut HashSet<&'a str, HashKeys, &'s Arena>,
    depth: &'n mut u32,
    stopped: &'n mut Option<u32>,
}

impl NamesIn<'_, '_, '_> {
    #[inline]
    fn enter(&mut self, span: Span) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        if crate::l1::backstop(*self.depth) {
            *self.stopped = Some(span.start);
            return false;
        }
        *self.depth += 1;
        true
    }

    #[inline]
    fn leave(&mut self) {
        *self.depth -= 1;
    }
}

impl<'a> Visit<'a> for NamesIn<'a, '_, '_> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if self.enter(it.span()) {
            walk::walk_expression(self, it);
            self.leave();
        }
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if self.enter(it.span()) {
            walk::walk_statement(self, it);
            self.leave();
        }
    }

    fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
        if self.enter(it.span()) {
            walk::walk_assignment_target(self, it);
            self.leave();
        }
    }

    fn visit_binding_pattern(&mut self, it: &BindingPattern<'a>) {
        if self.enter(it.span()) {
            walk::walk_binding_pattern(self, it);
            self.leave();
        }
    }

    /// As in [`ObjectNames`]: a nested function cannot write a register local of this one. A
    /// skeleton has blanks in its place, and gives the same unit only if no scan looks there.
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_binding_identifier(&mut self, it: &oxc_ast::ast::BindingIdentifier<'a>) {
        self.names.insert(it.name.as_str());
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.names.insert(it.name.as_str());
    }
}

#[cfg(test)]
mod tests {
    use ep9_bytecode::EvalContext;

    use crate::{CompileError, CompileOptions, RangeErrorKind, bytecodegen::CodegenError};

    /// Layer 1 backstop: `ObjectNames::scan`, `NamesIn`, `primitive_without_code` and
    /// `always_primitive` stop with `StackLimit` on a tight stack instead of walking past the
    /// thread's limit into the red zone (`l1.rs`).
    #[test]
    fn key_once_walks_stop_at_the_stack_limit() {
        // In every case `FnGen` hits the trigger at depth <= 2, so the stop must come from each
        // `key_once.rs` walker's own layer-1 backstop (not `FnGen::enter`).
        let cases = [
            // 1. ObjectNamesScan (walking a deep binary chain after `o[k]++`)
            format!("'use strict'; let k = 1; o[k]++; 1{};", "+1".repeat(3_000)),
            // 2. FnGen::primitive_without_code (walking a deep right-hand side of strict global `u = ...`)
            format!("'use strict'; let k = 1; u = 1{};", "+1".repeat(3_000)),
            // 3. always_primitive (called from ObjectNamesScan::visit_assignment_expression)
            format!(
                "'use strict'; let k = 1; o[k]++; k = 1{};",
                "&&1".repeat(3_000)
            ),
            // 4. NamesIn (called from ObjectNamesScan::visit_variable_declarator)
            format!(
                "'use strict'; let k = 1; o[k]++; let {}a{} = v;",
                "[".repeat(3_000),
                "]".repeat(3_000)
            ),
        ];
        for (i, src) in cases.into_iter().enumerate() {
            let stopped = crate::worker::run(crate::stack::WORKER_STACK_BYTES, move || {
                let allocator = crate::buffers::arena(src.len());
                let opts = crate::SourceOpts::script(crate::Strictness::Strict);
                let program = crate::parse(&allocator, &src, opts).expect("parses");
                let semantic = crate::semantic(&src, &program).expect("semantic");
                let fe = crate::FrontEnd {
                    source: &src.as_str().into(),
                    opts,
                    program: &program,
                    semantic: &semantic,
                };
                let sa = crate::scope::analyze(&fe).expect("scope");
                let _tight = crate::l1::LimitScope::room(32 << 10);
                crate::bytecodegen::generate(&fe, &sa, CompileOptions::default())
            })
            .expect("worker");
            assert!(
                matches!(
                    stopped,
                    Err(CodegenError::Compile(CompileError::Range(ref r)))
                        if r.kind == RangeErrorKind::StackLimit
                ),
                "case {i}: expected StackLimit under tight room, got {stopped:?}"
            );
        }
    }

    /// Short texts whose `FnGen` frame stack reaches `SMALL_ROOM` and then triggers `key_once`
    /// fall back cleanly to the worker with byte-identical output.
    #[test]
    fn key_once_caller_fallback_matches_worker() {
        let cases = [
            format!("'use strict';let k=1;(o[k]++){}", "``".repeat(6235)),
            format!(
                "'use strict';let k=1;({}a=(k=(u=k{})){}=v){}",
                "[".repeat(190),
                "&&1".repeat(500),
                "]".repeat(190),
                "``".repeat(6092)
            ),
            format!(
                "'use strict';let k=1;x={{}}\n{{}}\n/`/;{}a=o[k]++{}=v;/`/",
                "[".repeat(6474),
                "]".repeat(6474)
            ),
        ];
        let ctx = EvalContext::default();
        let o = CompileOptions::default();
        let want: Vec<_> = cases
            .iter()
            .map(|s| crate::compile_eval(s, &ctx, o))
            .collect();
        for (i, r) in want.iter().enumerate() {
            assert!(r.is_ok(), "case {i} worker compile failed: {r:?}");
        }
        let got: Vec<_> = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let low = ep9_platform::current_thread_stack_bounds()
                    .expect("bounds")
                    .low;
                crate::run_small_jobs_here(low);
                cases
                    .iter()
                    .map(|s| crate::compile_eval(s, &ctx, o))
                    .collect()
            })
            .expect("spawn")
            .join()
            .expect("no panic");
        for (i, (w, g)) in want.iter().zip(got.iter()).enumerate() {
            assert_eq!(g, w, "case {i} caller vs worker mismatch");
        }
    }
}
