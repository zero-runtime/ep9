//! Class fields, static blocks, private methods and the class constructor prologue
//! (P2-CLS-CG; C7, C8). The class context holds every private name and the synthetic
//! bindings of the scope pass (D2, `scope/collect.rs` `visit_class`):
//!
//! ```text
//! #x               field: a private name symbol (CreatePrivateName)
//! #m               method: the closure; getter: the getter (or undefined)
//! #.set-x          the setter of accessor #x (or undefined)
//! #.brand          the instance brand symbol (any instance private method or accessor)
//! #.static-brand   the static brand symbol (any static private method or accessor)
//! #.class-field-N  the key of the N-th computed field, after ToPropertyKey
//! #.late-fields    the instance initializer of a class with late fields
//! ```
//!
//! ```text
//! class definition: CreatePrivateName per #x and per brand (class.rs, at scope entry)
//!                   private methods -> their slots; computed keys -> #.class-field-N
//!                   SetClassFieldsInitializer(ctor, instance initializer)
//!                   static brand: DefineKeyedOwnProperty ctor, brand, flags 0x02
//!                   static initializer: CallProperty0(fn, ctor)
//! instance initializer (this = the new object), in this order (InitializeInstanceElements):
//!                   DefineKeyedOwnProperty this, brand, flags 0x02 (value undefined)
//!                   per field: x = v   DefineNamedOwnProperty this, "x"
//!                              [k] = v DefineKeyedOwnProperty this, key, flags 0x01 (name)
//!                              #x = v  DefineKeyedOwnProperty this, #x, flags 0x02 (add)
//! static initializer (this = the constructor): static fields and static blocks, in order
//! base ctor entry:  RunClassFieldsInitializer(ctor, this), before the parameters (§10.2.2 6.b)
//! after super():    RunClassFieldsInitializer(ctor, this)
//! ```
//!
//! Every Run/Set call is emitted only for a class that has an instance initializer, so code
//! of classes without instance elements does not change.
//!
//! **Late fields** (only from TypeScript: `ts/class.rs` C5). The constructor has markers for them,
//! because the parameter properties come first:
//!
//! ```text
//! class definition: `#.late-fields` = the initializer, and no SetClassFieldsInitializer
//! base ctor entry, `(void this)<>` after super(): the brand and each `#x` (value undefined)
//! `this<>`: CallProperty0(`#.late-fields`, this): the values, in order
//! ```
//!
//! RunClassFieldsInitializer cannot do that: for a base class it takes an object with a property as
//! done (ep9_vm `construct_ic.rs`, FIRST-FIELDS).
//!
//! Callers: `class.rs` (definition, element checks), `func.rs` (`gen_function`,
//! `gen_default_constructor`) and `expr.rs` (`super_call`).

use ep9_bytecode::{FeedbackSlotKind, Register, RuntimeId};
use oxc_ast::ast::{
    AccessorProperty, Class, ClassElement, Expression, MethodDefinition, MethodDefinitionKind,
    MethodDefinitionType, PrivateIdentifier, PropertyDefinition, PropertyDefinitionType,
    PropertyKey, StaticBlock,
};
use oxc_span::{GetSpan, Span};

use super::Job;
use super::func::{FnGen, Gen};
use super::literal::{self, Name};
use crate::scope::{
    BindingId, BindingKind, ClassInfo, FunctionId, FunctionKind, ImplicitRef, PrivateKind,
    Reference, Resolution, SYNTHETIC, ScopeId,
};

/// DefineKeyedOwnProperty flag bit 0: set the function name from the key.
pub(crate) const DEFINE_SET_NAME: u8 = 0x01;
/// DefineKeyedOwnProperty flag bit 1: a private add (TypeError if the object has the key).
pub(crate) const DEFINE_PRIVATE: u8 = 0x02;

pub(crate) const BRAND: &str = "#.brand";
pub(crate) const STATIC_BRAND: &str = "#.static-brand";
pub(crate) const SETTER: &str = "#.set-";
const FIELD_KEY: &str = "#.class-field-";

impl<'a, 's> FnGen<'a, 's> {
    // ---- Element checks (class.rs `class_constructor`) ----

