//! `resolveCall` and what feeds it, from `checker.go`: which signature a
//! call or `new` picks, the type arguments inferred for it, and the
//! contextual types its arguments are checked against while it is chosen.
//! Arguments that are context sensitive are left out of the first round of
//! inference and checked once a candidate has been instantiated from the
//! rest, exactly as `chooseOverload` does it.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::expr::CheckMode;
use crate::inference::{IF_NO_DEFAULT, IF_NONE, IF_SKIPPED_GENERIC_FUNCTION, InferenceContextId, P_NONE, P_RETURN_TYPE};
use crate::relater::Relation;
use crate::symbol::{Decl, FileId};
use crate::types::*;

/// One argument as `getEffectiveCallArguments` answers it: written, a
/// spread, or an element of a spread tuple.
#[derive(Clone, Copy)]
pub(crate) enum Arg<'a> {
    Expr(&'a Expression<'a>),
    Spread(&'a SpreadElement<'a>),
    /// `SyntheticExpression`.
    Synthetic {
        node: NodeId,
        t: TypeId,
        spread: bool,
    },
}

impl Arg<'_> {
    pub(crate) fn node_id(&self) -> NodeId {
        match self {
            Arg::Expr(e) => e.node_id(),
            Arg::Spread(s) => s.node_id(),
            Arg::Synthetic { node, .. } => *node,
        }
    }

    /// `isSpreadArgument`.
    fn is_spread(&self) -> bool {
        matches!(self, Arg::Spread(_) | Arg::Synthetic { spread: true, .. })
    }
}

/// `CallState`.
struct CallState<'a> {
    node: NodeId,
    args: Vec<Arg<'a>>,
    type_arguments: Option<&'a TSTypeParameterInstantiation<'a>>,
    candidates: Vec<SignatureId>,
    arg_check_mode: CheckMode,
    is_single_non_generic_candidate: bool,
}

impl<'a> Checker<'a> {
    pub(crate) fn check_call_expression(&mut self, f: FileId, c: &'a CallExpression<'a>, mode: CheckMode) -> TypeId {
        self.check_call_like(f, c.node_id(), false, matches!(c.callee, Expression::Super(_)), mode)
    }

    pub(crate) fn check_new_expression(&mut self, f: FileId, n: &'a NewExpression<'a>, mode: CheckMode) -> TypeId {
        self.check_call_like(f, n.node_id(), true, false, mode)
    }

    /// `checkCallExpression`.
    fn check_call_like(&mut self, f: FileId, node: NodeId, is_new: bool, is_super: bool, mode: CheckMode) -> TypeId {
        let signature = self.get_resolved_signature(f, node, mode);
        if signature == self.resolving_signature {
            return self.silent_never;
        }
        if is_super {
            return self.void;
        }
        if is_new {
            let sig = self.signature(signature);
            if sig.declaration.is_some() && !sig.is_construct {
                return self.any;
            }
        }
        let mut return_type = self.return_type_of_signature(signature);
        if let AstKind::CallExpression(c) = self.sem(f).nodes().kind(node) {
            return_type = self.chain_call_return_type(f, c, return_type);
        }
        if self.flags(return_type).intersects(TypeFlags::ES_SYMBOL_LIKE)
            && let AstKind::CallExpression(c) = self.sem(f).nodes().kind(node)
            && self.is_symbol_or_symbol_for_call(f, c)
        {
            let nodes = self.sem(f).nodes();
            let mut parent = nodes.parent_id(node);
            while matches!(nodes.kind(parent), AstKind::ParenthesizedExpression(_)) {
                parent = nodes.parent_id(parent);
            }
            return self.es_symbol_like_type_for_node(f, parent);
        }
        return_type
    }

    /// `getResolvedSignature`. A resolution that flow analysis asked for
    /// is not kept, since it may rest on a loop's incomplete types.
    pub(crate) fn get_resolved_signature(&mut self, f: FileId, node: NodeId, mode: CheckMode) -> SignatureId {
        let key = Self::decl(f, node);
        let cached = self.resolved_signatures.get(&key).copied();
        if let Some(Some(s)) = cached {
            return s;
        }
        let save_resolution_start = self.resolution_start;
        if cached.is_none() {
            self.resolution_start = self.resolving.len();
        }
        self.resolved_signatures.insert(key, None);
        let mut result = self.resolve_signature(f, node, mode);
        self.resolution_start = save_resolution_start;
        if result != self.resolving_signature {
            if let Some(Some(s)) = self.resolved_signatures.get(&key) {
                result = *s;
            }
            if mode == CheckMode::NORMAL && self.flow.loop_stack.is_empty() {
                self.resolved_signatures.insert(key, Some(result));
            } else {
                match cached {
                    Some(c) => self.resolved_signatures.insert(key, c),
                    None => self.resolved_signatures.remove(&key),
                };
            }
        } else {
            match cached {
                Some(c) => self.resolved_signatures.insert(key, c),
                None => self.resolved_signatures.remove(&key),
            };
        }
        result
    }

    /// `resolveSignature`.
    fn resolve_signature(&mut self, f: FileId, node: NodeId, mode: CheckMode) -> SignatureId {
        match self.sem(f).nodes().kind(node) {
            AstKind::CallExpression(c) => self.resolve_call_expression(f, c, mode),
            AstKind::NewExpression(n) => self.resolve_new_expression(f, n, mode),
            AstKind::TaggedTemplateExpression(t) => self.resolve_tagged_template_expression(f, t, mode),
            AstKind::BinaryExpression(b) if b.operator == BinaryOperator::Instanceof => self.resolve_instanceof_expression(f, b, mode),
            _ => self.unknown_signature,
        }
    }

    /// `resolveInstanceofExpression`.
    fn resolve_instanceof_expression(&mut self, f: FileId, b: &'a BinaryExpression<'a>, mode: CheckMode) -> SignatureId {
        let right = self.check_expression(f, &b.right);
        if !self.flags(right).intersects(TypeFlags::ANY)
            && let Some(method) = self.has_instance_method_of_object_type(right)
        {
            let apparent = self.apparent_type(method);
            if self.is_error_type(apparent) {
                return self.resolve_error_call(f, b.node_id());
            }
            let call_signatures = self.get_signatures_of_type(apparent, false);
            let construct_count = self.get_signatures_of_type(apparent, true).len();
            if self.is_untyped_function_call(method, apparent, call_signatures.len(), construct_count) {
                return self.resolve_untyped_call(f, b.node_id());
            }
            if !call_signatures.is_empty() {
                return self.resolve_call(f, b.node_id(), call_signatures, mode);
            }
        }
        self.any_signature
    }

