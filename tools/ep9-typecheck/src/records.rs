//! Step 5 of `docs/plan/05-aot.md` section 6 (H37 A1h items 4 and 5; route
//! A1H-TYPECHECK-QUERIES): the records of one source file. The key of each record is the tsrs
//! -> `NodeKind` map of H37-Q2 (this module, [`node_kind`]); the type queries fill the record
//! (the R13 oracle, `docs/research/artifacts/tsrs-type-oracle/oracle/src/main.rs`, ported to
//! the tsrs pin).
//!
//! ```text
//!  source file (not a .d.ts)
//!   walk   every node, depth first; no descent into a type subtree (type nodes, interfaces,
//!          type aliases, type parameters, signatures, `implements`): value positions only
//!   key    node_kind: the oxc kind of the node, or none (a name, a pattern, a node that oxc
//!          parses as another kind); key = (skip_trivia(pos), end, kind) (S1)
//!   fill   repr, element, non-null, enum const, dts/lib, class id + slot (member kinds),
//!          call target (Call, New); a panic of the checker leaves the key with no hint
//!   sort   by (start, end, kind); two nodes on one key keep the first (counted as merged),
//!          because the reader drops a file with a key twice (unsorted-records)
//! ```
//!
//! Rules:
//! - One record per node of a core kind at a value position, also when the checker gives no
//!   hint (plan D5): the A1h join gate counts the nodes that a record joins.
//! - A record is written only where the oxc AST has a node of the same kind on the same span,
//!   because a record on the span of a node of another kind drops every hint of its file (S3).
//!   So a name (a property name, a declaration name, a label) has no record, nor has an array
//!   or object literal that is a destructuring target, a `=` that is a default in such a target
//!   (oxc: ArrayAssignmentTarget, ObjectAssignmentTarget, AssignmentTargetWithDefault), a
//!   comma (oxc: SequenceExpression, one node for the whole list), `#x in o` (oxc:
//!   PrivateInExpression) or `import(x)` (oxc: ImportExpression).
//! - A type subtree has no record (plan fix F2): the gate counts value positions, as R13 did.
//! - The class id of a member kind (3-5) is the receiver's class whenever the receiver is a
//!   class instance, with or without a slot (plan fix F11a). Other kinds name the class of the
//!   value, with repr `ClassInstance` (A1H-R4). A class whose declaration is not in the file
//!   table (a lib class) has no id.
//! - A call target in a file that is not in the table (a lib file) has no `call_target`; its
//!   record has the dts/lib bit (plan fix F11b).
//! - `--stats` also counts the R12 base of the class-receiver share
//!   (`docs/research/12-ts-type-soundness.md:102`: "dynamic (non-namespace/static) property
//!   accesses whose receiver is an own class instance (incl. this)"): every `a.b` and `a.#b`
//!   record whose receiver is not a namespace, an enum, a module object or a class constructor
//!   (`is_static_or_namespace`), and of those the ones with a class id, less the R12 "generic"
//!   (a receiver typed `T` or `T[K]`, not `this`) and "lib" (a class declared in a `.d.ts`
//!   file) receivers (R12 :84, :176). R12's own script is not in the repo; this is its rule as
//!   the R12 text gives it.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ep9_hints::{ClassEntry, DeclRef, NodeKind, Record, Repr};
use tsrs_ast::{self as ast, CheckFlags, Kind, Node, NodeFlags, SourceFile, SymbolFlags};
use tsrs_checker::{Checker, LiteralValue, ObjectFlags, Type, TypeFlags};
use tsrs_core::P;

/// The kinds that a member-access record has (H37-Q1: its class id is the receiver's class).
const fn is_member(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::StaticMemberExpression
            | NodeKind::ComputedMemberExpression
            | NodeKind::PrivateFieldExpression
    )
}

