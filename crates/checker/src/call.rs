//! `resolveCall`: which signature a call or `new` picks and what it
//! answers. As `tsc` does it, arguments that are not context sensitive are
//! typed first and inferred from, the signature is chosen and instantiated,
//! and only then are function arguments typed against the parameters they
//! were passed to, and inferred from again.

use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::symbol::{Decl, FileId};
use crate::types::*;

impl<'a> Checker<'a> {
    pub(crate) fn check_call_expression(&mut self, f: FileId, c: &'a CallExpression<'a>) -> TypeId {
        if matches!(c.callee, Expression::Super(_)) {
            self.check_arguments_plain(f, &c.arguments);
            return self.void;
        }
        let callee = self.check_expression(f, &c.callee);
        let type_args: Vec<TypeId> = match &c.type_arguments {
            Some(a) => a.params.iter().map(|t| self.get_type_from_type_node(f, t)).collect(),
            None => Vec::new(),
        };
        match self.resolve_call(f, c.node_id(), callee, &c.arguments, &type_args, false) {
            Some(sig) => self.return_type_of_signature(sig),
            None => {
                let present = self.get_non_nullable_type(callee);
                if self.flags(present).intersects(TypeFlags::ANY) { self.any } else { self.error }
            }
        }
    }

    pub(crate) fn check_new_expression(&mut self, f: FileId, n: &'a NewExpression<'a>) -> TypeId {
        let callee = self.check_expression(f, &n.callee);
        let type_args: Vec<TypeId> = match &n.type_arguments {
            Some(a) => a.params.iter().map(|t| self.get_type_from_type_node(f, t)).collect(),
            None => Vec::new(),
        };
        match self.resolve_call(f, n.node_id(), callee, &n.arguments, &type_args, true) {
            Some(sig) => self.return_type_of_signature(sig),
            None => {
                if self.flags(callee).intersects(TypeFlags::ANY) { self.any } else { self.error }
            }
        }
    }