    /// A field (`x = v`, `static x`, `#x`, `[k] = v`).
    pub(crate) fn check_class_field(&self, p: &'a PropertyDefinition<'a>) -> Gen {
        if let Some(d) = p.decorators.first() {
            return self.unsupported("decorators", d.span);
        }
        if p.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition {
            return self.unsupported("TypeScript declarations", p.span);
        }
        Ok(())
    }

    /// A `static { ... }` block.
    pub(crate) fn check_static_block(&self, s: &'a StaticBlock<'a>) -> Gen {
        let _ = s;
        Ok(())
    }

    /// An `accessor x` element (decorators proposal): not supported.
    pub(crate) fn check_auto_accessor(&self, p: &'a AccessorProperty<'a>) -> Gen {
        self.unsupported("class auto-accessors", p.span)
    }

    /// A method, getter or setter with a private name (`#m() {}`); `p` is its key. Async and
    /// generator forms are checked where the closure is made (`closure`).
    pub(crate) fn check_private_method(
        &self,
        m: &'a MethodDefinition<'a>,
        p: &'a PrivateIdentifier<'a>,
    ) -> Gen {
        if m.r#type == MethodDefinitionType::TSAbstractMethodDefinition {
            return self.unsupported("TypeScript declarations", p.span);
        }
        Ok(())
    }

    // ---- Class bindings ----

    /// The binding with the synthetic name `name` in class scope `scope`.
    fn class_binding(&self, scope: ScopeId, name: &str) -> Option<BindingId> {
        self.sa.class_slot(scope, name)
    }

    /// The instance (or static) brand of class scope `scope`.
    pub(crate) fn brand(&self, scope: ScopeId, is_static: bool) -> Gen<BindingId> {
        let name = if is_static { STATIC_BRAND } else { BRAND };
        self.class_binding(scope, name)
            .ok_or_else(|| super::internal(format!("no {name} in scope {}", scope.0)))
    }

    /// The setter slot `#.set-x` of the private accessor binding `accessor` (`#x`).
    pub(crate) fn setter_binding(&self, accessor: BindingId) -> Gen<BindingId> {
        let b = self.binding(accessor);
        let name = format!("{SETTER}{}", &self.sa.name(b.name)[1..]);
        self.class_binding(b.scope, &name)
            .ok_or_else(|| super::internal(format!("no {name} in scope {}", b.scope.0)))
    }

    /// The `#.class-field-N` bindings of class scope `scope`, in source order.
    pub(crate) fn computed_field_keys(&self, scope: ScopeId) -> Vec<BindingId> {
        self.sa
            .scope(scope)
            .bindings
            .iter()
            .copied()
            .filter(|&b| self.sa.name(self.binding(b).name).starts_with(FIELD_KEY))
            .collect()
    }

    /// The binding of a private name declared by element key `p`.
    fn declared_private(&self, p: &PrivateIdentifier<'_>) -> Gen<BindingId> {
        self.sa.declared_at(p.span.start).ok_or_else(|| {
            super::internal(format!("no binding for #{} at {}", p.name, p.span.start))
        })
    }

    /// The class whose constructor is `f` (its outer scope is the class scope), if it has an
    /// instance initializer.
    fn class_with_fields(&self, f: FunctionId) -> Option<(ScopeId, &'s ClassInfo)> {
        let scope = self.sa.function(f).outer_scope?;
        let class = self.sa.scope(scope).class.as_ref()?;
        class.instance_initializer.map(|_| (scope, class))
    }

    // ---- Class definition (class.rs `class`) ----

    /// CreatePrivateName for each private field name and each brand of the class, into their
    /// class context slots. Methods and accessors need no symbol: their brand is the key. A
    /// field's description is `#x`; a brand's is the class name (`""` if anonymous), which the
    /// VM puts in its error text ("Receiver must be an instance of class C").
    pub(crate) fn create_private_names(
        &mut self,
        c: &'a Class<'a>,
        scope: ScopeId,
        class_name: Option<Name<'a>>,
    ) -> Gen {
        for &b in &self.sa.scope(scope).bindings {
            let binding = self.binding(b);
            let name = self.sa.name(binding.name);
            let symbol = match binding.kind {
                BindingKind::PrivateName {
                    kind: PrivateKind::Field,
                    ..
                } => !name.starts_with(SYNTHETIC),
                BindingKind::PrivateName { .. } => name == BRAND || name == STATIC_BRAND,
                _ => false,
            };
            if !symbol {
                continue;
            }
            let at = binding.span.map_or(c.span.start, |s| s.start);
            let m = self.mark();
            let r = self.temp();
            let k = if name.starts_with(SYNTHETIC) {
                self.fn_name_const(class_name.unwrap_or(Name::Text("")))
            } else {
                self.str_const(name)
            };
            self.b.lda_constant(k).star(r);
            self.runtime_with_at(RuntimeId::CreatePrivateName, &[r], Some(at));
            self.store_binding_init(b);
            self.release(m);
        }
        Ok(())
    }

    /// A private method, getter or setter: its closure goes to its class context slot (a
    /// setter to `#.set-x`). `home` is the prototype or (static) the constructor.
    pub(crate) fn private_method_definition(
        &mut self,
        md: &'a MethodDefinition<'a>,
        p: &'a PrivateIdentifier<'a>,
        home: Register,
    ) -> Gen {
        let b = self.declared_private(p)?;
        let key = format!("#{}", p.name);
        let (name, slot) = match md.kind {
            MethodDefinitionKind::Get => (format!("get {key}"), b),
            MethodDefinitionKind::Set => (format!("set {key}"), self.setter_binding(b)?),
            _ => (key, b),
        };
        let name = self.b.text_id(&name);
        let fid = self.closure(&md.value, Some(Name::Id(name)))?;
        self.create_closure(fid);
        self.set_home_object(fid, home);
        self.store_binding_init(slot);
        Ok(())
    }

    /// The computed key of field `p`: ToPropertyKey once, at class definition, into its
    /// `#.class-field-N` slot `b`. A field with `[[Set]]` (`set_field`) keeps the value of the key as
    /// it is, as the output of tsc does: each store makes a property key of it.
    pub(crate) fn computed_field_key(
        &mut self,
        p: &'a PropertyDefinition<'a>,
        b: BindingId,
    ) -> Gen {
        match literal::property_name(&p.key, &mut self.b) {
            Some(name) => {
                let k = self.b.id_constant(name);
                self.b.lda_constant(k);
            }
            None if p.definite => match p.key.as_expression() {
                Some(key) => self.expr(key)?,
                None => self.key_to_name(&p.key)?,
            },
            None => self.key_to_name(&p.key)?,
        }
        self.store_binding_init(b);
        Ok(())
    }

    /// `[[HomeObject]]` of the closure in the accumulator (function `f`) when it uses `super`
    /// (or a direct eval may). The accumulator is kept.
    fn set_home_object(&mut self, f: FunctionId, home: Register) {
        if self.sa.function(f).home_object.is_none() {
            return;
        }
        let m = self.mark();
        let args = self.temps(2);
        self.b.star(args.get(0)).mov(home, args.get(1));
        self.runtime(RuntimeId::SetHomeObject, args);
        self.b.ldar(args.get(0));
        self.release(m);
    }

    /// The end of ClassDefinitionEvaluation (§15.7.14 steps 30-32), after the inner name:
    /// the instance initializer, the static brand, then the static initializer.
    pub(crate) fn class_definition_end(
        &mut self,
        c: &'a Class<'a>,
        info: &ClassInfo,
        scope: ScopeId,
        ctor: Register,
        proto: Register,
    ) -> Gen {
        let m = self.mark();
        if let Some(f) = info.instance_initializer {
            self.jobs.push(Job::DefaultConstructor {
                class: c,
                id: f,
                name: None,
            });
            let init = self.temp();
            self.create_closure(f);
            self.set_home_object(f, proto);
            if let Some(late) = info.late_fields {
                self.store_binding_init(late);
            } else {
                self.b.star(init);
                self.runtime_with_at(
                    RuntimeId::SetClassFieldsInitializer,
                    &[ctor, init],
                    Some(c.body.span.start),
                );
            }
        }
        if let Some(brand) = self.class_binding(scope, STATIC_BRAND) {
            let key = self.temp();
            self.load_binding_here(brand, false);
            self.b.star(key).lda_undefined();
            let s = self.slot(FeedbackSlotKind::DefineKeyedOwn);
            self.expr_pos(c.body.span.start);
            self.b
                .define_keyed_own_property(ctor, key, DEFINE_PRIVATE, s);
        }
        if let Some(f) = info.static_initializer {
            self.jobs.push(Job::DefaultConstructor {
                class: c,
                id: f,
                name: None,
            });
            let init = self.temp();
            self.create_closure(f);
            self.set_home_object(f, ctor);
            self.b.star(init);
            let s = self.slot(FeedbackSlotKind::Call);
            self.expr_pos(c.body.span.start);
            self.b.call_property0(init, ctor, s);
        }
        self.release(m);
        Ok(())
    }

    // ---- Running the instance initializer ----

    /// RunClassFieldsInitializer(F, receiver), if F's class has an instance initializer.
    /// `load_f` puts F in the accumulator. Returns whether it emitted the call. Late fields have their
    /// own markers; only the private names of a base class come here.
    fn run_fields_initializer(
        &mut self,
        f: FunctionId,
        load_f: impl FnOnce(&mut Self),
        receiver: Register,
        at: u32,
    ) -> bool {
        let Some((scope, class)) = self.class_with_fields(f) else {
            return false;
        };
        if class.late_fields.is_some() {
            if !class.derived {
                self.define_brand(scope, receiver, at);
                self.define_private_names(scope, receiver, at);
            }
            return false;
        }
        let m = self.mark();
        let args = self.temps(2);
        load_f(self);
        self.b.star(args.get(0)).mov(receiver, args.get(1));
        self.expr_pos(at);
        self.runtime(RuntimeId::RunClassFieldsInitializer, args);
        self.release(m);
        true
    }

    /// The prologue of a base class constructor: InitializeInstanceElements before the
    /// parameters are bound (ECMA-262 §10.2.2 `[[Construct]]` step 6.b runs it before
    /// OrdinaryCallEvaluateBody). Called by `gen_function` before `prologue_and_params`.
    pub(crate) fn class_constructor_prologue(&mut self) -> Gen {
        if matches!(
            self.info.kind,
            FunctionKind::ClassConstructor | FunctionKind::DefaultConstructor
        ) {
            let at = self.info.span.start;
            let _ = self.run_fields_initializer(
                self.info.id,
                |g| {
                    g.b.lda_current_function();
                },
                Register::RECEIVER,
                at,
            );
        }
        Ok(())
    }

    /// The running constructor's class has an instance initializer.
    pub(crate) fn has_instance_initializer(&self) -> bool {
        self.class_with_fields(self.info.id).is_some()
    }

    /// The default derived constructor, after `super(...args)` left `this` in `this_reg`.
    pub(crate) fn default_derived_fields(&mut self, this_reg: Register, at: u32) {
        let _ = self.run_fields_initializer(
            self.info.id,
            |g| {
                g.b.lda_current_function();
            },
            this_reg,
            at,
        );
    }

    /// After `super()` bound `this` (held in `this_reg`): InitializeInstanceElements(this, F)
    /// (ECMA-262 §13.3.7.1 step 10), F = the derived constructor (`callee`, which can be the
    /// captured `.callee` of an arrow). The accumulator holds `this` afterwards.
    pub(crate) fn fields_after_super(&mut self, callee: &Reference, this_reg: Register) -> Gen {
        let Resolution::Binding { binding, .. } = callee.resolution else {
            return Err(super::internal("super() without a callee binding"));
        };
        let f = self.sa.scope(self.binding(binding).scope).function;
        let at = callee.span.start;
        if self.run_fields_initializer(f, |g| g.load_ref(callee, false), this_reg, at) {
            self.b.ldar(this_reg);
        }
        Ok(())
    }

    /// The slot `#.late-fields` of the class around a marker of late fields, and its contexts out.
    fn late_fields(&self, at: Span) -> Gen<(BindingId, u32)> {
        match self.implicit(at.start, ImplicitRef::Private)?.resolution {
            Resolution::Binding { binding, hops, .. } => Ok((binding, hops)),
            _ => Err(super::internal("late fields outside a class")),
        }
    }

    /// The marker `this<>`: the late fields run on `this`.
    #[cold]
    pub(crate) fn run_late_fields(&mut self, at: Span, this: &'a Expression<'a>) -> Gen {
        let (late, hops) = self.late_fields(at)?;
        let m = self.mark();
        let (init, object) = (self.temp(), self.temp());
        self.load_binding_raw(late, hops, false);
        self.b.star(init);
        self.expr(this)?;
        self.b.star(object);
        let s = self.slot(FeedbackSlotKind::Call);
        self.expr_pos(at.start);
        self.b.call_property0(init, object, s);
        self.release(m);
        Ok(())
    }

    /// The marker `(void this)<>`: `this` gets the private names of a class with late fields.
    #[cold]
    pub(crate) fn late_private_names(&mut self, at: Span, this: &'a Expression<'a>) -> Gen {
        let (late, _) = self.late_fields(at)?;
        let scope = self.binding(late).scope;
        let m = self.mark();
        let object = self.temp();
        self.expr(this)?;
        self.b.star(object);
        self.define_brand(scope, object, at.start);
        self.define_private_names(scope, object, at.start);
        self.release(m);
        Ok(())
    }

    // ---- The initializer functions (func.rs `gen_default_constructor`) ----

    /// The brand of class scope `scope`, if it has one, goes to the new object `this`.
    fn define_brand(&mut self, scope: ScopeId, this: Register, at: u32) {
        if let Some(brand) = self.class_binding(scope, BRAND) {
            self.define_undefined(brand, this, at);
        }
    }

    /// Every private instance field of class scope `scope`, with the value undefined.
    #[cold]
    fn define_private_names(&mut self, scope: ScopeId, this: Register, at: u32) {
        let sa = self.sa;
        for &b in &sa.scope(scope).bindings {
            let binding = sa.binding(b);
            let field = BindingKind::PrivateName {
                kind: PrivateKind::Field,
                is_static: false,
            };
            if binding.kind == field && !sa.name(binding.name).starts_with(SYNTHETIC) {
                self.define_undefined(b, this, at);
            }
        }
    }

    /// A private add of the name in the class context slot `name`, with the value undefined.
    fn define_undefined(&mut self, name: BindingId, this: Register, at: u32) {
        let m = self.mark();
        let key = self.temp();
        self.load_binding_here(name, false);
        self.b.star(key).lda_undefined();
        let s = self.slot(FeedbackSlotKind::DefineKeyedOwn);
        self.expr_pos(at);
        self.b
            .define_keyed_own_property(this, key, DEFINE_PRIVATE, s);
        self.release(m);
    }

    /// The body of an InstanceMembersInitializer or StaticMembersInitializer of `class`,
    /// after the prologue: the brand (instance), then the fields (and static blocks) of
    /// the kind in source order, then `return undefined`.
    pub(crate) fn members_initializer(&mut self, class: &'a Class<'a>) -> Gen {
        let is_static = self.info.kind == FunctionKind::StaticMembersInitializer;
        let Some(class_scope) = self.info.outer_scope else {
            return Err(super::internal("class initializer without a class scope"));
        };
        let this = Register::RECEIVER;
        if !is_static && !class.r#abstract {
            let at = class.body.span.start;
            self.define_brand(class_scope, this, at);
            if class.body.body.iter().any(is_private_store) {
                self.define_private_names(class_scope, this, at);
            }
        }
        let field_keys = self.computed_field_keys(class_scope);
        let mut next_field = 0;
        for e in &class.body.body {
            match e {
                ClassElement::PropertyDefinition(p) => {
                    let key_slot =
                        if p.key.is_computed() {
                            next_field += 1;
                            Some(field_keys.get(next_field - 1).copied().ok_or_else(|| {
                                super::internal("no slot for a computed field key")
                            })?)
                        } else {
                            None
                        };
                    if p.r#static == is_static {
                        self.enter(p.span)?;
                        self.stmt_pos(p.span);
                        let r = self.define_field(p, key_slot, this);
                        self.leave();
                        r?;
                    }
                }
                ClassElement::StaticBlock(block) if is_static => {
                    self.enter(block.span)?;
                    self.stmt_pos(block.span);
                    let r = self.static_block(block);
                    self.leave();
                    r?;
                }
                _ => {}
            }
        }
        self.b
            .set_throw_position(Some(class.body.span.end.saturating_sub(1)));
        self.b.lda_undefined().return_();
        Ok(())
    }

    /// DefineField(receiver, field) (§7.3.33): the key, the value (NamedEvaluation for an
    /// anonymous function), then the own define. `key_slot` holds a computed key.
    fn define_field(
        &mut self,
        p: &'a PropertyDefinition<'a>,
        key_slot: Option<BindingId>,
        this: Register,
    ) -> Gen {
        if p.definite {
            return self.set_field(p, key_slot, this);
        }
        let m = self.mark();
        let at = p.key.span().start;
        let value = |g: &mut Self, name: Option<Name<'a>>| -> Gen {
            match &p.value {
                Some(v) => g.named_value(v, name),
                None => {
                    g.b.lda_undefined();
                    Ok(())
                }
            }
        };
        if let PropertyKey::PrivateIdentifier(id) = &p.key {
            let b = self.declared_private(id)?;
            let key = self.temp();
            self.load_binding_here(b, false);
            self.b.star(key);
            let name = self.b.text_id(&format!("#{}", id.name));
            value(self, Some(Name::Id(name)))?;
            let s = self.slot(FeedbackSlotKind::DefineKeyedOwn);
            self.expr_pos(at);
            self.b
                .define_keyed_own_property(this, key, DEFINE_PRIVATE, s);
        } else if let (false, Some(name)) = (
            p.key.is_computed(),
            literal::property_name(&p.key, &mut self.b),
        ) {
            value(self, Some(Name::Id(name)))?;
            let k = self.b.id_constant(name);
            let s = self.slot(FeedbackSlotKind::DefineNamedOwn);
            self.expr_pos(at);
            self.b.define_named_own_property(this, k, s);
        } else {
            let key = self.temp();
            match key_slot {
                Some(b) => {
                    self.load_binding_here(b, false);
                    self.b.star(key);
                }
                // A numeric literal key that is not a small integer: ToName now.
                None => self.property_key_into(&p.key, key)?,
            }
            let anonymous = match &p.value {
                Some(v) => self.keyed_named_value(v, key)?,
                None => {
                    self.b.lda_undefined();
                    false
                }
            };
            let flags = if anonymous { DEFINE_SET_NAME } else { 0 };
            let s = self.slot(FeedbackSlotKind::DefineKeyedOwn);
            self.expr_pos(at);
            self.b.define_keyed_own_property(this, key, flags, s);
        }
        self.release(m);
        Ok(())
    }

    /// A field of TypeScript with `useDefineForClassFields: false` (`ts/class.rs` C3): `this.x = v`
    /// with `[[Set]]`, so `v` gets no name. Without `v` there is no store, only the key. `#x` is in
    /// the object already.
    #[cold]
    fn set_field(
        &mut self,
        p: &'a PropertyDefinition<'a>,
        key_slot: Option<BindingId>,
        this: Register,
    ) -> Gen {
        let Some(value) = &p.value else {
            return Ok(());
        };
        let m = self.mark();
        let at = p.key.span().start;
        if let PropertyKey::PrivateIdentifier(id) = &p.key {
            let key = self.temp();
            self.load_binding_here(self.declared_private(id)?, false);
            self.b.star(key);
            self.expr(value)?;
            let s = self.slot(FeedbackSlotKind::StoreKeyed);
            self.expr_pos(at);
            self.b.set_keyed_property(this, key, s);
        } else if let (false, Some(name)) = (
            p.key.is_computed(),
            literal::property_name(&p.key, &mut self.b),
        ) {
            self.expr(value)?;
            let k = self.b.id_constant(name);
            let s = self.slot(FeedbackSlotKind::StoreNamed);
            self.expr_pos(at);
            self.b.set_named_property(this, k, s);
        } else {
            let key = self.temp();
            match key_slot {
                Some(b) => {
                    self.load_binding_here(b, false);
                    self.b.star(key);
                }
                None => self.property_key_into(&p.key, key)?,
            }
            self.expr(value)?;
            let s = self.slot(FeedbackSlotKind::StoreKeyed);
            self.expr_pos(at);
            self.b.set_keyed_property(this, key, s);
        }
        self.release(m);
        Ok(())
    }

    /// A `static { ... }` block in the static initializer: its own var scope.
    fn static_block(&mut self, block: &'a StaticBlock<'a>) -> Gen {
        let scope = self.scope_of(block.scope_id.get(), block.span)?;
        let pushed = self.enter_scope(scope);
        self.hoist_functions(scope)?;
        self.statements(&block.body)?;
        self.exit_scope(scope, pushed);
        Ok(())
    }
}

/// A private instance field with the mark of `ts/class.rs` C5.
fn is_private_store(element: &ClassElement<'_>) -> bool {
    matches!(element, ClassElement::PropertyDefinition(p)
        if p.definite && !p.r#static && matches!(p.key, PropertyKey::PrivateIdentifier(_)))
}