/// The counts of one file for the `--stats` JSON (the any share of SP-HintPrecision).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileStats {
    /// Records of a value kind of R13 `precision.py` (`VALUE_KINDS`, by the tsrs kind).
    pub value_nodes: u32,
    /// Of those, the type is `any`.
    pub any: u32,
    /// Of those, the type is `unknown`.
    pub unknown: u32,
    /// Of those, the type is the error type.
    pub error: u32,
    /// `a.b` and `a.#b` records whose receiver is not a namespace, an enum, a module object or a
    /// class constructor: the R12 base of the class-receiver share (module doc).
    pub dynamic_access: u32,
    /// Of those, the receiver has a class id (an instance of a class of the table; `this` too).
    pub own_class_receiver: u32,
    /// The records of the file.
    pub records: u32,
    /// Nodes whose key was the key of an earlier node (one record kept).
    pub merged: u32,
    /// Nodes whose type query panicked (the record has no hint).
    pub panics: u32,
}

/// The value kinds of R13 `precision.py` (`VALUE_KINDS`), by the tsrs kind.
fn is_value_kind(k: Kind) -> bool {
    matches!(
        k,
        Kind::Identifier
            | Kind::PropertyAccessExpression
            | Kind::ElementAccessExpression
            | Kind::CallExpression
            | Kind::NewExpression
            | Kind::BinaryExpression
            | Kind::PrefixUnaryExpression
            | Kind::PostfixUnaryExpression
            | Kind::ThisKeyword
            | Kind::ConditionalExpression
            | Kind::ParenthesizedExpression
            | Kind::NumericLiteral
            | Kind::AwaitExpression
    )
}

/// A subtree that holds only types: no value position is in it.
fn is_type_only(n: P<Node>) -> bool {
    let k = n.kind();
    (Kind::FIRST_TYPE_NODE..=Kind::LAST_TYPE_NODE).contains(&k)
        || matches!(
            k,
            Kind::InterfaceDeclaration
                | Kind::TypeAliasDeclaration
                | Kind::JSTypeAliasDeclaration
                | Kind::TypeParameter
                | Kind::PropertySignature
                | Kind::MethodSignature
                | Kind::IndexSignature
                | Kind::CallSignature
                | Kind::ConstructSignature
        )
        || (k == Kind::HeritageClause && n.as_heritage_clause().token == Kind::ImplementsKeyword)
}

/// An array or object literal that is a destructuring assignment target: oxc parses it as an
/// ArrayAssignmentTarget or ObjectAssignmentTarget, not as an expression.
fn is_pattern(n: P<Node>) -> bool {
    let Some(p) = n.parent() else {
        return false;
    };
    match p.kind() {
        Kind::BinaryExpression => {
            let b = p.as_binary_expression();
            b.left == n && b.operator_token.kind() == Kind::EqualsToken
        }
        Kind::ForInStatement | Kind::ForOfStatement => {
            p.as_for_in_or_of_statement().initializer == n
        }
        Kind::ArrayLiteralExpression => is_pattern(p),
        Kind::SpreadElement => p
            .parent()
            .is_some_and(|q| q.kind() == Kind::ArrayLiteralExpression && is_pattern(q)),
        Kind::PropertyAssignment => {
            p.initializer() == Some(n) && p.parent().is_some_and(is_pattern)
        }
        Kind::SpreadAssignment => p.parent().is_some_and(is_pattern),
        _ => false,
    }
}

/// A `=` that is the default of an element of a destructuring target (oxc:
/// AssignmentTargetWithDefault, not an AssignmentExpression).
fn is_pattern_default(b: P<Node>) -> bool {
    let Some(p) = b.parent() else {
        return false;
    };
    match p.kind() {
        Kind::ArrayLiteralExpression => is_pattern(p),
        Kind::PropertyAssignment => {
            p.initializer() == Some(b) && p.parent().is_some_and(is_pattern)
        }
        _ => false,
    }
}