    /// `resolveTaggedTemplateExpression`.
    fn resolve_tagged_template_expression(&mut self, f: FileId, t: &'a TaggedTemplateExpression<'a>, mode: CheckMode) -> SignatureId {
        let tag = self.check_expression(f, &t.tag);
        let apparent = self.apparent_type(tag);
        if self.is_error_type(apparent) {
            return self.resolve_error_call(f, t.node_id());
        }
        let call_signatures = self.get_signatures_of_type(apparent, false);
        let construct_count = self.get_signatures_of_type(apparent, true).len();
        if self.is_untyped_function_call(tag, apparent, call_signatures.len(), construct_count) {
            return self.resolve_untyped_call(f, t.node_id());
        }
        if call_signatures.is_empty() {
            return self.resolve_error_call(f, t.node_id());
        }
        self.resolve_call(f, t.node_id(), call_signatures, mode)
    }

    /// `resolveCallExpression`.
    fn resolve_call_expression(&mut self, f: FileId, c: &'a CallExpression<'a>, mode: CheckMode) -> SignatureId {
        if matches!(c.callee, Expression::Super(_)) {
            let super_type = self.check_expression(f, &c.callee);
            if self.flags(super_type).intersects(TypeFlags::ANY) && super_type != self.error {
                for a in &c.arguments {
                    if let Some(e) = a.as_expression() {
                        self.check_expression(f, e);
                    }
                }
                return self.any_signature;
            }
            // The candidates are the base constructor's signatures of the
            // arity the `extends` clause's type arguments give.
            if super_type != self.error
                && let Some((cf, heritage)) = self.containing_class_heritage(f, c.node_id())
            {
                let args: Vec<TypeId> = match &heritage.type_arguments {
                    Some(a) => a.params.iter().map(|x| self.get_type_from_type_node(cf, x)).collect(),
                    None => Vec::new(),
                };
                let constructors = self.get_instantiated_constructors_for_type_arguments(super_type, args);
                return self.resolve_call(f, c.node_id(), constructors, mode);
            }
            return self.resolve_untyped_call(f, c.node_id());
        }
        let func_type = self.check_expression(f, &c.callee);
        let func_type = self.get_optional_expression_type(func_type, f, c.callee.node_id());
        let func_type = self.check_non_null_type(func_type);
        if func_type == self.silent_never {
            return self.silent_never_signature;
        }
        let apparent = self.apparent_type(func_type);
        if apparent == self.error {
            return self.resolve_error_call(f, c.node_id());
        }
        let call_signatures = self.get_signatures_of_type(apparent, false);
        let construct_count = self.get_signatures_of_type(apparent, true).len();
        if self.is_untyped_function_call(func_type, apparent, call_signatures.len(), construct_count) {
            return self.resolve_untyped_call(f, c.node_id());
        }
        if call_signatures.is_empty() {
            return self.resolve_error_call(f, c.node_id());
        }
        if mode.has(CheckMode::SKIP_GENERIC_FUNCTIONS)
            && c.type_arguments.is_none()
            && call_signatures.iter().any(|s| self.is_generic_function_returning_function(*s))
        {
            self.skipped_generic_function(f, c.node_id(), mode);
            return self.resolving_signature;
        }
        self.resolve_call(f, c.node_id(), call_signatures, mode)
    }

    /// `resolveNewExpression`.
    fn resolve_new_expression(&mut self, f: FileId, n: &'a NewExpression<'a>, mode: CheckMode) -> SignatureId {
        let expression_type = self.check_non_null_expression(f, &n.callee);
        if expression_type == self.silent_never {
            return self.silent_never_signature;
        }
        let expression_type = self.apparent_type(expression_type);
        if expression_type == self.error {
            return self.resolve_error_call(f, n.node_id());
        }
        if self.flags(expression_type).intersects(TypeFlags::ANY) {
            return self.resolve_untyped_call(f, n.node_id());
        }
        let construct_signatures = self.get_signatures_of_type(expression_type, true);
        if !construct_signatures.is_empty() {
            if construct_signatures.iter().any(|s| self.signature(*s).is_abstract) {
                return self.resolve_error_call(f, n.node_id());
            }
            return self.resolve_call(f, n.node_id(), construct_signatures, mode);
        }
        let call_signatures = self.get_signatures_of_type(expression_type, false);
        if !call_signatures.is_empty() {
            return self.resolve_call(f, n.node_id(), call_signatures, mode);
        }
        self.resolve_error_call(f, n.node_id())
    }

    /// `isUntypedFunctionCall`.
    fn is_untyped_function_call(&mut self, func_type: TypeId, apparent: TypeId, call_count: usize, construct_count: usize) -> bool {
        if self.flags(func_type).intersects(TypeFlags::ANY) {
            return true;
        }
        if self.flags(apparent).intersects(TypeFlags::ANY) && self.flags(func_type).intersects(TypeFlags::TYPE_PARAMETER) {
            return true;
        }
        if call_count != 0 || construct_count != 0 || self.flags(apparent).intersects(TypeFlags::UNION) {
            return false;
        }
        let reduced = self.get_reduced_type(apparent);
        if self.flags(reduced).intersects(TypeFlags::NEVER) {
            return false;
        }
        match self.global_type("Function") {
            Some(function) => self.is_type_assignable_to(func_type, function),
            None => false,
        }
    }

