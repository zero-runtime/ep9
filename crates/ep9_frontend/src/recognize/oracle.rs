//! The facts of the recognizer from the full scope analysis (test builds and debug builds): what
//! [`super::recognize`] must have found.

use std::collections::{BTreeSet, HashMap};

use oxc_ast::ast::{Function, Program};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::ScopeFlags;

use super::{ARGUMENTS, HOME_OBJECT, NEW_TARGET, Recognized, SUPER_CALL, THIS};
use crate::scope::{FunctionKind, RefKind, Resolution, ScopeAnalysis};

/// One skipped body, in a form to compare.
#[derive(Debug, PartialEq, Eq)]
struct Facts {
    body_open: u32,
    body_close: u32,
    keep_to: u32,
    uses: u8,
    free: BTreeSet<String>,
}

/// The first difference between `r` and the facts that the full analysis `sa` of `program` gives,
/// as text. `text` is their source.
pub(crate) fn check(
    text: &str,
    r: &Recognized,
    program: &Program<'_>,
    sa: &ScopeAnalysis,
) -> Result<(), String> {
    let expected = facts(r, program, sa);
    for (i, f) in r.functions.iter().enumerate() {
        let free: Vec<&str> = r.free(text, f).collect();
        let found = Facts {
            body_open: f.body_open,
            body_close: f.body_close,
            keep_to: f.keep_to,
            uses: f.uses,
            free: free.iter().map(|&n| n.to_owned()).collect(),
        };
        if found.free.len() != free.len() {
            return Err(format!("body {i}: a free name twice: {free:?}"));
        }
        match expected.get(i) {
            Some(e) if *e == found => {}
            e => return Err(format!("body {i}: found {found:?}, expected {e:?}")),
        }
    }
    if r.functions.len() != expected.len() {
        return Err(format!(
            "{} bodies found, expected {}",
            r.functions.len(),
            expected.len()
        ));
    }
    Ok(())
}

/// The body of each function node by the start of the node: its range and where the directives
/// end when one is `"use strict"`.
#[derive(Default)]
struct Bodies(HashMap<u32, (u32, u32, Option<u32>)>);

impl<'a> Visit<'a> for Bodies {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(body) = &it.body {
            let strict = body
                .has_use_strict_directive()
                .then(|| body.directives.last().map(|d| d.span.end))
                .flatten();
            self.0
                .insert(it.span.start, (body.span.start, body.span.end - 1, strict));
        }
        walk::walk_function(self, it, flags);
    }
}

fn facts(r: &Recognized, program: &Program<'_>, sa: &ScopeAnalysis) -> Vec<Facts> {
    let mut bodies = Bodies::default();
    bodies.visit_program(program);
    let functions = sa.functions();
    // The skipped function whose body, or whose own parameters, hold each function. A function in
    // a parameter list is skipped itself (or an arrow), and its body is no part of the list.
    let mut owner: Vec<Option<usize>> = vec![None; functions.len()];
    let mut out: Vec<Facts> = Vec::new();
    for (i, f) in functions.iter().enumerate() {
        let around = f.parent.and_then(|p| owner[p.index()]);
        let in_body = around.is_some_and(|o| {
            let o = &out[o];
            (o.body_open..o.body_close).contains(&f.span.start)
        });
        let has_facts = !matches!(
            f.kind,
            FunctionKind::Script | FunctionKind::Module | FunctionKind::Arrow
        );
        let skipped = !in_body && has_facts && !f.kind.is_synthetic();
        owner[i] = around;
        if skipped
            && let Some(&(body_open, body_close, strict)) = bodies.0.get(&f.span.start)
            && !r.is_eager(body_open)
        {
            owner[i] = Some(out.len());
            out.push(Facts {
                body_open,
                body_close,
                keep_to: strict.unwrap_or(body_open + 1),
                uses: 0,
                free: BTreeSet::new(),
            });
        }
    }
    // The function whose `this` a reference in `f` reads.
    let receiver = |mut f: usize| {
        while functions[f].kind == FunctionKind::Arrow {
            f = functions[f].parent.map_or(0, |p| p.index());
        }
        f
    };
    for r in sa.references() {
        let f = r.function.index();
        let Some(o) = owner[f] else { continue };
        let facts = &mut out[o];
        if !(facts.body_open..facts.body_close).contains(&r.span.start) {
            continue;
        }
        // The owner itself, not a function in its body.
        let own =
            owner[receiver(f)] == Some(o) && functions[receiver(f)].span.start < facts.body_open;
        let bound_here = match r.resolution {
            Resolution::Binding { binding, .. } => {
                let scope = sa.scope(sa.binding(binding).scope);
                owner[scope.function.index()] == Some(o)
            }
            _ => false,
        };
        let name = sa.name(r.name);
        match r.kind {
            RefKind::This if own => facts.uses |= THIS,
            RefKind::NewTarget if own => facts.uses |= NEW_TARGET,
            RefKind::HomeObject if own => facts.uses |= HOME_OBJECT,
            RefKind::Callee if own => facts.uses |= SUPER_CALL,
            RefKind::This | RefKind::NewTarget | RefKind::HomeObject | RefKind::Callee => {}
            // Such a function is joined, or its class stands in the same arrow function, which
            // compiles before it.
            RefKind::PrivateName => {}
            _ if bound_here => {
                let mine = |b| {
                    functions[sa.scope(sa.binding(b).scope).function.index()]
                        .span
                        .start
                };
                if name == "arguments"
                    && matches!(r.resolution, Resolution::Binding { binding, .. }
                        if mine(binding) < facts.body_open)
                {
                    facts.uses |= ARGUMENTS;
                }
            }
            _ => {
                facts.free.insert(name.to_owned());
            }
        }
    }
    // The scope pass gives an outer function first; the facts go by the bodies.
    out.sort_by_key(|f| f.body_open);
    out
}