/// An identifier that oxc parses as an IdentifierReference (a read or write of a binding), not
/// as a BindingIdentifier, an IdentifierName or a LabelIdentifier.
fn is_reference(id: P<Node>) -> bool {
    let Some(p) = id.parent() else {
        return false;
    };
    match p.kind() {
        // `a.b`: `b` is an IdentifierName.
        Kind::PropertyAccessExpression => p.as_property_access_expression().expression == id,
        // `{ a }` and `{ a = 1 } = o`: the value is an IdentifierReference.
        Kind::ShorthandPropertyAssignment => true,
        // `export { a as b }`: the local `a` is an IdentifierReference when there is no `from`.
        Kind::ExportSpecifier => {
            let s = p.as_export_specifier();
            s.property_name.unwrap_or(s.name) == id
                && !p
                    .parent()
                    .and_then(|named| named.parent())
                    .is_some_and(|d| {
                        d.kind() == Kind::ExportDeclaration
                            && d.as_export_declaration().module_specifier.is_some()
                    })
        }
        // `const { a: b = c } = o`: only the default `c` is a reference.
        Kind::BindingElement => p.initializer() == Some(id),
        // Names: an import name, a label, a qualified name (a type or `import x = A.B`).
        Kind::ImportSpecifier
        | Kind::ImportClause
        | Kind::NamespaceImport
        | Kind::NamespaceExport
        | Kind::LabeledStatement
        | Kind::BreakStatement
        | Kind::ContinueStatement
        | Kind::QualifiedName
        | Kind::MetaProperty => false,
        // A declaration name is not a reference; every other identifier child is.
        _ => p.name() != Some(id),
    }
}

/// The `NodeKind` of the key of `n`, or `None` when `n` gets no record (module docs).
pub fn node_kind(n: P<Node>) -> Option<NodeKind> {
    Some(match n.kind() {
        Kind::Identifier if is_reference(n) => NodeKind::IdentifierReference,
        Kind::PropertyAccessExpression => {
            if n.as_property_access_expression().name.kind() == Kind::PrivateIdentifier {
                NodeKind::PrivateFieldExpression
            } else {
                NodeKind::StaticMemberExpression
            }
        }
        Kind::ElementAccessExpression => NodeKind::ComputedMemberExpression,
        Kind::CallExpression if n.as_call_expression().expression.kind() != Kind::ImportKeyword => {
            NodeKind::CallExpression
        }
        Kind::NewExpression => NodeKind::NewExpression,
        Kind::ParenthesizedExpression => NodeKind::ParenthesizedExpression,
        Kind::FunctionExpression => NodeKind::Function,
        Kind::ArrowFunction => NodeKind::ArrowFunctionExpression,
        Kind::ObjectLiteralExpression if !is_pattern(n) => NodeKind::ObjectExpression,
        Kind::ArrayLiteralExpression if !is_pattern(n) => NodeKind::ArrayExpression,
        Kind::ThisKeyword => NodeKind::ThisExpression,
        Kind::BinaryExpression => {
            let b = n.as_binary_expression();
            let op = b.operator_token.kind();
            if op == Kind::CommaToken || b.left.kind() == Kind::PrivateIdentifier {
                return None;
            }
            if matches!(
                op,
                Kind::AmpersandAmpersandToken | Kind::BarBarToken | Kind::QuestionQuestionToken
            ) {
                NodeKind::LogicalExpression
            } else if (Kind::FIRST_ASSIGNMENT..=Kind::LAST_ASSIGNMENT).contains(&op) {
                if op == Kind::EqualsToken && is_pattern_default(n) {
                    return None;
                }
                NodeKind::AssignmentExpression
            } else {
                NodeKind::BinaryExpression
            }
        }
        Kind::PrefixUnaryExpression => match n.as_prefix_unary_expression().operator {
            Kind::PlusPlusToken | Kind::MinusMinusToken => NodeKind::UpdateExpression,
            _ => NodeKind::UnaryExpression,
        },
        Kind::PostfixUnaryExpression => NodeKind::UpdateExpression,
        Kind::TypeOfExpression | Kind::VoidExpression | Kind::DeleteExpression => {
            NodeKind::UnaryExpression
        }
        Kind::ConditionalExpression => NodeKind::ConditionalExpression,
        Kind::NumericLiteral => NodeKind::NumericLiteral,
        Kind::StringLiteral => NodeKind::StringLiteral,
        Kind::NoSubstitutionTemplateLiteral | Kind::TemplateExpression => NodeKind::TemplateLiteral,
        Kind::AwaitExpression => NodeKind::AwaitExpression,
        Kind::AsExpression => NodeKind::TSAsExpression,
        Kind::NonNullExpression => NodeKind::TSNonNullExpression,
        _ => return None,
    })
}

