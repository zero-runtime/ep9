//! Depth guard layer 2: the AST-depth pass, and the depth limits (01-front-end §6, H23).
//!
//! ```text
//! layer 0  pre-scan (prescan.rs)   tokens only, before oxc     -> estimate > PRESCAN_CAP: RangeError
//! layer 1  oxc stack check         patch 0002, l1.rs            -> RangeError StackLimit
//! layer 2  AST-depth pass (here)   after parse, before semantic -> depth > AST_CAP: RangeError
//! layer 3  our passes              explicit depth checks        -> depth > AST_CAP: RangeError
//! ```
//!
//! - Depth unit: AST nodes on the path from `Program` (depth 1) down. Every node that has an oxc
//!   `AstKind` counts once: `[[0]]` has depth 5 (Program, ExpressionStatement, 2 arrays, literal).
//! - The pass is a bounded recursion: each cycle of the oxc visitor graph passes one of its 11
//!   gated points (the `visit_` overrides below; `depth_tests` proves it on the pinned oxc source),
//!   and a gated point stops once the depth passes the cap. So the walk goes at most 8 levels past
//!   the cap, even on a 10^6-deep chain that the parser builds in a loop (`a.b.c...`, `x as a.a`).

use oxc_ast::AstKind;
use oxc_ast::ast::{AssignmentTarget, BindingPattern, Expression, Program, Statement, TSType};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;

use crate::ByteSpan;

/// Highest accepted AST depth (layer 2 and layer 3). Depth `AST_CAP` compiles;
/// depth `AST_CAP + 1` is a RangeError.
///
/// 20,000 is the plan default (01-front-end §6), above tsrs's 18.6k arrays on 8 MiB and above
/// V8's limits for every nesting form (node 24.22: 1,064 arrows to 12,392 unary operators).
pub const AST_CAP: u32 = 20_000;

/// Highest accepted pre-scan estimate (layer 0). See `prescan.rs` for the unit.
///
/// For every measured nesting form the estimate grows at most 1 unit per AST level, so a program
/// at depth [`AST_CAP`] has an estimate near `AST_CAP` (checked per form by the depth tests). The
/// extra 25% covers mixed forms. Inputs between the two caps parse and then fail in layer 2; the
/// worker stack fits a parse at this cap (`stack.rs`).
pub const PRESCAN_CAP: u32 = AST_CAP + AST_CAP / 4;

/// Which layer of the depth guard rejected the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DepthLayer {
    /// Layer 0: the token pre-scan, before oxc runs.
    PreScan,
    /// Layer 2: the AST-depth pass, after the parse and before oxc_semantic.
    Ast,
    /// Layer 3: an ep9 pass (scope pass, later BytecodeGen).
    Pass,
}

/// Result of the AST-depth pass when the AST is too deep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TooDeep {
    /// The first node found below the cap.
    pub(crate) span: ByteSpan,
    /// Layer 1: the backstop stopped the walk (the stack, not the cap; the node where it stopped).
    pub(crate) stack_limit: bool,
}

/// Layer 2: measure the AST depth of `program`.
///
/// Returns the maximum depth if it is at most `cap`.
///
/// # Errors
///
/// Returns [`TooDeep`] with the first node deeper than `cap`.
pub(crate) fn check_ast_depth(program: &Program<'_>, cap: u32) -> Result<u32, TooDeep> {
    // Layer 1: every recursive path passes one of the 11 gated points, so the walk goes at most 8
    // levels past `cap` (the module doc). When the stack above this thread's limit holds `cap + 1`
    // levels at `PASS_PER_LEVEL` (which covers the depth-pass row of stack.rs) with the margin, the
    // backstop can never fire: walk without it. That is the case on the worker at `AST_CAP`.
    // On a smaller stack, or with no cap on a thread with a limit, the walk keeps the backstop.
    if crate::l1::passes_fit(cap.saturating_add(1)) {
        walk_depth::<false>(program, cap)
    } else {
        walk_depth::<true>(program, cap)
    }
}

