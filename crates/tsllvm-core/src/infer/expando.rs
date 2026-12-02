//! Properties a program assigns to a function where the function is declared:
//! `function g() {}` followed by `g.label = "x"`, or the same beside a `const`
//! bound to an arrow. `tsc` reads those assignments as members of the
//! function's own type, and so does this: the members become a layout the
//! function value carries, which is the store `Object.assign` onto a function
//! already writes.
//!
//! Only where `tsc` takes them. The binding is a `function` declaration or an
//! unannotated `const` whose initialiser is a function written there, and the
//! assignment is in the same function body as the binding, so a property set
//! from inside a callback is still one the type does not have.

use std::sync::Arc;
use super::*;
use oxc_ast::AstKind;

pub(super) struct Expando<'a> {
    file: FileId,
    /// The name of a `function` declared at a module's top level, whose value
    /// is its signature in `fns` rather than a binding's type.
    top_fn: Option<&'a str>,
    assigns: Vec<(&'a str, &'a Expression<'a>)>,
}

/// The body a node belongs to, which is what an assignment has to share with
/// the declaration it adds to.
fn container(nodes: &oxc_semantic::AstNodes<'_>, node: oxc_syntax::node::NodeId) -> Option<oxc_syntax::node::NodeId> {
    nodes.ancestor_ids(node).find(|&id| {
        matches!(
            nodes.kind(id),
            AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::StaticBlock(_)
                | AstKind::PropertyDefinition(_)
                | AstKind::Program(_)
        )
    })
}

impl<'a> Infer<'a> {
    pub(super) fn collect_expandos(&mut self) {
        let sem = self.sem();
        let nodes = sem.nodes();
        let scoping = sem.scoping();
        for (at, node) in nodes.iter_enumerated() {
            let AstKind::AssignmentExpression(a) = node.kind() else { continue };
            if a.operator != AssignmentOperator::Assign {
                continue;
            }
            let AssignmentTarget::StaticMemberExpression(m) = &a.left else { continue };
            let Expression::Identifier(object) = &m.object else { continue };
            let Some(local) = object.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()) else {
                continue;
            };
            let declared = scoping.symbol_declaration(local);
            let top_fn = match nodes.kind(declared) {
                AstKind::Function(f) if f.is_declaration() && f.body.is_some() && f.type_parameters.is_none() => {
                    let top = matches!(container(nodes, declared).map(|c| nodes.kind(c)), Some(AstKind::Program(_)));
                    match (top, &f.id) {
                        (true, Some(id)) => Some(id.name.as_str()),
                        (true, None) => continue,
                        (false, _) => None,
                    }
                }
                AstKind::VariableDeclarator(d)
                    if matches!(nodes.parent_kind(declared), AstKind::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const)
                        && matches!(d.id, BindingPattern::BindingIdentifier(_))
                        && d.type_annotation.is_none()
                        && matches!(&d.init, Some(Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))) =>
                {
                    None
                }
                _ => continue,
            };
            if container(nodes, declared) != container(nodes, at) {
                continue;
            }
            let sym = self.global_sym(local);
            let file = self.file;
            self.expandos
                .entry(sym)
                .or_insert_with(|| Expando { file, top_fn, assigns: Vec::new() })
                .assigns
                .push((m.property.name.as_str(), &a.right));
        }
    }

    /// The binding's type with the members its assignments give it, typed
    /// here and now: a binding inside a body is typed where it is declared,
    /// with everything above it in scope.
    pub(super) fn with_expando(&mut self, sym: SymbolId, ty: Ty) -> Ty {
        let Ty::Fn(mut sig) = ty else { return ty };
        if sig.properties.is_some() || !self.expandos.contains_key(&sym) {
            return Ty::Fn(sig);
        }
        Arc::make_mut(&mut sig).properties = self.type_expando(sym);
        Ty::Fn(sig)
    }

    /// Gives a top-level `function` its members, once, typed as the module's
    /// top level types them wherever the first reader is.
    pub(super) fn ensure_fn_expando(&mut self, sym: SymbolId) {
        let Some(e) = self.expandos.get(&sym) else { return };
        let (Some(name), file) = (e.top_fn, e.file) else { return };
        if !self.expandos_settled.insert(sym) {
            return;
        }
        let saved_file = std::mem::replace(&mut self.file, file);
        let saved_scope = std::mem::replace(&mut self.scope, 0);
        let saved_types = std::mem::take(&mut self.type_params);
        let saved_fn = self.cur_fn.take();
        let saved_class = self.cur_class.take();
        let saved_this = std::mem::take(&mut self.this_sym);
        let properties = self.type_expando(sym);
        if let Some(key) = self.fn_key(name).cloned()
            && let Some(sig) = self.a.fns.get_mut(&key)
        {
            sig.properties = properties;
        }
        self.cur_fn = saved_fn;
        self.cur_class = saved_class;
        self.this_sym = saved_this;
        self.file = saved_file;
        self.scope = saved_scope;
        self.type_params = saved_types;
    }

    /// Types every top-level `function`'s members again, now that every
    /// return type they may call is settled, before the bodies are checked.
    pub(super) fn settle_expandos(&mut self) {
        self.expandos_settled.clear();
        let mut top: Vec<SymbolId> = self.expandos.iter().filter(|(_, e)| e.top_fn.is_some()).map(|(s, _)| *s).collect();
        top.sort_unstable();
        for sym in top {
            self.ensure_fn_expando(sym);
        }
    }

    /// One member per name, of what every assignment to it stores. Typed with
    /// nothing reported, since each assignment is checked again where it is
    /// written; a member read inside one of them is of a binding that has none
    /// yet, which is the cycle this stops at.
    fn type_expando(&mut self, sym: SymbolId) -> Option<u32> {
        if !self.expandos_resolving.insert(sym) {
            return None;
        }
        let assigns = self.expandos.get(&sym).map(|e| e.assigns.clone()).unwrap_or_default();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let mut members: Vec<(&'a str, Vec<Ty>)> = Vec::new();
        for (name, value) in assigns {
            let t = self.tc_expr(value, None);
            let asserted = matches!(value, Expression::TSAsExpression(e) if super::expr::is_const_assertion(&e.type_annotation));
            let t = if asserted { t } else { t.widen_lits() };
            match members.iter_mut().find(|(n, _)| *n == name) {
                Some((_, ts)) => ts.push(t),
                None => members.push((name, vec![t])),
            }
        }
        self.quiet = quiet;
        self.expandos_resolving.remove(&sym);
        let mut fields = Vec::new();
        for (name, ts) in members {
            let ty = self.join_types(ts).unwrap_or(Ty::Error);
            fields.push(Field { optional: false, name: name.to_string(), ty, repr: Repr::F64 });
        }
        Some(self.intern_shape(fields))
    }
}