/// A node that gets a record, with its key.
struct Keyed {
    node: P<Node>,
    kind: NodeKind,
    start: u32,
    end: u32,
}

/// Every node of `sf` that gets a record, in walk order (module docs).
fn collect(sf: P<SourceFile>) -> Vec<Keyed> {
    fn go(n: P<Node>, text: &str, out: &mut Vec<Keyed>) {
        if is_type_only(n) {
            return;
        }
        // A reparsed node (a JSDoc construct of a JS file) is not source text of its own.
        if !n.flags().intersects(NodeFlags::Reparsed)
            && let Some(kind) = node_kind(n)
            && let (Some(pos), Some(end)) = (n.pos().source_offset(), n.end().source_offset())
        {
            let start = tsrs_scanner::skip_trivia(text, pos);
            // An empty span (a missing node) has no oxc key.
            if start < end {
                out.push(Keyed {
                    node: n,
                    kind,
                    start,
                    end,
                });
            }
        }
        n.for_each_child(&mut |child| {
            go(child, text, out);
            false
        });
    }
    let mut out = Vec::new();
    go(sf.as_node(), sf.text(), &mut out);
    out
}

/// A type in the small lattice of a record (the R13 `classify`, as `Repr`).
#[derive(Clone, Copy)]
struct Class {
    repr: Repr,
    element: Repr,
    /// The class-instance type of a `ClassInstance` repr.
    instance: Option<P<Type>>,
    enum_const: Option<i32>,
    /// No `null`, `undefined` or `void` in the type (a claim only with strictNullChecks).
    non_null: bool,
}

impl Default for Class {
    /// No hint.
    fn default() -> Class {
        Class {
            repr: Repr::None,
            element: Repr::None,
            instance: None,
            enum_const: None,
            non_null: false,
        }
    }
}

/// The stats category of a type: any, unknown, error, or none of them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Top {
    Any,
    Unknown,
    Error,
    Other,
}

fn top(c: &Checker, t: P<Type>) -> Top {
    let f = t.flags();
    if f.intersects(TypeFlags::Any) {
        if t == c.get_error_type() {
            Top::Error
        } else {
            Top::Any
        }
    } else if f.intersects(TypeFlags::Unknown) {
        Top::Unknown
    } else {
        Top::Other
    }
}

/// `target()` of an object type (it panics on most other types).
fn object_target(t: P<Type>) -> Option<P<Type>> {
    if t.flags().intersects(TypeFlags::Object) {
        t.target()
    } else {
        None
    }
}

/// A class instance type, or a reference to a class (R13 `is_class_instance`).
fn is_class_instance(t: P<Type>) -> bool {
    let of = t.object_flags();
    of.intersects(ObjectFlags::Class)
        || (of.intersects(ObjectFlags::Reference)
            && object_target(t).is_some_and(|x| x.object_flags().intersects(ObjectFlags::Class)))
}

/// A receiver that R12 left out of the class-receiver base: a namespace, an enum, a module
/// object (`import * as m`) or a class constructor (`typeof C`: a static access). The type of
/// each is an anonymous object type whose symbol is that namespace, enum, module or class. An
/// object literal type is anonymous too, but its symbol is a type literal: it stays in the base.
fn is_static_or_namespace(t: P<Type>) -> bool {
    let left_out = SymbolFlags::Class | SymbolFlags::Namespace;
    t.flags().intersects(TypeFlags::Object)
        && t.object_flags().intersects(ObjectFlags::Anonymous)
        && t.symbol().is_some_and(|s| s.flags().intersects(left_out))
}

/// A type parameter or an indexed access type (`T`, `T[K]`): the R12 "generic" bucket.
fn is_type_variable(t: P<Type>) -> bool {
    t.flags().intersects(TypeFlags::TypeVariable)
}

/// The polymorphic `this` type of a class (a type parameter that tsrs marks as the this type).
fn is_this_type(t: P<Type>) -> bool {
    t.flags().intersects(TypeFlags::TypeParameter) && t.as_type_parameter().is_this_type()
}