/// Where the regex literals of `program` are (start and end, in the order of the text), for a text with no
/// token list (`regex_check`). A literal below [`AST_CAP`], or behind the place where the stack ends, is not
/// there: layer 2 stops such a program next. The walk is the one with the backstop.
pub(crate) fn regex_literals(program: &Program<'_>) -> Vec<(u32, u32)> {
    let mut found = walked::<true>(program, AST_CAP).literals;
    found.sort_unstable();
    found
}

fn walked<const BACKSTOP: bool>(program: &Program<'_>, cap: u32) -> DepthPass<BACKSTOP> {
    let mut pass = DepthPass::<BACKSTOP> {
        depth: 0,
        max: 0,
        cap,
        too_deep: None,
        stack_limit: false,
        literals: Vec::new(),
    };
    pass.visit_program(program);
    pass
}

fn walk_depth<const BACKSTOP: bool>(program: &Program<'_>, cap: u32) -> Result<u32, TooDeep> {
    let pass = walked::<BACKSTOP>(program, cap);
    match pass.too_deep {
        None => Ok(pass.max),
        Some(span) => Err(TooDeep {
            span,
            stack_limit: pass.stack_limit,
        }),
    }
}

/// `BACKSTOP`: the layer-1 backstop runs at the depth step (a stack read every
/// `l1::BACKSTOP_STEP` levels). Without it the code is the walk of layer 2 alone.
struct DepthPass<const BACKSTOP: bool> {
    depth: u32,
    max: u32,
    cap: u32,
    too_deep: Option<ByteSpan>,
    /// Layer 1: the backstop set `too_deep` (before any node passed the cap).
    stack_limit: bool,
    /// `BACKSTOP` only: the regex literals ([`regex_literals`]).
    literals: Vec<(u32, u32)>,
}

impl<const BACKSTOP: bool> DepthPass<BACKSTOP> {
    /// False once the current path is below the cap: the caller then skips the subtree.
    #[inline]
    fn may_descend(&self) -> bool {
        self.depth <= self.cap
    }
}

impl<'a, const BACKSTOP: bool> Visit<'a> for DepthPass<BACKSTOP> {
    #[inline]
    fn enter_node(&mut self, kind: AstKind<'a>) {
        if BACKSTOP && let AstKind::RegExpLiteral(it) = kind {
            self.literals.push((it.span.start, it.span.end));
        }
        self.depth += 1;
        if self.depth > self.max {
            self.max = self.depth;
            if self.depth > self.cap && self.too_deep.is_none() {
                let span = kind.span();
                self.too_deep = Some(ByteSpan {
                    start: span.start,
                    end: span.end,
                });
            }
        }
        // Layer 1 backstop (l1.rs): on a thread smaller than the budget. With cap 0, no node
        // descends from here, so the walk unwinds.
        if BACKSTOP && self.cap > 0 && crate::l1::backstop(self.depth) {
            self.cap = 0;
            if self.too_deep.is_none() {
                let span = kind.span();
                self.too_deep = Some(ByteSpan {
                    start: span.start,
                    end: span.end,
                });
                self.stack_limit = true;
            }
        }
    }

    #[inline]
    fn leave_node(&mut self, _kind: AstKind<'a>) {
        self.depth -= 1;
    }

    // The 11 gated points. Every cycle of the oxc visitor graph passes through one of them.

    fn visit_expression(&mut self, it: &Expression<'a>) {
        if self.may_descend() {
            walk::walk_expression(self, it);
        }
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if self.may_descend() {
            walk::walk_statement(self, it);
        }
    }

    fn visit_binding_pattern(&mut self, it: &BindingPattern<'a>) {
        if self.may_descend() {
            walk::walk_binding_pattern(self, it);
        }
    }

    fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
        if self.may_descend() {
            walk::walk_assignment_target(self, it);
        }
    }

    fn visit_ts_type(&mut self, it: &TSType<'a>) {
        if self.may_descend() {
            walk::walk_ts_type(self, it);
        }
    }

    // Review R2 A2-1: the cycles of the visitor graph that pass none of the 5 points above
    // (`depth_tests::the_depth_walk_gates_every_visitor_cycle` found them): `a.b.c` as a TS type
    // name and as an import-type qualifier, `namespace a.b.c`, `<a.b.c>`, and nested JSX elements
    // (as a child, or as an attribute value).

    fn visit_ts_type_name(&mut self, it: &oxc_ast::ast::TSTypeName<'a>) {
        if self.may_descend() {
            walk::walk_ts_type_name(self, it);
        }
    }

    fn visit_ts_import_type_qualifier(&mut self, it: &oxc_ast::ast::TSImportTypeQualifier<'a>) {
        if self.may_descend() {
            walk::walk_ts_import_type_qualifier(self, it);
        }
    }

    fn visit_ts_namespace_declaration_body(
        &mut self,
        it: &oxc_ast::ast::TSNamespaceDeclarationBody<'a>,
    ) {
        if self.may_descend() {
            walk::walk_ts_namespace_declaration_body(self, it);
        }
    }

    fn visit_jsx_member_expression_object(
        &mut self,
        it: &oxc_ast::ast::JSXMemberExpressionObject<'a>,
    ) {
        if self.may_descend() {
            walk::walk_jsx_member_expression_object(self, it);
        }
    }

    fn visit_jsx_child(&mut self, it: &oxc_ast::ast::JSXChild<'a>) {
        if self.may_descend() {
            walk::walk_jsx_child(self, it);
        }
    }

    fn visit_jsx_attribute_value(&mut self, it: &oxc_ast::ast::JSXAttributeValue<'a>) {
        if self.may_descend() {
            walk::walk_jsx_attribute_value(self, it);
        }
    }
}

/// T-NO-L0 (test builds only): the env var of a child of the unit-test binary that runs with the
/// layer-0 compare off (`depth_tests::t_no_l0_layers_1_and_2_stop_every_deep_input`).
#[cfg(test)]
pub(crate) const NO_L0_CHILD: &str = "EP9_NO_L0_CHILD";

/// Is the layer-0 compare off? In a test build only in a T-NO-L0 child (its env var set): then the
/// 4 compares (`with_front_end_at`, `compile_eval_at`, `with_script_completion_at`,
/// `compile_function_ctor`) do not reject, so the parse runs past [`PRESCAN_CAP`] and only layers
/// 1 and 2 stop it. [`PRESCAN_CAP`] keeps its value: it sizes the worker stack (stack.rs) and a
/// const assert (probe.rs). No Cargo feature: a build that is not a test build has no bypass.
#[cfg(test)]
pub(crate) fn layer0_off() -> bool {
    std::env::var_os(NO_L0_CHILD).is_some()
}

/// Outside a test build layer 0 is always on.
#[cfg(not(test))]
pub(crate) const fn layer0_off() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use super::*;

    fn depth(src: &str, cap: u32) -> Result<u32, TooDeep> {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, src, SourceType::script())
            .with_config(crate::l1::L1Config::unlimited())
            .parse();
        assert!(!parsed.diagnostics.has_errors(), "{src}");
        check_ast_depth(&parsed.program, cap)
    }

    #[test]
    fn counts_every_ast_node_on_the_path() {
        // Program > ExpressionStatement > NumericLiteral
        assert_eq!(depth("0", 100), Ok(3));
        // Program > ExpressionStatement > ArrayExpression x2 > NumericLiteral
        assert_eq!(depth("[[0]]", 100), Ok(5));
        // Each paren adds a ParenthesizedExpression.
        assert_eq!(depth("((0))", 100), Ok(5));
        assert_eq!(depth("", 100), Ok(1));
    }

    #[test]
    fn the_cap_is_inclusive() {
        assert_eq!(depth("[[0]]", 5), Ok(5));
        let err = depth("[[0]]", 4).unwrap_err();
        // The literal is the first node at depth 5.
        assert_eq!(err.span, ByteSpan { start: 2, end: 3 });
    }

    #[test]
    fn left_deep_chains_stop_at_the_cap() {
        // 200k-term chains: the parser builds them in a loop; the pass must stop near the cap.
        // The default test thread stack (2 MiB) would overflow on a full recursive walk.
        for src in [
            format!("1{}", "+1".repeat(200_000)),
            format!("a{}", ".b".repeat(200_000)),
            format!("f{}", "()".repeat(200_000)),
        ] {
            let result = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || depth(&src, 1_000))
                .unwrap()
                .join()
                .unwrap();
            assert!(result.is_err(), "{result:?}");
        }
    }
}