    /// `resolveUntypedCall`: the arguments checked with nothing to check them
    /// against.
    pub(crate) fn resolve_untyped_call(&mut self, f: FileId, node: NodeId) -> SignatureId {
        let args: &'a oxc_allocator::Vec<'a, Argument<'a>> = match self.sem(f).nodes().kind(node) {
            AstKind::CallExpression(c) => &c.arguments,
            AstKind::NewExpression(n) => &n.arguments,
            AstKind::TaggedTemplateExpression(t) => {
                for e in &t.quasi.expressions {
                    self.check_expression(f, e);
                }
                return self.any_signature;
            }
            AstKind::BinaryExpression(b) => {
                self.check_expression(f, &b.left);
                return self.any_signature;
            }
            _ => return self.any_signature,
        };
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
        self.any_signature
    }

    /// `resolveErrorCall`.
    fn resolve_error_call(&mut self, f: FileId, node: NodeId) -> SignatureId {
        self.resolve_untyped_call(f, node);
        self.unknown_signature
    }

    /// `resolveCall`, noting which of the callee's own signatures the answer
    /// is, for a host that holds the overloads in that order.
    fn resolve_call(&mut self, f: FileId, node: NodeId, signatures: Vec<SignatureId>, mode: CheckMode) -> SignatureId {
        let result = self.resolve_call_among(f, node, signatures.clone(), mode);
        if signatures.len() > 1 {
            let mut s = Some(result);
            while let Some(at) = s {
                if let Some(i) = signatures.iter().position(|c| *c == at) {
                    self.chosen_overloads.insert(Self::decl(f, node), i);
                    break;
                }
                s = self.signature(at).target;
            }
        }
        result
    }

    fn resolve_call_among(&mut self, f: FileId, node: NodeId, signatures: Vec<SignatureId>, _mode: CheckMode) -> SignatureId {
        let type_arguments = match self.sem(f).nodes().kind(node) {
            AstKind::TaggedTemplateExpression(t) => t.type_arguments.as_deref(),
            AstKind::CallExpression(c) => c.type_arguments.as_deref(),
            AstKind::NewExpression(n) => n.type_arguments.as_deref(),
            _ => None,
        };
        let candidates = self.reorder_candidates(&signatures);
        if candidates.is_empty() {
            return self.unknown_signature;
        }
        let args = self.get_effective_call_arguments(f, node);
        let is_single_non_generic_candidate = candidates.len() == 1 && self.signature(candidates[0]).type_parameters.is_empty();
        let any_sensitive = args.iter().any(|a| match a {
            Arg::Expr(e) => self.is_context_sensitive(f, e),
            _ => false,
        });
        let arg_check_mode = if !is_single_non_generic_candidate && any_sensitive { CheckMode::SKIP_CONTEXT_SENSITIVE } else { CheckMode::NORMAL };
        let mut s = CallState { node, args, type_arguments, candidates, arg_check_mode, is_single_non_generic_candidate };
        let mut result = None;
        if s.candidates.len() > 1 {
            result = self.choose_overload(f, &mut s, Relation::Subtype);
        }
        if result.is_none() {
            result = self.choose_overload(f, &mut s, Relation::Assignable);
        }
        if let Some(r) = result {
            return r;
        }
        let result = self.get_candidate_for_overload_failure(f, &mut s);
        self.resolved_signatures.insert(Self::decl(f, node), Some(result));
        // An argument no candidate's arity let through was never checked;
        // it still has the type it has on its own, contextually typed by the
        // candidate the call fell back to.
        for a in s.args.clone() {
            match a {
                Arg::Expr(e) if !self.expressions.contains_key(&Self::decl(f, e.node_id())) => {
                    self.check_expression(f, e);
                }
                Arg::Spread(sp) if !self.expressions.contains_key(&Self::decl(f, sp.argument.node_id())) => {
                    self.check_expression(f, &sp.argument);
                }
                _ => {}
            }
        }
        result
    }

    /// `chooseOverload`.
    fn choose_overload(&mut self, f: FileId, s: &mut CallState<'a>, relation: Relation) -> Option<SignatureId> {
        let type_argument_count = s.type_arguments.map_or(0, |t| t.params.len());
        if s.is_single_non_generic_candidate {
            let candidate = s.candidates[0];
            if type_argument_count != 0 || !self.has_correct_arity(&s.args, candidate) {
                return None;
            }
            if !self.is_signature_applicable(f, s.node, &s.args, candidate, relation, CheckMode::NORMAL) {
                return None;
            }
            return Some(candidate);
        }
        for index in 0..s.candidates.len() {
            let candidate = s.candidates[index];
            if !self.has_correct_type_argument_arity(candidate, type_argument_count) || !self.has_correct_arity(&s.args, candidate) {
                continue;
            }
            let mut arg_check_mode = s.arg_check_mode;
            let mut check_candidate;
            let mut context: Option<InferenceContextId> = None;
            let type_params = self.signature(candidate).type_parameters.clone();
            if !type_params.is_empty() {
                let type_argument_types = match s.type_arguments {
                    Some(nodes) => match self.check_type_arguments(f, candidate, nodes) {
                        Some(t) => t,
                        None => continue,
                    },
                    None => {
                        let ctx = self.new_inference_context(&type_params, Some(candidate), IF_NONE, None);
                        context = Some(ctx);
                        let inferred =
                            self.infer_type_arguments(f, s.node, candidate, &s.args.clone(), arg_check_mode | CheckMode::SKIP_GENERIC_FUNCTIONS, ctx);
                        if self.inference_context(ctx).flags & IF_SKIPPED_GENERIC_FUNCTION != 0 {
                            arg_check_mode = arg_check_mode | CheckMode::SKIP_GENERIC_FUNCTIONS;
                        }
                        inferred
                    }
                };
                let inferred_type_parameters = context.map(|c| self.inference_context(c).inferred_type_parameters.clone()).unwrap_or_default();
                check_candidate = self.get_signature_instantiation_ex(candidate, type_argument_types, &inferred_type_parameters);
                if self.get_non_array_rest_type(candidate).is_some() && !self.has_correct_arity(&s.args, check_candidate) {
                    continue;
                }
            } else {
                check_candidate = candidate;
            }
            if !self.is_signature_applicable(f, s.node, &s.args.clone(), check_candidate, relation, arg_check_mode) {
                continue;
            }
            if arg_check_mode != CheckMode::NORMAL {
                arg_check_mode = CheckMode::NORMAL;
                if let Some(ctx) = context {
                    let inferred = self.infer_type_arguments(f, s.node, candidate, &s.args.clone(), arg_check_mode, ctx);
                    let inferred_type_parameters = self.inference_context(ctx).inferred_type_parameters.clone();
                    check_candidate = self.get_signature_instantiation_ex(candidate, inferred, &inferred_type_parameters);
                    if self.get_non_array_rest_type(candidate).is_some() && !self.has_correct_arity(&s.args, check_candidate) {
                        continue;
                    }
                }
                if !self.is_signature_applicable(f, s.node, &s.args.clone(), check_candidate, relation, arg_check_mode) {
                    continue;
                }
            }
            s.candidates[index] = check_candidate;
            return Some(check_candidate);
        }
        None
    }

    /// `inferTypeArguments`.
    pub(crate) fn infer_type_arguments(
        &mut self,
        f: FileId,
        node: NodeId,
        signature: SignatureId,
        args: &[Arg<'a>],
        mode: CheckMode,
        ctx: InferenceContextId,
    ) -> Vec<TypeId> {
        let type_params = self.signature(signature).type_parameters.clone();
        let skip_binding_patterns = type_params.iter().all(|p| self.default_of_type_parameter(*p).is_some());
        let flags = if skip_binding_patterns { crate::contextual::ContextFlags::SKIP_BINDING_PATTERNS } else { crate::contextual::ContextFlags::NONE };
        if let Some(contextual) = self.get_contextual_type_ex(f, node, flags) {
            let inference_target = self.return_type_of_signature(signature);
            if self.could_contain_type_variables(inference_target) {
                let outer = self.get_inference_context(f, node);
                // A return type inference from a binding pattern only shapes
                // the contextual types of the arguments; it cannot stand on
                // its own as the inference.
                let from_binding_pattern = !skip_binding_patterns && self.get_contextual_type_ex(f, node, crate::contextual::ContextFlags::SKIP_BINDING_PATTERNS) != Some(contextual);
                if !from_binding_pattern {
                    let outer_clone = self.clone_inference_context(outer, IF_NO_DEFAULT);
                    let outer_mapper = outer_clone.map(|c| self.inference_context(c).mapper);
                    let instantiated = self.instantiate_type(contextual, outer_mapper);
                    let source = match self.get_single_call_signature(instantiated) {
                        Some(cs) if !self.signature(cs).type_parameters.is_empty() => {
                            let own = self.signature(cs).type_parameters.clone();
                            let inst = self.get_signature_instantiation(cs, own);
                            self.get_or_create_type_from_signature(inst)
                        }
                        _ => instantiated,
                    };
                    self.infer_types(ctx, source, inference_target, P_RETURN_TYPE, false);
                }
                let flags = self.inference_context(ctx).flags;
                let return_ctx = self.new_inference_context(&type_params, Some(signature), flags, None);
                let outer_return_mapper = outer.map(|o| self.create_outer_return_mapper(o));
                let return_source = self.instantiate_type(contextual, outer_return_mapper);
                self.infer_types(return_ctx, return_source, inference_target, P_NONE, false);
                let infos = self.inference_context(return_ctx).inferences.clone();
                let return_mapper = if infos.iter().any(|i| self.has_inference_candidates(*i)) {
                    self.clone_inferred_part_of_context(return_ctx).map(|c| self.inference_context(c).mapper)
                } else {
                    None
                };
                self.inference_context_mut(ctx).return_mapper = return_mapper;
            }
        }
        let rest_type = self.get_non_array_rest_type(signature);
        let arg_count = match rest_type {
            Some(_) => (self.parameter_count(signature).saturating_sub(1)).min(args.len()),
            None => args.len(),
        };
        if let Some(r) = rest_type
            && self.flags(r).intersects(TypeFlags::TYPE_PARAMETER)
            && !args[arg_count..].iter().any(Arg::is_spread)
        {
            let infos = self.inference_context(ctx).inferences.clone();
            if let Some(info) = infos.into_iter().find(|i| self.inference_info(*i).type_parameter == r) {
                self.inference_info_mut(info).implied_arity = Some(args.len() - arg_count);
            }
        }
        if let Some(this_type) = self.this_type_of_signature(signature)
            && self.could_contain_type_variables(this_type)
        {
            let this_arg = self.this_argument_type(f, node);
            self.infer_types(ctx, this_arg, this_type, P_NONE, false);
        }
        for (i, arg) in args.iter().enumerate().take(arg_count) {
            let param_type = self.type_at_position(signature, i);
            if self.could_contain_type_variables(param_type) {
                let arg_type = self.check_argument_with_contextual_type(f, arg, param_type, Some(ctx), mode);
                self.infer_types(ctx, arg_type, param_type, P_NONE, false);
            }
        }
        if let Some(r) = rest_type
            && self.could_contain_type_variables(r)
        {
            let spread = self.get_spread_argument_type(f, args, arg_count..args.len(), r, Some(ctx), mode);
            self.infer_types(ctx, spread, r, P_NONE, false);
        }
        self.get_inferred_types(ctx)
    }

    /// One argument checked against the type its parameter expects:
    /// `checkExpressionWithContextualType` for what is written, the element
    /// type for a spread and the type it was given for a synthetic one.
    fn check_argument_with_contextual_type(
        &mut self,
        f: FileId,
        arg: &Arg<'a>,
        contextual: TypeId,
        ctx: Option<InferenceContextId>,
        mode: CheckMode,
    ) -> TypeId {
        match arg {
            Arg::Expr(e) => self.check_expression_with_contextual_type(f, e, contextual, ctx, mode),
            Arg::Spread(s) => {
                let node = Self::decl(f, s.node_id());
                self.push_contextual_type(node, Some(contextual), false);
                self.push_inference_context(node, ctx);
                let t = self.check_expression_ex(f, &s.argument, mode);
                let element = self.spread_element_type(t);
                self.pop_inference_context();
                self.pop_contextual_type();
                element
            }
            Arg::Synthetic { t, .. } => *t,
        }
    }

    /// An argument's type with no contextual type to check it against.
    pub(crate) fn check_effective_argument(&mut self, f: FileId, arg: &Arg<'a>) -> TypeId {
        match arg {
            Arg::Expr(e) => self.check_expression(f, e),
            Arg::Spread(s) => {
                let t = self.check_expression(f, &s.argument);
                self.spread_element_type(t)
            }
            Arg::Synthetic { t, .. } => *t,
        }
    }

    /// `checkIteratedTypeOrElementType` for a spread.
    fn spread_element_type(&mut self, t: TypeId) -> TypeId {
        self.check_iterated_type_or_element_type(crate::iteration::usage::SPREAD, t)
    }

    /// `getThisArgumentOfCall` and `getThisArgumentType`: the object a
    /// method is read from, `void` where there is none.
    fn this_argument_type(&mut self, f: FileId, node: NodeId) -> TypeId {
        let callee = match self.sem(f).nodes().kind(node) {
            AstKind::CallExpression(c) => &c.callee,
            // `x instanceof C` calls `C[Symbol.hasInstance]` with `C` as
            // its `this`.
            AstKind::BinaryExpression(b) => return self.check_expression_cached(f, &b.right),
            _ => return self.void,
        };
        let mut callee = callee;
        loop {
            match callee {
                Expression::ParenthesizedExpression(p) => callee = &p.expression,
                Expression::TSAsExpression(a) => callee = &a.expression,
                Expression::TSNonNullExpression(n) => callee = &n.expression,
                Expression::TSSatisfiesExpression(s) => callee = &s.expression,
                Expression::TSTypeAssertion(a) => callee = &a.expression,
                _ => break,
            }
        }
        let object = match callee {
            Expression::StaticMemberExpression(m) => &m.object,
            Expression::ComputedMemberExpression(m) => &m.object,
            Expression::PrivateFieldExpression(m) => &m.object,
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => &m.object,
                ChainElement::ComputedMemberExpression(m) => &m.object,
                ChainElement::PrivateFieldExpression(m) => &m.object,
                _ => return self.void,
            },
            _ => return self.void,
        };
        let t = self.check_expression(f, object);
        if matches!(callee, Expression::ChainExpression(_)) { self.get_non_nullable_type(t) } else { t }
    }

    /// `isSignatureApplicable`.
    fn is_signature_applicable(&mut self, f: FileId, node: NodeId, args: &[Arg<'a>], signature: SignatureId, relation: Relation, mode: CheckMode) -> bool {
        let is_new = matches!(self.sem(f).nodes().kind(node), AstKind::NewExpression(_));
        if let Some(this_type) = self.this_type_of_signature(signature)
            && this_type != self.void
            && !is_new
        {
            let this_arg = self.this_argument_type(f, node);
            if !self.is_type_related_to(this_arg, this_type, relation) {
                return false;
            }
        }
        let rest_type = self.get_non_array_rest_type(signature);
        let arg_count = match rest_type {
            Some(_) => (self.parameter_count(signature).saturating_sub(1)).min(args.len()),
            None => args.len(),
        };
        for (i, arg) in args.iter().enumerate().take(arg_count) {
            let param_type = self.type_at_position(signature, i);
            let arg_type = self.check_argument_with_contextual_type(f, arg, param_type, None, mode);
            let check_arg_type = if mode.has(CheckMode::SKIP_CONTEXT_SENSITIVE) { self.regular_object_literal(arg_type) } else { arg_type };
            if !self.is_type_related_to(check_arg_type, param_type, relation) {
                return false;
            }
        }
        if let Some(r) = rest_type {
            let spread = self.get_spread_argument_type(f, args, arg_count..args.len(), r, None, mode);
            if !self.is_type_related_to(spread, r, relation) {
                return false;
            }
        }
        true
    }

    /// `hasCorrectArity`.
    fn has_correct_arity(&mut self, args: &[Arg<'a>], signature: SignatureId) -> bool {
        let arg_count = args.len();
        let parameter_count = self.parameter_count(signature);
        let min = self.min_argument_count(signature);
        if let Some(spread_index) = args.iter().position(Arg::is_spread) {
            return spread_index >= min && (self.has_effective_rest_parameter(signature) || spread_index < parameter_count);
        }
        if !self.has_effective_rest_parameter(signature) && arg_count > parameter_count {
            return false;
        }
        if arg_count >= min {
            return true;
        }
        for i in arg_count..min {
            let t = self.type_at_position(signature, i);
            let accepting = self.filter_type(t, |c, x| c.flags(x).intersects(TypeFlags::VOID));
            if self.flags(accepting).intersects(TypeFlags::NEVER) {
                return false;
            }
        }
        true
    }

    /// `hasCorrectTypeArgumentArity`.
    fn has_correct_type_argument_arity(&mut self, signature: SignatureId, count: usize) -> bool {
        let params = self.signature(signature).type_parameters.clone();
        let min = self.min_type_argument_count(&params);
        count == 0 || (count >= min && count <= params.len())
    }

    /// `hasDefaultTypeParameter`: whether a type parameter carries a syntactic
    /// default, without eagerly evaluating that default (evaluating a circular
    /// default such as `interface Union<A extends AST = AST>` while resolving
    /// `AST` collapses `AST` to `error`).
    pub(crate) fn has_type_parameter_default(&self, mut tp: TypeId) -> bool {
        loop {
            if !self.flags(tp).intersects(TypeFlags::TYPE_PARAMETER) {
                return false;
            }
            if let TypeData::TypeParameter { target: Some(target), .. } = self.ty(tp).data {
                tp = target;
                continue;
            }
            return self.ty(tp).symbol.is_some_and(|s| {
                self.symbols.get(s).declarations.iter().any(|d| {
                    matches!(self.kind(*d), AstKind::TSTypeParameter(p) if p.default.is_some())
                })
            });
        }
    }

    /// `getMinTypeArgumentCount`.
    pub(crate) fn min_type_argument_count(&mut self, params: &[TypeId]) -> usize {
        let mut min = 0;
        for (i, p) in params.iter().enumerate() {
            if !self.has_type_parameter_default(*p) {
                min = i + 1;
            }
        }
        min
    }

    /// `checkTypeArguments`: the arguments written, defaults filling the
    /// rest, or nothing where one does not satisfy its constraint.
    fn check_type_arguments(&mut self, f: FileId, signature: SignatureId, nodes: &'a TSTypeParameterInstantiation<'a>) -> Option<Vec<TypeId>> {
        let params = self.signature(signature).type_parameters.clone();
        let written: Vec<TypeId> = nodes.params.iter().map(|t| self.get_type_from_type_node(f, t)).collect();
        let args = self.fill_missing_type_arguments(&params, written);
        let mapper = self.mapper(crate::mapper::Mapper::Array { sources: params.clone(), targets: args.clone() });
        for i in 0..nodes.params.len().min(params.len()) {
            if let Some(constraint) = self.constraint_of_type_parameter(params[i]) {
                let instantiated = self.instantiate_type(constraint, Some(mapper));
                let target = self.get_type_with_this_argument(instantiated, Some(args[i]));
                if !self.is_type_assignable_to(args[i], target) {
                    return None;
                }
            }
        }
        Some(args)
    }

    /// `getEffectiveCallArguments`: a spread of a tuple stands for its
    /// elements.
    pub(crate) fn get_effective_call_arguments(&mut self, f: FileId, node: NodeId) -> Vec<Arg<'a>> {
        let args: &'a oxc_allocator::Vec<'a, Argument<'a>> = match self.sem(f).nodes().kind(node) {
            AstKind::CallExpression(c) => &c.arguments,
            AstKind::NewExpression(n) => &n.arguments,
            // A tag is called with the template's strings, then its
            // substitutions.
            AstKind::TaggedTemplateExpression(t) => {
                let strings = self.global_type("TemplateStringsArray").unwrap_or(self.error);
                let mut out = vec![Arg::Synthetic { node: t.quasi.node_id(), t: strings, spread: false }];
                out.extend(t.quasi.expressions.iter().map(Arg::Expr));
                return out;
            }
            // `x instanceof C` calls `C[Symbol.hasInstance](x)`.
            AstKind::BinaryExpression(b) => return vec![Arg::Expr(&b.left)],
            _ => return Vec::new(),
        };
        let written: Vec<Arg<'a>> = args
            .iter()
            .filter_map(|a| match a {
                Argument::SpreadElement(s) => Some(Arg::Spread(s)),
                other => other.as_expression().map(Arg::Expr),
            })
            .collect();
        let Some(spread_index) = written.iter().position(Arg::is_spread) else { return written };
        let mut out: Vec<Arg<'a>> = written[..spread_index].to_vec();
        for arg in &written[spread_index..] {
            if let Arg::Spread(s) = arg {
                let t = if self.flow.loop_stack.is_empty() { self.check_expression_cached(f, &s.argument) } else { self.check_expression(f, &s.argument) };
                if let Some(info) = self.tuple_info(t) {
                    let elements = self.element_types(t);
                    for (i, e) in elements.into_iter().enumerate() {
                        let flags = info.element_flags[i];
                        let et = if flags.intersects(ElementFlags::REST) { self.create_array_type(e, false) } else { e };
                        out.push(Arg::Synthetic { node: s.node_id(), t: et, spread: flags.intersects(ElementFlags::VARIABLE) });
                    }
                    continue;
                }
            }
            out.push(*arg);
        }
        out
    }

    /// `getSpreadArgumentType`: the arguments in `range` as the tuple a
    /// rest parameter receives.
    pub(crate) fn get_spread_argument_type(
        &mut self,
        f: FileId,
        args: &[Arg<'a>],
        range: std::ops::Range<usize>,
        rest_type: TypeId,
        ctx: Option<InferenceContextId>,
        mode: CheckMode,
    ) -> TypeId {
        let (index, arg_count) = (range.start, range.end);
        let in_const = self.is_const_type_variable(rest_type, 0);
        if arg_count > 0 && index + 1 >= arg_count {
            let spread_type = match args[arg_count - 1] {
                Arg::Synthetic { t, spread: true, .. } => Some(t),
                Arg::Spread(s) => Some(self.check_expression_with_contextual_type(f, &s.argument, rest_type, ctx, mode)),
                _ => None,
            };
            if let Some(spread_type) = spread_type {
                if self.is_array_like_type(spread_type) {
                    return self.get_mutable_array_or_tuple_type(spread_type);
                }
                let element = self.spread_element_type(spread_type);
                return self.create_array_type(element, in_const);
            }
        }
        let mut types = Vec::new();
        let mut flags = Vec::new();
        for (i, arg) in args.iter().enumerate().take(arg_count).skip(index) {
            let spread_type = match arg {
                Arg::Synthetic { t, spread: true, .. } => Some(*t),
                Arg::Spread(s) => Some(self.check_expression(f, &s.argument)),
                _ => None,
            };
            if let Some(spread_type) = spread_type {
                if self.is_array_like_type(spread_type) {
                    types.push(spread_type);
                    flags.push(ElementFlags::VARIADIC);
                } else {
                    types.push(self.spread_element_type(spread_type));
                    flags.push(ElementFlags::REST);
                }
            } else {
                let contextual = if self.is_tuple_type(rest_type) {
                    self.contextual_type_for_element_expression(Some(rest_type), i - index, (arg_count - index) as isize, -1, -1).unwrap_or(self.unknown)
                } else {
                    let n = self.get_literal_type(Literal::num((i - index) as f64));
                    self.get_indexed_access_type_or_undefined_ex(rest_type, n, crate::ops::AF_CONTEXTUAL, None, None).unwrap_or(self.unknown)
                };
                let arg_type = self.check_argument_with_contextual_type(f, arg, contextual, ctx, mode);
                let primitive = in_const
                    || self.maybe_type_of_kind(contextual, TypeFlags::PRIMITIVE | TypeFlags::INDEX | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING);
                types.push(if primitive { self.get_regular_type(arg_type) } else { self.get_widened_literal_type(arg_type) });
                flags.push(ElementFlags::REQUIRED);
            }
        }
        let readonly = in_const && !self.some_type(rest_type, |c, t| c.is_mutable_array_like_type(t));
        let labels = vec![None; types.len()];
        self.create_tuple_type(types, flags, readonly, labels)
    }

    /// `isArrayLikeType`.
    pub(crate) fn is_array_like_type(&mut self, t: TypeId) -> bool {
        if self.is_array_type(t) {
            return true;
        }
        if self.flags(t).intersects(TypeFlags::NULLABLE) {
            return false;
        }
        let any_readonly_array = self.create_array_type(self.any, true);
        self.is_type_assignable_to(t, any_readonly_array)
    }

    /// `isMutableArrayLikeType`.
    pub(crate) fn is_mutable_array_like_type(&mut self, t: TypeId) -> bool {
        self.is_mutable_array_or_tuple(t)
            || (!self.flags(t).intersects(TypeFlags::ANY | TypeFlags::NULLABLE) && self.is_type_assignable_to(t, self.any_array_type))
    }

    /// `getMutableArrayOrTupleType`.
    fn get_mutable_array_or_tuple_type(&mut self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::UNION) {
            return self.map_type(t, |c, x| c.get_mutable_array_or_tuple_type(x));
        }
        let base = self.base_constraint_or_type(t);
        if self.flags(t).intersects(TypeFlags::ANY) || self.is_mutable_array_or_tuple(base) {
            return t;
        }
        if let Some(info) = self.tuple_info(t) {
            let elements = self.element_types(t);
            let labels = vec![None; elements.len()];
            return self.create_tuple_type(elements, info.element_flags, false, labels);
        }
        self.create_tuple_type(vec![t], vec![ElementFlags::VARIADIC], false, vec![None])
    }

    /// `getEffectiveRestType`'s non-array half: a rest parameter typed by a
    /// type parameter or a generic tuple (`getNonArrayRestType`).
    pub(crate) fn get_non_array_rest_type(&mut self, s: SignatureId) -> Option<TypeId> {
        let rest = self.effective_rest_type(s)?;
        (!self.is_array_type(rest) && !self.flags(rest).intersects(TypeFlags::ANY)).then_some(rest)
    }

    /// `isGenericFunctionReturningFunction`.
    fn is_generic_function_returning_function(&mut self, s: SignatureId) -> bool {
        if self.signature(s).type_parameters.is_empty() {
            return false;
        }
        let r = self.return_type_of_signature(s);
        self.flags(r).intersects(TypeFlags::OBJECT) && !self.get_signatures_of_type(r, false).is_empty()
    }

    /// `skippedGenericFunction`: inference has a second pass to make.
    pub(crate) fn skipped_generic_function(&mut self, f: FileId, node: NodeId, mode: CheckMode) {
        if mode.has(CheckMode::INFERENTIAL)
            && let Some(ctx) = self.get_inference_context(f, node)
        {
            self.inference_context_mut(ctx).flags |= IF_SKIPPED_GENERIC_FUNCTION;
        }
    }

    /// `getSignatureInstantiation`: where generic function arguments lent
    /// the result type parameters, the instantiated return signature takes
    /// them on.
    fn get_signature_instantiation_ex(&mut self, s: SignatureId, args: Vec<TypeId>, inferred_type_parameters: &[TypeId]) -> SignatureId {
        let params = self.signature(s).type_parameters.clone();
        let args = self.fill_missing_type_arguments(&params, args);
        let instantiated = self.get_signature_instantiation(s, args);
        if inferred_type_parameters.is_empty() {
            return instantiated;
        }
        let ret = self.return_type_of_signature(instantiated);
        let Some(return_signature) = self.get_single_call_or_construct_signature(ret) else { return instantiated };
        let mut new_return = self.signature(return_signature).clone();
        new_return.type_parameters = inferred_type_parameters.to_vec();
        let new_return = self.add_signature(new_return);
        let new_return_type = self.get_or_create_type_from_signature(new_return);
        let mut sig = self.signature(instantiated).clone();
        sig.resolved_return = Some(new_return_type);
        self.add_signature(sig)
    }

    /// `getOrCreateTypeFromSignature`.
    pub(crate) fn get_or_create_type_from_signature(&mut self, s: SignatureId) -> TypeId {
        if let Some(t) = self.isolated_signature_types.get(&s) {
            return *t;
        }
        let construct = self.signature(s).is_construct;
        let t = if construct { self.anonymous_with_signatures(Vec::new(), vec![s]) } else { self.anonymous_with_signatures(vec![s], Vec::new()) };
        self.isolated_signature_types.insert(s, t);
        t
    }

    /// `getSingleSignature`.
    pub(crate) fn get_single_signature(&mut self, t: TypeId, construct: bool, allow_members: bool) -> Option<SignatureId> {
        if !self.flags(t).intersects(TypeFlags::OBJECT) {
            return None;
        }
        let r = self.resolve_structured_type_members(t);
        if !allow_members && (!r.properties.is_empty() || !r.index_infos.is_empty()) {
            return None;
        }
        match construct {
            false if r.call_signatures.len() == 1 && r.construct_signatures.is_empty() => Some(r.call_signatures[0]),
            true if r.construct_signatures.len() == 1 && r.call_signatures.is_empty() => Some(r.construct_signatures[0]),
            _ => None,
        }
    }

    /// `getSingleCallSignature`.
    pub(crate) fn get_single_call_signature(&mut self, t: TypeId) -> Option<SignatureId> {
        self.get_single_signature(t, false, false)
    }

    /// `getSingleCallOrConstructSignature`.
    pub(crate) fn get_single_call_or_construct_signature(&mut self, t: TypeId) -> Option<SignatureId> {
        self.get_single_signature(t, false, false).or_else(|| self.get_single_signature(t, true, false))
    }

    /// `reorderCandidates`: overloads of one declaration in order, those
    /// with literal-typed parameters first.
    fn reorder_candidates(&mut self, signatures: &[SignatureId]) -> Vec<SignatureId> {
        let mut last_parent: Option<Decl> = None;
        let mut last_symbol: Option<Option<crate::symbol::SymbolId>> = None;
        let mut index = 0;
        let mut cutoff_index = 0;
        let mut specialized_index: isize = -1;
        let mut result: Vec<SignatureId> = Vec::with_capacity(signatures.len());
        for &signature in signatures {
            let (symbol, parent) = match self.signature(signature).declaration {
                Some(d) => {
                    let parent = self.sem(d.file).nodes().parent_id(d.node);
                    (self.symbol_of_signature_declaration(d), Some(Self::decl(d.file, parent)))
                }
                None => (None, None),
            };
            if last_symbol.is_none() || last_symbol == Some(symbol) {
                if last_parent.is_some() && parent == last_parent {
                    index += 1;
                } else {
                    last_parent = parent;
                    index = cutoff_index;
                }
            } else {
                index = result.len();
                cutoff_index = result.len();
                last_parent = parent;
            }
            last_symbol = Some(symbol);
            let splice_index = if self.signature(signature).has_literal_types {
                specialized_index += 1;
                cutoff_index += 1;
                specialized_index as usize
            } else {
                index
            };
            result.insert(splice_index.min(result.len()), signature);
        }
        result
    }

    /// The symbol a signature's declaration declares, through the method or
    /// property a function expression is the value of.
    fn symbol_of_signature_declaration(&self, d: Decl) -> Option<crate::symbol::SymbolId> {
        if let Some(s) = self.symbols.declared.get(&d) {
            return Some(*s);
        }
        let parent = self.sem(d.file).nodes().parent_id(d.node);
        self.symbols.declared.get(&Self::decl(d.file, parent)).copied()
    }

    /// `getCandidateForOverloadFailure`.
    fn get_candidate_for_overload_failure(&mut self, f: FileId, s: &mut CallState<'a>) -> SignatureId {
        self.check_node_deferred(Self::decl(f, s.node));
        if s.candidates.len() == 1 || s.candidates.iter().any(|c| !self.signature(*c).type_parameters.is_empty()) {
            return self.pick_longest_candidate_signature(f, s);
        }
        self.create_union_of_signatures_for_overload_failure(&s.candidates.clone())
    }

    /// `pickLongestCandidateSignature`.
    fn pick_longest_candidate_signature(&mut self, f: FileId, s: &mut CallState<'a>) -> SignatureId {
        let best = self.longest_candidate_index(&s.candidates.clone(), s.args.len());
        let candidate = s.candidates[best];
        let type_params = self.signature(candidate).type_parameters.clone();
        if type_params.is_empty() {
            return candidate;
        }
        let instantiated = match s.type_arguments {
            Some(nodes) => {
                let args = self.type_arguments_from_nodes(f, nodes, &type_params);
                let m = self.mapper(crate::mapper::Mapper::Array { sources: type_params.clone(), targets: args });
                self.instantiate_signature_ex(candidate, m, true)
            }
            None => {
                let ctx = self.new_inference_context(&type_params, Some(candidate), IF_NONE, None);
                let args = s.args.clone();
                let inferred =
                    self.infer_type_arguments(f, s.node, candidate, &args, CheckMode::SKIP_CONTEXT_SENSITIVE | CheckMode::SKIP_GENERIC_FUNCTIONS, ctx);
                let m = self.mapper(crate::mapper::Mapper::Array { sources: type_params.clone(), targets: inferred });
                self.instantiate_signature_ex(candidate, m, true)
            }
        };
        s.candidates[best] = instantiated;
        instantiated
    }

    /// `getLongestCandidateIndex`.
    fn longest_candidate_index(&mut self, candidates: &[SignatureId], arg_count: usize) -> usize {
        let mut max_params_index = 0;
        let mut max_params: isize = -1;
        for (i, c) in candidates.iter().enumerate() {
            let count = self.parameter_count(*c);
            if self.has_effective_rest_parameter(*c) || count >= arg_count {
                return i;
            }
            if count as isize > max_params {
                max_params = count as isize;
                max_params_index = i;
            }
        }
        max_params_index
    }

    /// `getTypeArgumentsFromNodes`.
    fn type_arguments_from_nodes(&mut self, f: FileId, nodes: &'a TSTypeParameterInstantiation<'a>, params: &[TypeId]) -> Vec<TypeId> {
        let mut args: Vec<TypeId> = nodes.params.iter().take(params.len()).map(|t| self.get_type_from_type_node(f, t)).collect();
        while args.len() < params.len() {
            let p = params[args.len()];
            let t = match self.default_of_type_parameter(p) {
                Some(d) => d,
                None => self.constraint_of_type_parameter(p).unwrap_or(self.unknown),
            };
            args.push(t);
        }
        args
    }

    /// `createUnionOfSignaturesForOverloadFailure`.
    fn create_union_of_signatures_for_overload_failure(&mut self, candidates: &[SignatureId]) -> SignatureId {
        let non_rest = |c: &Self, s: SignatureId| {
            let sig = c.signature(s);
            sig.parameters.len() - usize::from(sig.has_rest)
        };
        let min_argument_count = candidates.iter().map(|s| non_rest(self, *s)).min().unwrap_or(0);
        let max_non_rest = candidates.iter().map(|s| non_rest(self, *s)).max().unwrap_or(0);
        let mut parameters = Vec::with_capacity(max_non_rest + 1);
        for i in 0..max_non_rest {
            let mut sources = Vec::new();
            let mut types = Vec::new();
            for &s in candidates {
                let sig = self.signature(s).clone();
                let source = if sig.has_rest {
                    if i + 1 < sig.parameters.len() { Some(sig.parameters[i]) } else { sig.parameters.last().copied() }
                } else {
                    sig.parameters.get(i).copied()
                };
                sources.extend(source);
                if let Some(t) = self.try_type_at_position(s, i) {
                    types.push(t);
                }
            }
            let t = self.get_union_type_ex(&types, crate::checker::UnionReduction::Subtype, None, None);
            parameters.push(self.create_symbol_with_type(sources[0], t));
        }
        let rest_sources: Vec<crate::symbol::SymbolId> =
            candidates.iter().filter(|s| self.signature(**s).has_rest).filter_map(|s| self.signature(*s).parameters.last().copied()).collect();
        let has_rest = !rest_sources.is_empty();
        if has_rest {
            let mut rest_types = Vec::new();
            for &s in candidates {
                if let Some(t) = self.try_rest_type_of_signature(s) {
                    rest_types.push(t);
                }
            }
            let element = self.get_union_type_ex(&rest_types, crate::checker::UnionReduction::Subtype, None, None);
            let array = self.create_array_type(element, false);
            parameters.push(self.create_symbol_with_type(rest_sources[0], array));
        }
        let returns: Vec<TypeId> = candidates.iter().map(|s| self.return_type_of_signature(*s)).collect();
        let resolved_return = self.get_intersection_type(&returns, None);
        let has_literal_types = candidates.iter().any(|s| self.signature(*s).has_literal_types);
        let declaration = self.signature(candidates[0]).declaration;
        self.add_signature(Signature {
            declaration,
            parameters,
            min_argument_count,
            has_rest,
            resolved_return: Some(resolved_return),
            has_literal_types,
            ..Signature::default()
        })
    }

    /// `tryGetRestTypeOfSignature`.
    fn try_rest_type_of_signature(&mut self, s: SignatureId) -> Option<TypeId> {
        let sig = self.signature(s).clone();
        if !sig.has_rest {
            return None;
        }
        let mut rest = self.get_type_of_symbol(*sig.parameters.last()?);
        if self.is_tuple_type(rest) {
            rest = self.rest_array_type_of_tuple_type(rest)?;
        }
        Some(self.get_index_type_of_type_or(rest, self.number, self.any))
    }

    /// `f<T>` without a call: each signature instantiated with the type
    /// arguments.
    pub(crate) fn instantiate_type_with_type_arguments(&mut self, t: TypeId, args: &[TypeId]) -> TypeId {
        let r = self.resolve_structured_type_members(t);
        let mut calls = Vec::new();
        for s in r.call_signatures.clone() {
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