/// The class declaration of a class instance type (as [`Tables::class_id`] finds it).
fn class_decl(t: P<Type>) -> Option<P<Node>> {
    let target = if t.object_flags().intersects(ObjectFlags::Class) {
        t
    } else {
        object_target(t)?
    };
    target
        .symbol()?
        .declarations()
        .iter()
        .copied()
        .find(|d| matches!(d.kind(), Kind::ClassDeclaration | Kind::ClassExpression))
}

/// The repr of one type that is not a union (the R13 `classify` categories).
fn classify(c: &mut Checker, t: P<Type>, depth: u32) -> Class {
    let f = t.flags();
    let mut out = Class {
        non_null: true,
        ..Class::default()
    };
    if f.intersects(TypeFlags::Any | TypeFlags::Unknown | TypeFlags::Never) {
        out.non_null = false;
    } else if f.intersects(TypeFlags::Union) {
        let mut nullish = false;
        let mut rest: Vec<P<Type>> = Vec::new();
        for &m in t.types() {
            if m.flags().intersects(TypeFlags::Nullable | TypeFlags::Void) {
                nullish = true;
            } else {
                rest.push(m);
            }
        }
        let all =
            |flag: TypeFlags| !rest.is_empty() && rest.iter().all(|m| m.flags().intersects(flag));
        out = if all(TypeFlags::NumberLike) {
            Class {
                repr: Repr::Number,
                ..Class::default()
            }
        } else if all(TypeFlags::StringLike) {
            Class {
                repr: Repr::String,
                ..Class::default()
            }
        } else if all(TypeFlags::BooleanLike) {
            Class {
                repr: Repr::Boolean,
                ..Class::default()
            }
        } else if rest.len() == 1 && depth > 0 {
            classify(c, rest[0], depth - 1)
        } else {
            Class::default()
        };
        out.non_null = !nullish && out.repr != Repr::None;
    } else if f.intersects(TypeFlags::NumberLike) {
        out.repr = Repr::Number;
        if f.intersects(TypeFlags::NumberLiteral)
            && f.intersects(TypeFlags::EnumLike)
            && let Some(LiteralValue::Number(n)) = t.as_literal_type().value()
            && n.0.fract() == 0.0
            && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&n.0)
        {
            out.enum_const = Some(n.0 as i32);
        }
    } else if f.intersects(TypeFlags::StringLike) {
        out.repr = Repr::String;
    } else if f.intersects(TypeFlags::BooleanLike) {
        out.repr = Repr::Boolean;
    } else if f.intersects(TypeFlags::BigIntLike) {
        out.repr = Repr::BigInt;
    } else if f.intersects(TypeFlags::ESSymbolLike) {
        out.repr = Repr::Symbol;
    } else if f.intersects(TypeFlags::Undefined | TypeFlags::Void) {
        out.repr = Repr::Undefined;
        out.non_null = false;
    } else if f.intersects(TypeFlags::Null) {
        out.repr = Repr::Null;
        out.non_null = false;
    } else if f.intersects(TypeFlags::TypeParameter) {
        // Polymorphic `this` and a constrained generic: the constraint.
        out = match c.get_constraint_of_type_parameter_exported(t) {
            Some(ct) if depth > 0 => classify(c, ct, depth - 1),
            _ => Class::default(),
        };
    } else if f.intersects(TypeFlags::NonPrimitive) {
        out.repr = Repr::Object;
    } else if f.intersects(TypeFlags::Object) {
        if c.is_array_type_exported(t) {
            out.repr = Repr::Array;
            if depth > 0
                && let Some(&e) = c.get_type_arguments_exported(t).first()
            {
                out.element = classify(c, e, depth - 1).repr;
            }
        } else if tsrs_checker::is_tuple_type_exported(t) {
            out.repr = Repr::Array;
        } else if is_class_instance(t) {
            out.repr = Repr::ClassInstance;
            out.instance = Some(t);
        } else if t
            .symbol()
            .is_some_and(|s| s.flags().intersects(SymbolFlags::Class))
            || !c.get_call_signatures(t).is_empty()
        {
            // A class constructor (`typeof C`) or a callable object.
            out.repr = Repr::Function;
        } else {
            out.repr = Repr::Object;
        }
    } else {
        out.non_null = false;
    }
    out
}