impl<'a> Infer<'a> {
    /// A function written as a `const`'s initialiser that names the binding
    /// in its own body, typed once with nothing reported against a signature
    /// read off its parameters, so that the body sees a function where it
    /// names one: `const tick = () => ++tick.count` and a listener that
    /// removes itself are both this. The binding holds what that first pass
    /// answered, which the real pass has to agree with; `self_typed_agrees`
    /// is where it is held to that.
    pub(super) fn self_typed_fn(&mut self, sym: SymbolId, e: &'a Expression<'a>) -> Option<Ty> {
        let (params, generic) = match e {
            Expression::ArrowFunctionExpression(f) => (&f.params, f.type_parameters.is_some()),
            Expression::FunctionExpression(f) => (&f.params, f.type_parameters.is_some()),
            _ => return None,
        };
        if generic || params.rest.is_some() || params.items.iter().any(|p| p.type_annotation.is_none()) {
            return None;
        }
        let base = self.graph.unit(self.file).sym_base;
        let idx = sym.index().checked_sub(base)?;
        let sem = self.sem();
        if idx >= sem.scoping().symbols_len() {
            return None;
        }
        let local = SymbolId::from_usize(idx);
        let span = e.span();
        let named = sem.scoping().get_resolved_reference_ids(local).iter().any(|&r| {
            let at = sem.nodes().kind(sem.scoping().get_reference(r).node_id()).span();
            span.start <= at.start && at.end <= span.end
        });
        if !named {
            return None;
        }
        let min = super::decl::required_args(params);
        let types = self.param_types(params);
        let provisional = self.with_expando(sym, Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(types, Ty::Void, min, false))));
        self.set_var_ty(sym, provisional);
        let quiet = std::mem::replace(&mut self.quiet, true);
        let first = self.tc_expr(e, None);
        self.quiet = quiet;
        let first = self.with_expando(sym, first);
        self.set_var_ty(sym, first.clone());
        Some(first)
    }

    /// The real pass answered what the body was typed against, or the body
    /// used a return type it was itself deciding.
    pub(super) fn self_typed_agrees(&mut self, first: &Ty, got: &Ty, name: &str, span: Span) {
        let (Ty::Fn(a), Ty::Fn(b)) = (first, got) else { return };
        if a.ret != b.ret {
            self.err(
                span,
                format!("`{name}` is called in what it returns, so its return type is read off itself; give it one"),
            );
        }
    }
}