    fn check_arguments_plain(&mut self, f: FileId, args: &'a [Argument<'a>]) {
        for a in args {
            match a {
                Argument::SpreadElement(s) => {
                    self.check_expression(f, &s.argument);
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        self.check_expression(f, e);
                    }
                }
            }
        }
    }

    /// The answer of calling a value with no arguments to look at, a tagged
    /// template's tag.
    pub(crate) fn call_result_of_type(&mut self, callee: TypeId, _args: &[TypeId]) -> TypeId {
        let apparent = self.apparent_type(callee);
        if self.flags(apparent).intersects(TypeFlags::ANY) {
            return self.any;
        }
        let r = self.resolve_structured_type_members(apparent);
        match r.call_signatures.first() {
            Some(s) => self.return_type_of_signature(*s),
            None => self.error,
        }
    }

    /// The signature a call picked, cached by its node so an argument's
    /// contextual type can read it.
    pub(crate) fn resolve_call(
        &mut self,
        f: FileId,
        node: NodeId,
        callee: TypeId,
        args: &'a [Argument<'a>],
        type_args: &[TypeId],
        is_new: bool,
    ) -> Option<SignatureId> {
        let key = Self::decl(f, node);
        if let Some(s) = self.resolved_signatures.get(&key) {
            return *s;
        }
        // Resolving: an argument asking for its contextual type while the
        // call is being resolved gets the uninstantiated candidate. The
        // resolutions under way are set aside, so a symbol whose type the
        // call needs through its own argument is resolved afresh rather than
        // read as a circularity (`getResolvedSignature`).
        self.resolved_signatures.insert(key, None);
        let save_resolution_start = self.resolution_start;
        self.resolution_start = self.resolving.len();
        let result = self.resolve_call_worker(f, node, callee, args, type_args, is_new);
        self.resolution_start = save_resolution_start;
        result
    }

    fn resolve_call_worker(
        &mut self,
        f: FileId,
        node: NodeId,
        callee: TypeId,
        args: &'a [Argument<'a>],
        type_args: &[TypeId],
        is_new: bool,
    ) -> Option<SignatureId> {
        let key = Self::decl(f, node);
        let apparent = {
            let t = self.get_non_nullable_type(callee);
            self.apparent_type(t)
        };
        let sigs = if self.flags(apparent).intersects(TypeFlags::ANY) {
            Vec::new()
        } else {
            let r = self.resolve_structured_type_members(apparent);
            if is_new { r.construct_signatures } else { r.call_signatures }
        };
        if sigs.is_empty() {
            self.check_arguments_plain(f, args);
            return None;
        }
        // Pass one: the arguments a contextual type cannot change.
        let mut arg_types: Vec<Option<TypeId>> = Vec::with_capacity(args.len());
        for a in args {
            let e = match a {
                Argument::SpreadElement(s) => &s.argument,
                other => match other.as_expression() {
                    Some(e) => e,
                    None => {
                        arg_types.push(None);
                        continue;
                    }
                },
            };
            if self.is_context_sensitive(e) {
                arg_types.push(None);
            } else {
                arg_types.push(Some(self.check_expression(f, e)));
            }
        }
        let candidates: Vec<SignatureId> = sigs.iter().copied().filter(|s| self.has_correct_arity(*s, args.len())).collect();
        let candidates = if candidates.is_empty() { sigs } else { candidates };
        let mut chosen = None;
        for &cand in &candidates {
            let inst = self.instantiate_candidate(f, node, cand, type_args, &arg_types);
            self.resolved_signatures.insert(key, Some(inst));
            if self.arguments_applicable(inst, &arg_types) {
                chosen = Some((cand, inst));
                break;
            }
        }
        let (cand, mut inst) = chosen.unwrap_or_else(|| {
            let c = candidates[0];
            let i = self.instantiate_candidate(f, node, c, type_args, &arg_types);
            (c, i)
        });
        self.resolved_signatures.insert(key, Some(inst));
        // Pass two: function arguments, typed against the parameters they
        // were passed to, then inferred from.
        let mut changed = false;
        for (i, a) in args.iter().enumerate() {
            if arg_types[i].is_some() {
                continue;
            }
            let Some(e) = (match a {
                Argument::SpreadElement(s) => Some(&s.argument),
                other => other.as_expression(),
            }) else {
                continue;
            };
            arg_types[i] = Some(self.check_expression(f, e));
            changed = true;
        }
        if changed && !self.signature(cand).type_parameters.is_empty() && type_args.is_empty() {
            inst = self.instantiate_candidate(f, node, cand, type_args, &arg_types);
            self.resolved_signatures.insert(key, Some(inst));
        }
        // A resolution flow analysis asked for may rest on a loop's
        // incomplete types, so it is not kept.
        if !self.flow.loop_stack.is_empty() {
            self.resolved_signatures.remove(&key);
        }
        Some(inst)
    }

    /// `isContextSensitive`: a function expression with a parameter its
    /// position must type, or a literal holding one.
    pub(crate) fn is_context_sensitive(&self, e: &Expression<'_>) -> bool {
        match e {
            Expression::ArrowFunctionExpression(a) => a.params.items.iter().any(|p| p.type_annotation.is_none()),
            Expression::FunctionExpression(func) => func.params.items.iter().any(|p| p.type_annotation.is_none()),
            Expression::ParenthesizedExpression(p) => self.is_context_sensitive(&p.expression),
            Expression::ObjectExpression(o) => o.properties.iter().any(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => self.is_context_sensitive(&p.value),
                ObjectPropertyKind::SpreadProperty(_) => false,
            }),
            Expression::ArrayExpression(a) => a.elements.iter().any(|el| el.as_expression().is_some_and(|x| self.is_context_sensitive(x))),
            Expression::ConditionalExpression(c) => self.is_context_sensitive(&c.consequent) || self.is_context_sensitive(&c.alternate),
            _ => false,
        }
    }

    fn has_correct_arity(&self, s: SignatureId, count: usize) -> bool {
        let sig = self.signature(s);
        count >= sig.min_argument_count && (sig.has_rest || count <= sig.parameters.len())
    }

    fn arguments_applicable(&mut self, s: SignatureId, arg_types: &[Option<TypeId>]) -> bool {
        for (i, a) in arg_types.iter().enumerate() {
            let Some(a) = a else { continue };
            let Some(p) = self.signature_parameter_type(s, i) else { return false };
            if !self.is_type_assignable_to(*a, p) {
                return false;
            }
        }
        true
    }

    /// A candidate instantiated with the type arguments written, or those
    /// inferred from the arguments typed so far.
    fn instantiate_candidate(&mut self, f: FileId, node: NodeId, s: SignatureId, type_args: &[TypeId], arg_types: &[Option<TypeId>]) -> SignatureId {
        let params = self.signature(s).type_parameters.clone();
        if params.is_empty() {
            return s;
        }
        let targets = if !type_args.is_empty() {
            self.fill_missing_type_arguments(&params, type_args.to_vec())
        } else {
            self.infer_type_arguments(f, node, s, &params, arg_types)
        };
        self.get_signature_instantiation(s, targets)
    }

    /// `inferTypeArguments`: the contextual type into the return type at
    /// the lowest priority, then each argument into its parameter.
    fn infer_type_arguments(&mut self, f: FileId, node: NodeId, s: SignatureId, params: &[TypeId], arg_types: &[Option<TypeId>]) -> Vec<TypeId> {
        let ctx = self.new_inference_context(params, Some(s), crate::inference::IF_NONE, None);
        if let Some(contextual) = self.get_contextual_type(f, node) {
            let ret = self.return_type_of_signature(s);
            if self.could_contain_type_variables(ret, &mut FxHashMap::default()) {
                self.infer_types(ctx, contextual, ret, crate::inference::P_RETURN_TYPE, false);
            }
        }
        for (i, a) in arg_types.iter().enumerate() {
            let Some(a) = a else { continue };
            let Some(p) = self.signature_parameter_type(s, i) else { continue };
            self.infer_types(ctx, *a, p, crate::inference::P_NONE, false);
        }
        self.get_inferred_types(ctx)
    }

    /// The type an argument at `index` of a call is expected to have.
    pub(crate) fn contextual_argument_type(&mut self, f: FileId, call: NodeId, index: usize) -> Option<TypeId> {
        let key: Decl = Self::decl(f, call);
        let sig = match self.resolved_signatures.get(&key) {
            Some(Some(s)) => *s,
            Some(None) => return None,
            None => {
                // Not resolved yet: check the call, which resolves it.
                let e = self.call_expression_at(f, call)?;
                self.check_expression_cached(f, e);
                (*self.resolved_signatures.get(&key)?)?
            }
        };
        self.signature_parameter_type(sig, index)
    }

    fn call_expression_at(&self, f: FileId, call: NodeId) -> Option<&'a Expression<'a>> {
        let nodes = self.sem(f).nodes();
        let parent = nodes.parent_id(call);
        let found = |e: &'a Expression<'a>| if e.node_id() == call { Some(e) } else { None };
        match nodes.kind(parent) {
            oxc_ast::AstKind::ExpressionStatement(s) => found(&s.expression),
            oxc_ast::AstKind::VariableDeclarator(v) => v.init.as_ref().and_then(found),
            oxc_ast::AstKind::ReturnStatement(r) => r.argument.as_ref().and_then(found),
            oxc_ast::AstKind::ParenthesizedExpression(p) => found(&p.expression),
            oxc_ast::AstKind::AwaitExpression(a) => found(&a.argument),
            _ => None,
        }
    }

    /// `f<T>` without a call: each signature instantiated with the type
    /// arguments.
    pub(crate) fn instantiate_type_with_type_arguments(&mut self, t: TypeId, args: &[TypeId]) -> TypeId {
        let r = self.resolve_structured_type_members(t);
        let mut calls = Vec::new();
        for s in r.call_signatures {
            let params = self.signature(s).type_parameters.clone();
            if params.len() != args.len() {
                continue;
            }
            calls.push(self.get_signature_instantiation(s, args.to_vec()));
        }
        if calls.is_empty() {
            return t;
        }
        self.anonymous_with_signatures(calls, Vec::new())
    }
}