/// The declaration of a symbol: its value declaration, else its first declaration.
fn decl_of(s: P<tsrs_ast::Symbol>) -> Option<P<Node>> {
    s.value_declaration()
        .or_else(|| s.declarations().first().copied())
}

/// The file table and the classes table of one run (built while the files are walked).
pub struct Tables {
    /// tsrs file name -> index in the file table (sorted by path).
    index: HashMap<String, u32>,
    /// The class table: class id = index.
    pub classes: Vec<ClassEntry>,
    /// The field decls of every class, class after class.
    pub fields: Vec<DeclRef>,
    /// The field symbol names of each class, in slot order (for the slot of a member access).
    layouts: Vec<Vec<&'static str>>,
    /// (decl file, decl offset) of a class -> class id.
    ids: HashMap<(u32, u32), u32>,
    /// The file names of the bundled default lib files (no entry in the table).
    lib: std::collections::HashSet<String>,
    /// The program checks with strictNullChecks: a non-null claim is possible.
    strict_null: bool,
}

impl Tables {
    /// `table`: the tsrs file name of each file-table entry, in table order. `lib`: the file
    /// names of the bundled default lib files.
    pub fn new(table: &[String], lib: Vec<String>, strict_null: bool) -> Tables {
        Tables {
            index: table
                .iter()
                .enumerate()
                .map(|(i, f)| (f.clone(), i as u32))
                .collect(),
            classes: Vec::new(),
            fields: Vec::new(),
            layouts: Vec::new(),
            ids: HashMap::new(),
            lib: lib.into_iter().collect(),
            strict_null,
        }
    }

    /// The position of a declaration in a table file, and whether it is in a `.d.ts` or lib
    /// file. The position is `None` for a file that is not in the table.
    fn decl_ref(&self, decl: P<Node>) -> (Option<DeclRef>, bool) {
        let Some(sf) = ast::get_source_file_of_node(decl) else {
            return (None, false);
        };
        let dts_lib = sf.is_declaration_file() || self.lib.contains(sf.file_name());
        let at = self.index.get(sf.file_name()).and_then(|&file| {
            let pos = decl.pos().source_offset()?;
            Some(DeclRef {
                file,
                offset: tsrs_scanner::skip_trivia(sf.text(), pos),
            })
        });
        (at, dts_lib)
    }

    /// The class id of a class instance type, made on first use; `None` when the class is not
    /// declared in a table file (or the table is full).
    fn class_id(&mut self, c: &mut Checker, t: P<Type>) -> Option<u32> {
        let target = if t.object_flags().intersects(ObjectFlags::Class) {
            t
        } else {
            object_target(t)?
        };
        let symbol = target.symbol()?;
        let decl = symbol
            .declarations()
            .iter()
            .copied()
            .find(|d| matches!(d.kind(), Kind::ClassDeclaration | Kind::ClassExpression))?;
        let at = self.decl_ref(decl).0?;
        if let Some(&id) = self.ids.get(&(at.file, at.offset)) {
            return Some(id);
        }
        let id = u32::try_from(self.classes.len())
            .ok()
            .filter(|&i| i < ep9_hints::NULL_U32)?;
        let layout = field_layout(c, target, 0);
        let slot_count = u32::try_from(layout.len()).ok()?;
        let first_field = u32::try_from(self.fields.len()).ok()?;
        // Field i has slot i: only the fields up to the first one with no table file.
        let mut field_count = 0u32;
        for &(_, decl) in &layout {
            match decl.and_then(|d| self.decl_ref(d).0) {
                Some(at) => {
                    self.fields.push(at);
                    field_count += 1;
                }
                None => break,
            }
        }
        self.classes.push(ClassEntry {
            decl: at,
            slot_count,
            first_field,
            field_count,
        });
        self.layouts
            .push(layout.iter().map(|&(name, _)| name).collect());
        self.ids.insert((at.file, at.offset), id);
        Some(id)
    }

