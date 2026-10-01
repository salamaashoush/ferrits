//! `resolveCall`: which signature a call or `new` picks and what it
//! answers. As `tsc` does it, arguments that are not context sensitive are
//! typed first and inferred from, the signature is chosen and instantiated,
//! and only then are function arguments typed against the parameters they
//! were passed to, and inferred from again.

use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::mapper::Mapper;
use crate::symbol::{Decl, FileId};
use crate::types::*;

impl<'a> Checker<'a> {
    pub(crate) fn check_call_expression(&mut self, f: FileId, c: &'a CallExpression<'a>) -> TypeId {
        if matches!(c.callee, Expression::Super(_)) {
            self.check_arguments_plain(f, &c.arguments);
            return self.void;
        }
        let callee = self.check_expression_cached(f, &c.callee);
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
        let callee = self.check_expression_cached(f, &n.callee);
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
                    self.check_expression_cached(f, &s.argument);
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        self.check_expression_cached(f, e);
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
        // call is being resolved gets the uninstantiated candidate.
        self.resolved_signatures.insert(key, None);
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
                arg_types.push(Some(self.check_expression_cached(f, e)));
            }
        }
        let candidates: Vec<SignatureId> = sigs.iter().copied().filter(|s| self.has_correct_arity(*s, args.len())).collect();
        let candidates = if candidates.is_empty() { sigs } else { candidates };
        let mut chosen = None;
        for &cand in &candidates {
            let inst = self.instantiate_candidate(cand, type_args, &arg_types);
            self.resolved_signatures.insert(key, Some(inst));
            if self.arguments_applicable(inst, &arg_types) {
                chosen = Some((cand, inst));
                break;
            }
        }
        let (cand, mut inst) = chosen.unwrap_or_else(|| {
            let c = candidates[0];
            let i = self.instantiate_candidate(c, type_args, &arg_types);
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
            arg_types[i] = Some(self.check_expression_cached(f, e));
            changed = true;
        }
        if changed && !self.signature(cand).type_parameters.is_empty() && type_args.is_empty() {
            inst = self.instantiate_candidate(cand, type_args, &arg_types);
            self.resolved_signatures.insert(key, Some(inst));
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
    fn instantiate_candidate(&mut self, s: SignatureId, type_args: &[TypeId], arg_types: &[Option<TypeId>]) -> SignatureId {
        let params = self.signature(s).type_parameters.clone();
        if params.is_empty() {
            return s;
        }
        let targets = if !type_args.is_empty() {
            self.fill_missing_type_arguments(&params, type_args.to_vec())
        } else {
            self.infer_type_arguments(s, &params, arg_types)
        };
        let m = self.mapper(Mapper::Array { sources: params, targets });
        let inst = self.instantiate_signature(s, m);
        // An instantiated signature has no type parameters of its own left.
        self.signatures[inst.0 as usize].type_parameters.clear();
        inst
    }

    /// `inferTypeArguments`: each type parameter's candidates from the
    /// argument types against the parameter types, then
    /// `getInferredType`.
    fn infer_type_arguments(&mut self, s: SignatureId, params: &[TypeId], arg_types: &[Option<TypeId>]) -> Vec<TypeId> {
        let mut inferences: FxHashMap<TypeId, Vec<TypeId>> = FxHashMap::default();
        for tp in params {
            inferences.insert(*tp, Vec::new());
        }
        for (i, a) in arg_types.iter().enumerate() {
            let Some(a) = a else { continue };
            let Some(p) = self.signature_parameter_type(s, i) else { continue };
            self.infer_from_types(*a, p, &mut inferences, 0);
        }
        let mut out = Vec::new();
        for (i, tp) in params.iter().enumerate() {
            let candidates = inferences.get(tp).cloned().unwrap_or_default();
            let t = if candidates.is_empty() {
                match self.default_of_type_parameter(*tp) {
                    Some(d) => {
                        let m = self.mapper(Mapper::Array { sources: params[..i].to_vec(), targets: out.clone() });
                        self.instantiate_type(d, Some(m))
                    }
                    None => self.unknown,
                }
            } else {
                let primitive_constraint = self
                    .constraint_of_type_parameter(*tp)
                    .is_some_and(|c| self.maybe_type_of_kind(c, TypeFlags::PRIMITIVE | TypeFlags::INDEX));
                let widened: Vec<TypeId> =
                    if primitive_constraint { candidates } else { candidates.iter().map(|c| self.get_widened_literal_type(*c)).collect() };
                self.get_union_type_ex(&widened, crate::checker::UnionReduction::Subtype, None, None)
            };
            out.push(t);
        }
        out
    }

    /// `inferFromTypes`, the structural part: a type parameter target takes
    /// the source as a candidate; unions, references, object members and
    /// signatures are walked in step.
    pub(crate) fn infer_from_types(&mut self, source: TypeId, target: TypeId, inferences: &mut FxHashMap<TypeId, Vec<TypeId>>, depth: u32) {
        if depth > 8 || source == target {
            return;
        }
        if let Some(c) = inferences.get_mut(&target) {
            if !c.contains(&source) {
                c.push(source);
            }
            return;
        }
        let tf = self.flags(target);
        if tf.intersects(TypeFlags::UNION) {
            // Infer to the members that are type parameters from what the
            // other members do not already match.
            let members = self.ty(target).types().to_vec();
            let (vars, fixed): (Vec<TypeId>, Vec<TypeId>) = members.iter().partition(|m| inferences.contains_key(m));
            let source_members = if self.flags(source).intersects(TypeFlags::UNION) { self.ty(source).types().to_vec() } else { vec![source] };
            let remaining: Vec<TypeId> = source_members
                .into_iter()
                .filter(|s| !fixed.iter().any(|t| self.is_type_identical_or_literal_of(*s, *t)))
                .collect();
            for t in &fixed {
                for s in &remaining {
                    self.infer_from_types(*s, *t, inferences, depth + 1);
                }
            }
            if vars.len() == 1 && !remaining.is_empty() {
                let rest = self.get_union_type(&remaining);
                self.infer_from_types(rest, vars[0], inferences, depth + 1);
            }
            return;
        }
        if self.flags(source).intersects(TypeFlags::UNION) {
            let members = self.ty(source).types().to_vec();
            for m in members {
                self.infer_from_types(m, target, inferences, depth + 1);
            }
            return;
        }
        if tf.intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(target).types().to_vec();
            for m in members {
                self.infer_from_types(source, m, inferences, depth + 1);
            }
            return;
        }
        let (sd, td) = (self.ty(source).data.clone(), self.ty(target).data.clone());
        if let (TypeData::Object(ObjectKind::Reference { target: st, args: sa }), TypeData::Object(ObjectKind::Reference { target: tt, args: ta })) = (&sd, &td)
            && st == tt
        {
            for (s, t) in sa.iter().zip(ta) {
                self.infer_from_types(*s, *t, inferences, depth + 1);
            }
            return;
        }
        // A tuple or array source against an array target: the elements.
        if let Some(te) = self.array_element_type(target) {
            if let Some(se) = self.array_element_type(source) {
                self.infer_from_types(se, te, inferences, depth + 1);
                return;
            }
            if let TypeData::Object(ObjectKind::Reference { target: st, args }) = &sd
                && matches!(self.ty(*st).data, TypeData::Object(ObjectKind::TupleTarget { .. }))
            {
                let u = self.get_union_type(args);
                self.infer_from_types(u, te, inferences, depth + 1);
                return;
            }
        }
        if !self.flags(source).intersects(TypeFlags::OBJECT) || !tf.intersects(TypeFlags::OBJECT) {
            return;
        }
        // Properties, signatures and index signatures, member by member.
        let target_props = self.get_properties_of_type(target);
        for p in target_props {
            let name = self.symbols.get(p).name.clone();
            if let Some(sp) = self.get_property_of_type(source, &name) {
                let st = self.get_type_of_symbol(sp);
                let tt = self.get_type_of_symbol(p);
                self.infer_from_types(st, tt, inferences, depth + 1);
            }
        }
        let sr = self.resolve_structured_type_members(source);
        let tr = self.resolve_structured_type_members(target);
        for (ss, ts) in sr.call_signatures.iter().zip(&tr.call_signatures) {
            self.infer_from_signatures(*ss, *ts, inferences, depth + 1);
        }
        for (ss, ts) in sr.construct_signatures.iter().zip(&tr.construct_signatures) {
            self.infer_from_signatures(*ss, *ts, inferences, depth + 1);
        }
        for ti in &tr.index_infos {
            if let Some(si) = sr.index_infos.iter().find(|i| i.key == ti.key) {
                self.infer_from_types(si.value, ti.value, inferences, depth + 1);
            }
        }
    }

    fn infer_from_signatures(&mut self, source: SignatureId, target: SignatureId, inferences: &mut FxHashMap<TypeId, Vec<TypeId>>, depth: u32) {
        let n = self.signature(source).parameters.len().min(self.signature(target).parameters.len());
        for i in 0..n {
            let (Some(s), Some(t)) = (self.signature_parameter_type(source, i), self.signature_parameter_type(target, i)) else { continue };
            self.infer_from_types(s, t, inferences, depth + 1);
        }
        let sr = self.return_type_of_signature(source);
        let tr = self.return_type_of_signature(target);
        self.infer_from_types(sr, tr, inferences, depth + 1);
    }

    fn is_type_identical_or_literal_of(&self, s: TypeId, t: TypeId) -> bool {
        s == t || self.get_regular_type(s) == t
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
            let m = self.mapper(Mapper::Array { sources: params, targets: args.to_vec() });
            let inst = self.instantiate_signature(s, m);
            self.signatures[inst.0 as usize].type_parameters.clear();
            calls.push(inst);
        }
        if calls.is_empty() {
            return t;
        }
        self.anonymous_with_signatures(calls, Vec::new())
    }
}