    /// The records of one source file and its stats. `c` is the checker of the file.
    pub fn file_records(&mut self, c: &mut Checker, sf: P<SourceFile>) -> (Vec<Record>, FileStats) {
        let mut stats = FileStats::default();
        let mut records: Vec<Record> = Vec::new();
        for k in collect(sf) {
            let mut rec = Record {
                start: k.start,
                end: k.end,
                kind: k.kind,
                repr: Repr::None,
                element: Repr::None,
                non_null: false,
                dts_lib: false,
                enum_const: None,
                confidence: 0,
                class: None,
                slot: None,
                call_target: None,
            };
            let value_kind = is_value_kind(k.node.kind());
            let filled = catch_unwind(AssertUnwindSafe(|| self.fill(c, k.node, &mut rec)));
            match filled {
                Ok((t, access)) => {
                    if value_kind {
                        stats.value_nodes += 1;
                        match t {
                            Top::Any => stats.any += 1,
                            Top::Unknown => stats.unknown += 1,
                            Top::Error => stats.error += 1,
                            Top::Other => {}
                        }
                    }
                    if let Some(own) = access {
                        stats.dynamic_access += 1;
                        stats.own_class_receiver += u32::from(own);
                    }
                }
                Err(_) => {
                    stats.panics += 1;
                    if value_kind {
                        stats.value_nodes += 1;
                    }
                    rec = Record {
                        repr: Repr::None,
                        element: Repr::None,
                        non_null: false,
                        dts_lib: false,
                        enum_const: None,
                        class: None,
                        slot: None,
                        call_target: None,
                        ..rec
                    };
                }
            }
            records.push(rec);
        }
        // Sort; a key twice keeps the first node of the walk (the outer one).
        records.sort_by_key(Record::key);
        let before = records.len();
        records.dedup_by_key(|r| r.key());
        stats.merged = (before - records.len()) as u32;
        stats.records = records.len() as u32;
        (records, stats)
    }

    /// Fills `rec` for node `n`; returns the stats category of its type and, for an `a.b` or
    /// `a.#b` in the R12 class-receiver base, whether its receiver is an own class instance.
    fn fill(&mut self, c: &mut Checker, n: P<Node>, rec: &mut Record) -> (Top, Option<bool>) {
        let t = c.get_type_at_location(n);
        let category = top(c, t);
        let mut access = None;
        let class = classify(c, t, 2);
        rec.repr = class.repr;
        rec.element = class.element;
        rec.enum_const = class.enum_const;
        rec.non_null = self.strict_null && class.non_null;
        if is_member(rec.kind) {
            // H37-Q1: the class id of a member kind is the receiver's class (plan fix F11a).
            let receiver = n.expression().expect("a member access has a receiver");
            let rt = c.get_type_at_location(receiver);
            let nn = c.get_non_nullable_type(rt);
            let at = c.get_apparent_type_exported(nn);
            if is_class_instance(at) {
                rec.class = self.class_id(c, at);
            }
            if n.kind() == Kind::PropertyAccessExpression {
                if !is_static_or_namespace(at) {
                    // R12 buckets (12-ts-type-soundness.md:84, :176): a receiver typed by a
                    // type variable (`T extends C`, `T[K]`) is "generic", and a class declared
                    // in a .d.ts file is a "lib" object; neither is an own class. The `this`
                    // type stays: R12 resolves polymorphic `this` to its class.
                    let generic = is_type_variable(nn) && !is_this_type(nn);
                    let dts_class = class_decl(at).is_some_and(|d| self.decl_ref(d).1);
                    access = Some(rec.class.is_some() && !generic && !dts_class);
                }
                let name = n.as_property_access_expression().name;
                if let Some(sym) = c.get_symbol_at_location_exported(name) {
                    if let Some(d) = decl_of(sym) {
                        rec.dts_lib = self.decl_ref(d).1;
                    }
                    let synthetic = sym.check_flags().intersects(CheckFlags::SyntheticProperty);
                    if sym.flags().intersects(SymbolFlags::Property)
                        && !synthetic
                        && let Some(id) = rec.class
                    {
                        // The symbol name, not the text: the layout holds symbol names, and
                        // tsrs names a private field `#v` "<prefix>#<class symbol id>@#v".
                        let text = sym.name();
                        rec.slot = self.layouts[id as usize]
                            .iter()
                            .position(|f| *f == text)
                            .and_then(|i| u16::try_from(i).ok())
                            .filter(|&i| i < ep9_hints::NULL_U16);
                    }
                }
            }
        } else {
            if class.repr == Repr::ClassInstance
                && let Some(instance) = class.instance
            {
                rec.class = self.class_id(c, instance);
            }
            if matches!(rec.kind, NodeKind::CallExpression | NodeKind::NewExpression) {
                let sig = c.get_resolved_signature_exported(n);
                if let Some(d) = sig.declaration() {
                    let (at, dts_lib) = self.decl_ref(d);
                    rec.call_target = at;
                    rec.dts_lib = dts_lib;
                }
            } else if let Some(d) = t.symbol().and_then(decl_of) {
                rec.dts_lib = class.repr != Repr::None && self.decl_ref(d).1;
            }
        }
        (category, access)
    }
}

/// The instance fields of a class type, base class first (the R13 `field_layout`): the slot
/// candidate order, with the declaration of each field.
fn field_layout(c: &mut Checker, t: P<Type>, depth: u32) -> Vec<(&'static str, Option<P<Node>>)> {
    if depth > 16 {
        return Vec::new();
    }
    let target = if t.object_flags().intersects(ObjectFlags::ClassOrInterface) {
        t
    } else if let Some(x) = object_target(t) {
        x
    } else {
        return Vec::new();
    };
    if !target
        .object_flags()
        .intersects(ObjectFlags::ClassOrInterface)
    {
        return Vec::new();
    }
    let mut out = match c.get_base_types_exported(target).first() {
        Some(&base) => field_layout(c, base, depth + 1),
        None => Vec::new(),
    };
    let own = target.symbol();
    for &p in c.get_properties_of_type_exported(target) {
        if !p.flags().intersects(SymbolFlags::Property) {
            continue;
        }
        let is_own = match (p.parent(), own) {
            (Some(pp), Some(os)) => pp == os,
            _ => true,
        };
        if is_own && !out.iter().any(|(name, _)| *name == p.name()) {
            out.push((p.name(), decl_of(p)));
        }
    }
    out
}

/// Writes `s` as a JSON string (quotes, backslash and control characters escaped).
pub fn json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The `--stats` JSON: one object per file of the table (by path), with the counts of
/// [`FileStats`]. Written by hand: the tool takes no JSON dependency (H26:42).
pub fn stats_json(tsrs: &str, rows: &[(String, bool, FileStats)]) -> String {
    let mut out = String::from("{\"tsrs\":");
    json_string(&mut out, tsrs);
    out.push_str(",\"files\":[");
    for (i, (path, errors, s)) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("\n{\"path\":");
        json_string(&mut out, path);
        out.push_str(&format!(
            ",\"has_type_errors\":{},\"value_nodes\":{},\"any\":{},\"unknown\":{},\"error\":{},\"dynamic_access\":{},\"own_class_receiver\":{},\"records\":{},\"merged\":{},\"panics\":{}}}",
            errors,
            s.value_nodes,
            s.any,
            s.unknown,
            s.error,
            s.dynamic_access,
            s.own_class_receiver,
            s.records,
            s.merged,
            s.panics
        ));
    }
    out.push_str("\n]}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_string_escapes() {
        let mut s = String::new();
        json_string(&mut s, "a\"b\\c\nd\u{1}é");
        assert_eq!(s, "\"a\\\"b\\\\c\\u000ad\\u0001é\"");
    }

    #[test]
    fn stats_json_form() {
        let rows = vec![(
            "src/a.ts".to_owned(),
            false,
            FileStats {
                value_nodes: 3,
                any: 1,
                unknown: 0,
                error: 0,
                dynamic_access: 2,
                own_class_receiver: 1,
                records: 4,
                merged: 0,
                panics: 0,
            },
        )];
        assert_eq!(
            stats_json("abc", &rows),
            "{\"tsrs\":\"abc\",\"files\":[\n{\"path\":\"src/a.ts\",\"has_type_errors\":false,\"value_nodes\":3,\"any\":1,\"unknown\":0,\"error\":0,\"dynamic_access\":2,\"own_class_receiver\":1,\"records\":4,\"merged\":0,\"panics\":0}\n]}\n"
        );
    }
}
