//! `getContextualType` and what reads it: the type a position expects of
//! the expression in it, the stacks a call pushes to override that while
//! its arguments are checked against a candidate, and the contextual
//! signature a function expression takes its parameters and return from.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, LogicalOperator, UnaryOperator};

use crate::iteration::IterationTypeKind;
use crate::checker::Checker;
use crate::expr::CheckMode;
use crate::inference::InferenceContextId;
use crate::relater::{FALSE, TRUE};
use crate::symbol::{CheckFlags, Decl, FileId, SymbolFlags};
use crate::types::*;

/// `ContextFlags`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ContextFlags(u8);

impl ContextFlags {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const SIGNATURE: Self = Self(1);
    pub(crate) const NO_CONSTRAINTS: Self = Self(2);
    pub(crate) const SKIP_BINDING_PATTERNS: Self = Self(8);

    fn has(self, o: Self) -> bool {
        self.0 & o.0 != 0
    }
}

/// `ContextualInfo`.
pub(crate) struct ContextualInfo {
    pub node: Decl,
    pub t: Option<TypeId>,
    pub is_cache: bool,
}

/// `InferenceContextInfo`.
pub(crate) struct InferenceContextInfo {
    pub node: Decl,
    pub context: Option<InferenceContextId>,
}

impl<'a> Checker<'a> {
    pub fn get_contextual_type(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        self.get_contextual_type_ex(f, node, ContextFlags::NONE)
    }

    /// `getContextualType`.
    pub(crate) fn get_contextual_type_ex(&mut self, f: FileId, node: NodeId, flags: ContextFlags) -> Option<TypeId> {
        if let Some(i) = self.find_contextual_node(Self::decl(f, node), flags == ContextFlags::NONE) {
            return self.contextual_infos[i].t;
        }
        let nodes = self.sem(f).nodes();
        let parent = nodes.parent_id(node);
        if parent == node {
            return None;
        }
        match nodes.kind(parent) {
            AstKind::VariableDeclarator(v) if v.init.as_ref().is_some_and(|i| i.node_id() == node) => self.contextual_type_for_initializer(f, parent, flags),
            AstKind::FormalParameter(p) if p.initializer.as_ref().is_some_and(|i| i.node_id() == node) => {
                self.contextual_type_for_initializer(f, parent, flags)
            }
            AstKind::PropertyDefinition(p) if p.value.as_ref().is_some_and(|i| i.node_id() == node) => self.contextual_type_for_initializer(f, parent, flags),
            AstKind::ArrowFunctionExpression(_) | AstKind::ReturnStatement(_) => self.contextual_type_for_return_expression(f, node, flags),
            AstKind::ExpressionStatement(_)
                if matches!(nodes.parent_kind(parent), AstKind::FunctionBody(_))
                    && matches!(nodes.parent_kind(nodes.parent_id(parent)), AstKind::ArrowFunctionExpression(a) if a.body.as_expression().is_some()) =>
            {
                self.contextual_type_for_return_expression(f, node, flags)
            }
            AstKind::AwaitExpression(_) => self.contextual_type_for_await_operand(f, parent, flags),
            AstKind::YieldExpression(y) => self.contextual_type_for_yield_operand(f, parent, y.delegate, flags),
            // The default in a pattern, `x = d`, is the right of the
            // assignment tsc reads it as, typed by what it assigns to.
            AstKind::AssignmentTargetWithDefault(w) if w.init.node_id() == node => Some(self.check_assignment_target(f, &w.binding)),
            // A binding element's initializer (`getContextualTypeForInitializerExpression`).
            AstKind::AssignmentPattern(ap) if ap.right.node_id() == node => {
                let element = match nodes.parent_kind(parent) {
                    AstKind::BindingProperty(_) => nodes.parent_id(parent),
                    AstKind::ArrayPattern(_) => parent,
                    _ => return None,
                };
                if let Some(t) = self.contextual_type_for_binding_element(f, element, flags) {
                    return Some(t);
                }
                let has_elements = match &ap.left {
                    BindingPattern::ObjectPattern(o) => !o.properties.is_empty() || o.rest.is_some(),
                    BindingPattern::ArrayPattern(a) => !a.elements.is_empty() || a.rest.is_some(),
                    _ => false,
                };
                if flags.has(ContextFlags::SKIP_BINDING_PATTERNS) || !has_elements {
                    return None;
                }
                Some(self.get_type_from_binding_pattern(f, &ap.left, true))
            }
            AstKind::CallExpression(c) if c.callee.node_id() != node => self.contextual_type_for_argument(f, parent, node),
            // `getContextualTypeForSubstitutionExpression`: a tag's
            // substitution is its argument.
            AstKind::TemplateLiteral(_) => {
                let tagged = nodes.parent_id(parent);
                match nodes.kind(tagged) {
                    AstKind::TaggedTemplateExpression(_) => self.contextual_type_for_argument(f, tagged, node),
                    _ => None,
                }
            }
            AstKind::NewExpression(c) if c.callee.node_id() != node => self.contextual_type_for_argument(f, parent, node),
            AstKind::TSAsExpression(a) => {
                if is_const(&a.type_annotation) {
                    self.get_contextual_type_ex(f, parent, flags)
                } else {
                    Some(self.get_type_from_type_node(f, &a.type_annotation))
                }
            }
            AstKind::TSTypeAssertion(a) => {
                if is_const(&a.type_annotation) {
                    self.get_contextual_type_ex(f, parent, flags)
                } else {
                    Some(self.get_type_from_type_node(f, &a.type_annotation))
                }
            }
            AstKind::AssignmentExpression(a) => {
                let assigns = matches!(
                    a.operator,
                    AssignmentOperator::Assign | AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish
                );
                if assigns && a.right.node_id() == node { self.contextual_type_for_assignment_expression(f, a) } else { None }
            }
            AstKind::LogicalExpression(l) => match l.operator {
                LogicalOperator::Or | LogicalOperator::Coalesce => {
                    let t = self.get_contextual_type_ex(f, parent, flags);
                    if l.right.node_id() == node && t.is_none() {
                        return Some(self.get_type_of_expression(f, &l.left));
                    }
                    t
                }
                LogicalOperator::And => {
                    if l.right.node_id() == node {
                        self.get_contextual_type_ex(f, parent, flags)
                    } else {
                        None
                    }
                }
            },
            AstKind::SequenceExpression(s) => {
                if s.expressions.last().is_some_and(|e| e.node_id() == node) {
                    self.get_contextual_type_ex(f, parent, flags)
                } else {
                    None
                }
            }
            AstKind::ObjectProperty(p) if p.kind == PropertyKind::Init && p.value.node_id() == node => {
                self.contextual_type_for_object_literal_element(f, parent, flags)
            }
            AstKind::SpreadElement(_) => {
                let grandparent = nodes.parent_id(parent);
                if matches!(nodes.kind(grandparent), AstKind::ObjectExpression(_)) { self.get_contextual_type_ex(f, grandparent, flags) } else { None }
            }
            AstKind::ArrayExpression(a) => {
                let t = self.get_apparent_type_of_contextual_type(f, parent, flags);
                let index = a.elements.iter().position(|e| array_element_node(e) == Some(node))?;
                let (first, last) = spread_indices(a);
                self.contextual_type_for_element_expression(t, index, a.elements.len() as isize, first, last)
            }
            AstKind::ConditionalExpression(c) if c.test.node_id() != node => self.get_contextual_type_ex(f, parent, flags),
            AstKind::ParenthesizedExpression(_) | AstKind::TSNonNullExpression(_) | AstKind::ChainExpression(_) => {
                self.get_contextual_type_ex(f, parent, flags)
            }
            AstKind::TSSatisfiesExpression(s) => Some(self.get_type_from_type_node(f, &s.type_annotation)),
            _ => None,
        }
    }

    /// `findContextualNode`.
    fn find_contextual_node(&self, node: Decl, include_caches: bool) -> Option<usize> {
        self.contextual_infos.iter().position(|i| i.node == node && (include_caches || !i.is_cache))
    }

    pub(crate) fn push_contextual_type(&mut self, node: Decl, t: Option<TypeId>, is_cache: bool) {
        self.contextual_infos.push(ContextualInfo { node, t, is_cache });
    }

    pub(crate) fn pop_contextual_type(&mut self) {
        self.contextual_infos.pop();
    }

    /// `pushCachedContextualType`.
    pub(crate) fn push_cached_contextual_type(&mut self, f: FileId, node: NodeId) {
        let t = self.get_contextual_type_ex(f, node, ContextFlags::NONE);
        self.push_contextual_type(Self::decl(f, node), t, true);
    }

    pub(crate) fn push_inference_context(&mut self, node: Decl, context: Option<InferenceContextId>) {
        self.inference_context_infos.push(InferenceContextInfo { node, context });
    }

    pub(crate) fn pop_inference_context(&mut self) {
        self.inference_context_infos.pop();
    }

    /// `getInferenceContext`: the innermost inference under way for a node
    /// at or above this one.
    pub(crate) fn get_inference_context(&self, f: FileId, node: NodeId) -> Option<InferenceContextId> {
        for info in self.inference_context_infos.iter().rev() {
            if self.is_node_descendant_of(f, node, info.node) {
                return info.context;
            }
        }
        None
    }

    /// `isNodeDescendantOf`, the node itself included.
    fn is_node_descendant_of(&self, f: FileId, node: NodeId, ancestor: Decl) -> bool {
        if ancestor.file != f {
            return false;
        }
        if node == ancestor.node {
            return true;
        }
        self.sem(f).nodes().ancestor_ids(node).any(|a| a == ancestor.node)
    }

    /// `checkExpressionWithContextualType`.
    pub(crate) fn check_expression_with_contextual_type(
        &mut self,
        f: FileId,
        e: &'a Expression<'a>,
        contextual: TypeId,
        context: Option<InferenceContextId>,
        mode: CheckMode,
    ) -> TypeId {
        let node = Self::decl(f, e.node_id());
        self.push_contextual_type(node, Some(contextual), false);
        self.push_inference_context(node, context);
        let mode = mode | CheckMode::CONTEXTUAL | if context.is_some() { CheckMode::INFERENTIAL } else { CheckMode::NORMAL };
        let mut t = self.check_expression_ex(f, e, mode);
        if let Some(ctx) = context {
            self.inference_context_mut(ctx).intra_expression_sites.clear();
        }
        if self.maybe_type_of_kind(t, TypeFlags::LITERAL)
            && let Some(c) = self.instantiate_contextual_type(Some(contextual), f, e.node_id(), ContextFlags::NONE)
            && self.is_literal_of_contextual_type(t, c)
        {
            t = self.get_regular_type(t);
        }
        self.pop_inference_context();
        self.pop_contextual_type();
        t
    }

    /// `getContextFreeTypeOfExpression`.
    pub(crate) fn get_context_free_type_of_expression(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        let key = Self::decl(f, e.node_id());
        if let Some(t) = self.context_free_types.get(&key) {
            return *t;
        }
        self.push_contextual_type(key, Some(self.any), false);
        let t = self.check_expression_ex(f, e, CheckMode::SKIP_CONTEXT_SENSITIVE);
        self.context_free_types.insert(key, t);
        self.pop_contextual_type();
        t
    }

    // ------------------------------------------------- apparent and instantiated

    /// `getApparentTypeOfContextualType`.
    pub(crate) fn get_apparent_type_of_contextual_type(&mut self, f: FileId, node: NodeId, flags: ContextFlags) -> Option<TypeId> {
        let contextual = self.get_contextual_type_ex(f, node, flags);
        let instantiated = self.instantiate_contextual_type(contextual, f, node, flags)?;
        if flags.has(ContextFlags::NO_CONSTRAINTS) && self.flags(instantiated).intersects(TypeFlags::TYPE_VARIABLE) {
            return None;
        }
        let apparent = self.map_type_ex(instantiated, &mut |c, t| if c.object_flags(t).intersects(ObjectFlags::MAPPED) { t } else { c.apparent_type(t) }, true);
        if self.flags(apparent).intersects(TypeFlags::UNION)
            && let AstKind::ObjectExpression(o) = self.sem(f).nodes().kind(node)
        {
            return Some(self.discriminate_contextual_type_by_object_members(f, o, apparent));
        }
        Some(apparent)
    }

    /// `instantiateContextualType`: a generic contextual type with what the
    /// call it is an argument of has inferred so far.
    pub(crate) fn instantiate_contextual_type(&mut self, contextual: Option<TypeId>, f: FileId, node: NodeId, flags: ContextFlags) -> Option<TypeId> {
        let t = contextual?;
        if self.maybe_type_of_kind(t, TypeFlags::INSTANTIABLE)
            && let Some(ctx) = self.get_inference_context(f, node)
        {
            if flags.has(ContextFlags::SIGNATURE) {
                let infos = self.inference_context(ctx).inferences.clone();
                if infos.iter().any(|i| self.has_inference_candidates_or_default(*i)) {
                    let m = self.inference_context(ctx).non_fixing_mapper;
                    let r = self.instantiate_instantiable_types(t, m);
                    if !self.flags(r).intersects(TypeFlags::ANY_OR_UNKNOWN) {
                        return Some(r);
                    }
                }
            }
            if let Some(m) = self.inference_context(ctx).return_mapper {
                let r = self.instantiate_instantiable_types(t, m);
                if !self.flags(r).intersects(TypeFlags::ANY_OR_UNKNOWN) {
                    if self.flags(r).intersects(TypeFlags::UNION) {
                        let types = self.ty(r).types();
                        if types.contains(&self.false_) && types.contains(&self.true_) {
                            let (f_, t_) = (self.false_, self.true_);
                            return Some(self.filter_type(r, |_, x| x != f_ && x != t_));
                        }
                    }
                    return Some(r);
                }
            }
        }
        Some(t)
    }

    /// `instantiateInstantiableTypes`.
    fn instantiate_instantiable_types(&mut self, t: TypeId, m: crate::mapper::MapperId) -> TypeId {
        let flags = self.flags(t);
        if flags.intersects(TypeFlags::INSTANTIABLE) {
            return self.instantiate_type(t, Some(m));
        }
        if flags.intersects(TypeFlags::UNION) {
            let types: Vec<TypeId> = self.ty(t).types().to_vec().into_iter().map(|x| self.instantiate_instantiable_types(x, m)).collect();
            return self.get_union_type_ex(&types, crate::checker::UnionReduction::None, None, None);
        }
        if flags.intersects(TypeFlags::INTERSECTION) {
            let types: Vec<TypeId> = self.ty(t).types().to_vec().into_iter().map(|x| self.instantiate_instantiable_types(x, m)).collect();
            return self.get_intersection_type(&types, None);
        }
        t
    }

    // --------------------------------------------------------- positions

    /// `getContextualTypeForInitializerExpression`.
    fn contextual_type_for_initializer(&mut self, f: FileId, declaration: NodeId, flags: ContextFlags) -> Option<TypeId> {
        if let Some(t) = self.contextual_type_for_variable_like_declaration(f, declaration, flags) {
            return Some(t);
        }
        // An unannotated pattern contextually types its initializer with
        // the type it implies.
        let pattern = match self.sem(f).nodes().kind(declaration) {
            AstKind::VariableDeclarator(v) => &v.id,
            AstKind::FormalParameter(p) => &p.pattern,
            _ => return None,
        };
        let has_elements = match pattern {
            BindingPattern::ObjectPattern(o) => !o.properties.is_empty() || o.rest.is_some(),
            BindingPattern::ArrayPattern(a) => !a.elements.is_empty() || a.rest.is_some(),
            _ => false,
        };
        if flags.has(ContextFlags::SKIP_BINDING_PATTERNS) || !has_elements {
            return None;
        }
        Some(self.get_type_from_binding_pattern(f, pattern, true))
    }

    /// `getContextualTypeForBindingElement`: the element's property, or its
    /// position, of the contextual type of what its pattern destructures.
    /// `element` is the `BindingProperty` of an object pattern or the
    /// element itself of an array pattern.
    fn contextual_type_for_binding_element(&mut self, f: FileId, element: NodeId, flags: ContextFlags) -> Option<TypeId> {
        let nodes = self.sem(f).nodes();
        let pattern = match nodes.kind(element) {
            AstKind::BindingProperty(_) => nodes.parent_id(element),
            _ => nodes.parent_id(element),
        };
        let mut holder = nodes.parent_id(pattern);
        if let AstKind::AssignmentPattern(_) = nodes.kind(holder) {
            holder = nodes.parent_id(holder);
        }
        let parent_type = match nodes.kind(holder) {
            AstKind::VariableDeclarator(v) => match self.contextual_type_for_variable_like_declaration(f, holder, flags) {
                Some(t) => Some(t),
                None => v.init.as_ref().map(|i| self.check_expression_cached(f, i)),
            },
            AstKind::FormalParameter(p) => match self.contextual_type_for_variable_like_declaration(f, holder, flags) {
                Some(t) => Some(t),
                None => p.initializer.as_ref().map(|i| self.check_expression_cached(f, i)),
            },
            // A nested pattern: the property or position its pattern
            // holds it at.
            AstKind::BindingProperty(_) => self.contextual_type_for_binding_element(f, holder, flags),
            AstKind::ArrayPattern(_) => {
                let inner = if matches!(nodes.kind(nodes.parent_id(pattern)), AstKind::AssignmentPattern(_)) { nodes.parent_id(pattern) } else { pattern };
                self.contextual_type_for_binding_element(f, inner, flags)
            }
            _ => None,
        }?;
        let nodes = self.sem(f).nodes();
        match nodes.kind(element) {
            AstKind::BindingProperty(bp) => {
                if bp.computed && !matches!(&bp.key, PropertyKey::StringLiteral(_) | PropertyKey::NumericLiteral(_)) {
                    return None;
                }
                let name = crate::binder::property_key_name(&bp.key)?;
                self.get_type_of_property_of_type(parent_type, &name)
            }
            _ => {
                let AstKind::ArrayPattern(a) = nodes.kind(pattern) else { return None };
                let index = a.elements.iter().position(|e| e.as_ref().is_some_and(|e| binding_pattern_node(e) == element))?;
                // An element whose name is itself a pattern has no name to
                // read a contextual type by.
                let name = match a.elements.get(index) {
                    Some(Some(BindingPattern::AssignmentPattern(ap))) => Some(&ap.left),
                    Some(Some(p)) => Some(p),
                    _ => None,
                };
                if let Some(BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_)) = name {
                    return None;
                }
                self.contextual_type_for_element_expression(Some(parent_type), index, -1, -1, -1)
            }
        }
    }

    /// `getContextualTypeForVariableLikeDeclaration`.
    fn contextual_type_for_variable_like_declaration(&mut self, f: FileId, declaration: NodeId, _flags: ContextFlags) -> Option<TypeId> {
        match self.sem(f).nodes().kind(declaration) {
            AstKind::VariableDeclarator(v) => v.type_annotation.as_ref().map(|a| self.get_type_from_type_node(f, &a.type_annotation)),
            AstKind::FormalParameter(p) => match &p.type_annotation {
                Some(a) => Some(self.get_type_from_type_node(f, &a.type_annotation)),
                None => self.contextual_parameter_type(Self::decl(f, declaration)),
            },
            AstKind::PropertyDefinition(p) => p.type_annotation.as_ref().map(|a| self.get_type_from_type_node(f, &a.type_annotation)),
            _ => None,
        }
    }

    /// `getContextualTypeForReturnExpression`.
    fn contextual_type_for_return_expression(&mut self, f: FileId, node: NodeId, flags: ContextFlags) -> Option<TypeId> {
        let func = self.enclosing_function(f, node)?;
        let mut ret = self.contextual_return_type_ex(func, flags)?;
        let (is_async, is_generator) = self.function_flags(func);
        if is_generator {
            if self.flags(ret).intersects(TypeFlags::UNION) {
                ret = self.filter_type(ret, |c, t| c.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Return, t, is_async).is_some());
            }
            ret = self.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Return, ret, is_async)?;
        }
        if is_async {
            let awaited = self.map_type_opt(ret, &mut |c, t| c.get_awaited_type_no_alias(t), false)?;
            let like = self.create_promise_like_type(awaited);
            return Some(self.get_union_type(&[awaited, like]));
        }
        Some(ret)
    }

    /// `getContextualTypeForYieldOperand`.
    fn contextual_type_for_yield_operand(&mut self, f: FileId, node: NodeId, is_star: bool, flags: ContextFlags) -> Option<TypeId> {
        let func = self.enclosing_function(f, node)?;
        let (is_async, _) = self.function_flags(func);
        let mut ret = self.contextual_return_type_ex(func, flags)?;
        if !is_star && self.flags(ret).intersects(TypeFlags::UNION) {
            ret = self.filter_type(ret, |c, t| c.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Return, t, is_async).is_some());
        }
        if is_star {
            let types = self.get_iteration_types_of_generator_function_return_type(ret, is_async);
            let y = types.yield_type.unwrap_or(self.silent_never);
            let r = self.get_contextual_type_ex(f, node, flags).unwrap_or(self.silent_never);
            let n = types.next_type.unwrap_or(self.unknown);
            let generator = self.create_generator_type(y, r, n, false);
            if is_async {
                let async_generator = self.create_generator_type(y, r, n, true);
                return Some(self.get_union_type(&[generator, async_generator]));
            }
            return Some(generator);
        }
        self.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Yield, ret, is_async)
    }

    /// `getContextualIterationType`.
    pub(crate) fn contextual_iteration_type(&mut self, kind: IterationTypeKind, func: Decl) -> Option<TypeId> {
        let (is_async, _) = self.function_flags(func);
        let ret = self.contextual_return_type(func)?;
        self.get_iteration_type_of_generator_function_return_type(kind, ret, is_async)
    }

    /// `getContextualTypeForAwaitOperand`.
    fn contextual_type_for_await_operand(&mut self, f: FileId, await_node: NodeId, flags: ContextFlags) -> Option<TypeId> {
        let contextual = self.get_contextual_type_ex(f, await_node, flags)?;
        let awaited = self.get_awaited_type_no_alias(contextual)?;
        let like = self.create_promise_like_type(awaited);
        Some(self.get_union_type(&[awaited, like]))
    }

    /// `createPromiseLikeType`.
    fn create_promise_like_type(&mut self, t: TypeId) -> TypeId {
        match self.global_symbol("PromiseLike") {
            Some(s) => {
                let unwrapped = self.unwrap_awaited_type(t);
                let promised = self.get_awaited_type_no_alias(unwrapped).unwrap_or(self.unknown);
                self.type_reference_to_symbol(s, vec![promised])
            }
            None => self.unknown,
        }
    }

    /// `getContextualTypeForArgument`.
    fn contextual_type_for_argument(&mut self, f: FileId, call: NodeId, arg: NodeId) -> Option<TypeId> {
        let args = self.get_effective_call_arguments(f, call);
        let index = args.iter().position(|a| a.node_id() == arg)?;
        self.contextual_type_for_argument_at_index(f, call, index)
    }

    /// `getContextualTypeForArgumentAtIndex`. A call being resolved answers
    /// `resolvingSignature`, which has no parameters, rather than resolve
    /// itself again.
    pub(crate) fn contextual_type_for_argument_at_index(&mut self, f: FileId, call: NodeId, index: usize) -> Option<TypeId> {
        let key = Self::decl(f, call);
        let signature = match self.resolved_signatures.get(&key) {
            Some(None) => self.resolving_signature,
            _ => self.get_resolved_signature(f, call, CheckMode::NORMAL),
        };
        let sig = self.signature(signature).clone();
        if sig.has_rest && index + 1 >= sig.parameters.len() {
            let rest_index = sig.parameters.len() - 1;
            let rest = self.get_type_of_symbol(sig.parameters[rest_index]);
            let i = self.get_literal_type(Literal::num((index - rest_index) as f64));
            return Some(self.get_indexed_access_type_or_undefined_ex(rest, i, crate::ops::AF_CONTEXTUAL, None, None).unwrap_or(self.unknown));
        }
        Some(self.type_at_position(signature, index))
    }

    /// `getContextualTypeForAssignmentExpression`.
    fn contextual_type_for_assignment_expression(&mut self, f: FileId, a: &'a AssignmentExpression<'a>) -> Option<TypeId> {
        // An assignment declaration (`F.id = expr`, which the binder made a
        // property of `F`) has no contextual type unless `F` is a variable
        // with an annotation, which gives one without a circularity.
        if self.symbols.declared.contains_key(&Self::decl(f, a.node_id())) {
            let object = match &a.left {
                AssignmentTarget::StaticMemberExpression(m) => &m.object,
                AssignmentTarget::ComputedMemberExpression(m) => &m.object,
                _ => return None,
            };
            let Expression::Identifier(id) = object else { return None };
            let symbol = self.resolve_reference(f, id)?;
            let d = self.symbols.get(symbol).value_declaration?;
            let AstKind::VariableDeclarator(v) = self.kind(d) else { return None };
            let annotation = v.type_annotation.as_ref()?;
            let declared = self.get_type_from_type_node(d.file, &annotation.type_annotation);
            return match &a.left {
                AssignmentTarget::StaticMemberExpression(m) => self.get_type_of_property_of_contextual_type_ex(declared, m.property.name.as_str(), None),
                _ => Some(self.check_assignment_target(f, &a.left)),
            };
        }
        if let AssignmentTarget::StaticMemberExpression(m) = &a.left
            && let Expression::ThisExpression(t) = &m.object
        {
            let this_type = self.check_this_type(f, t.node_id());
            if let Some(p) = self.get_property_of_type(this_type, m.property.name.as_str())
                && let Some(d) = self.symbols.get(p).value_declaration
            {
                let untyped = match self.kind(d) {
                    AstKind::PropertyDefinition(x) => x.type_annotation.is_none() && x.value.is_none(),
                    AstKind::TSPropertySignature(x) => x.type_annotation.is_none(),
                    _ => false,
                };
                if untyped {
                    return None;
                }
            }
        }
        Some(self.check_assignment_target(f, &a.left))
    }

    /// `getContextualTypeForObjectLiteralElement`.
    fn contextual_type_for_object_literal_element(&mut self, f: FileId, element: NodeId, flags: ContextFlags) -> Option<TypeId> {
        let AstKind::ObjectProperty(p) = self.sem(f).nodes().kind(element) else { return None };
        let object = self.sem(f).nodes().parent_id(element);
        let t = self.get_apparent_type_of_contextual_type(f, object, flags)?;
        if let Some(symbol) = self.symbols.declared.get(&Self::decl(f, element)).copied() {
            let name = self.symbols.get(symbol).name.clone();
            let name_type = self.links.get(&symbol).and_then(|l| l.name_type);
            return self.get_type_of_property_of_contextual_type_ex(t, &name, name_type);
        }
        if p.computed
            && let Some(k) = p.key.as_expression()
        {
            let key_type = self.check_computed_property_name(f, k);
            if self.flags(key_type).intersects(TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL)
                && let Some(name) = self.property_name_of_type(key_type)
                && let Some(pt) = self.get_type_of_property_of_contextual_type_ex(t, &name, None)
            {
                return Some(pt);
            }
            let name_type = self.get_regular_type(key_type);
            return self.map_type_opt(
                t,
                &mut |c, t| {
                    let infos = c.index_infos_of_structured_type(t);
                    c.find_applicable_index_info(&infos, name_type).map(|i| i.value)
                },
                true,
            );
        }
        None
    }

    /// `getTypeOfPropertyOfContextualTypeEx`.
    pub(crate) fn get_type_of_property_of_contextual_type_ex(&mut self, t: TypeId, name: &str, name_type: Option<TypeId>) -> Option<TypeId> {
        self.map_type_opt(
            t,
            &mut |c, t| {
                if c.flags(t).intersects(TypeFlags::INTERSECTION) {
                    let mut types = Vec::new();
                    let mut index_candidates = Vec::new();
                    let mut ignore_index_infos = false;
                    for constituent in c.ty(t).types().to_vec() {
                        if !c.flags(constituent).intersects(TypeFlags::OBJECT) {
                            continue;
                        }
                        if c.is_generic_mapped_type(constituent) && !c.mapped_type_name_type_is_remapping(constituent) {
                            let s = c.indexed_mapped_type_substituted_type_of_contextual_type(constituent, name, name_type);
                            c.append_contextual_property_type_constituent(&mut types, s);
                            continue;
                        }
                        match c.type_of_concrete_property_of_contextual_type(constituent, name) {
                            None => {
                                if !ignore_index_infos {
                                    index_candidates.push(constituent);
                                }
                            }
                            Some(pt) => {
                                ignore_index_infos = true;
                                index_candidates.clear();
                                c.append_contextual_property_type_constituent(&mut types, Some(pt));
                            }
                        }
                    }
                    for candidate in index_candidates {
                        let it = c.type_from_index_infos_of_contextual_type(candidate, name, name_type);
                        c.append_contextual_property_type_constituent(&mut types, it);
                    }
                    return match types.len() {
                        0 => None,
                        1 => Some(types[0]),
                        _ => Some(c.get_intersection_type(&types, None)),
                    };
                }
                if !c.flags(t).intersects(TypeFlags::OBJECT) {
                    return None;
                }
                if c.is_generic_mapped_type(t) && !c.mapped_type_name_type_is_remapping(t) {
                    return c.indexed_mapped_type_substituted_type_of_contextual_type(t, name, name_type);
                }
                c.type_of_concrete_property_of_contextual_type(t, name).or_else(|| c.type_from_index_infos_of_contextual_type(t, name, name_type))
            },
            true,
        )
    }

    /// `appendContextualPropertyTypeConstituent`: `any` says nothing, so it
    /// joins an intersection as `unknown` rather than erase the rest.
    fn append_contextual_property_type_constituent(&self, types: &mut Vec<TypeId>, t: Option<TypeId>) {
        if let Some(t) = t {
            types.push(if self.flags(t).intersects(TypeFlags::ANY) { self.unknown } else { t });
        }
    }

    /// `getIndexedMappedTypeSubstitutedTypeOfContextualType`.
    fn indexed_mapped_type_substituted_type_of_contextual_type(&mut self, t: TypeId, name: &str, name_type: Option<TypeId>) -> Option<TypeId> {
        let property_name_type = match name_type {
            Some(n) => n,
            None => self.get_literal_type(Literal::Str(name.to_string())),
        };
        let constraint = self.constraint_type_from_mapped_type(t);
        let excluded_by_name = match self.name_type_from_mapped_type(t) {
            Some(n) => self.is_excluded_mapped_property_name(n, property_name_type),
            None => false,
        };
        if excluded_by_name || self.is_excluded_mapped_property_name(constraint, property_name_type) {
            return None;
        }
        let constraint_of_constraint = self.base_constraint_or_type(constraint);
        if !self.is_type_assignable_to(property_name_type, constraint_of_constraint) {
            return None;
        }
        Some(self.substitute_indexed_mapped_type(t, property_name_type))
    }

    /// `isExcludedMappedPropertyName`: a key a conditional constraint
    /// pretending to be a negated type filters out.
    fn is_excluded_mapped_property_name(&mut self, constraint: TypeId, property_name_type: TypeId) -> bool {
        if let TypeData::Conditional { check, extends, .. } = self.ty(constraint).data {
            let true_type = self.true_type_from_conditional_type(constraint);
            let reduced = self.get_reduced_type(true_type);
            let false_type = self.false_type_from_conditional_type(constraint);
            return self.flags(reduced).intersects(TypeFlags::NEVER)
                && self.actual_type_variable(false_type) == self.actual_type_variable(check)
                && self.is_type_assignable_to(property_name_type, extends);
        }
        if self.flags(constraint).intersects(TypeFlags::INTERSECTION) {
            return self.ty(constraint).types().to_vec().into_iter().any(|t| self.is_excluded_mapped_property_name(t, property_name_type));
        }
        false
    }

    /// `getTypeOfConcretePropertyOfContextualType`.
    fn type_of_concrete_property_of_contextual_type(&mut self, t: TypeId, name: &str) -> Option<TypeId> {
        let p = self.get_property_of_type(t, name)?;
        if self.is_circular_mapped_property(p) {
            return None;
        }
        Some(self.get_type_of_symbol(p))
    }

    /// `isCircularMappedProperty`.
    fn is_circular_mapped_property(&self, p: crate::symbol::SymbolId) -> bool {
        self.symbols.get(p).check_flags.intersects(CheckFlags::MAPPED)
            && self.links.get(&p).is_none_or(|l| l.ty.is_none())
            && self.find_resolution_cycle_start(crate::checker::Resolving::Type(p)).is_some()
    }

    /// `getTypeFromIndexInfosOfContextualType`.
    fn type_from_index_infos_of_contextual_type(&mut self, t: TypeId, name: &str, name_type: Option<TypeId>) -> Option<TypeId> {
        if self.is_tuple_type(t)
            && crate::properties::is_numeric_literal_name(name)
            && crate::jsnum::string_to_number(name) >= 0.0
            && let Some(info) = self.tuple_info(t)
            && let Some(rest) = self.element_type_of_slice_of_tuple_type(t, info.fixed_length, 0, false, true)
        {
            return Some(rest);
        }
        let name_type = match name_type {
            Some(n) => n,
            None => self.get_literal_type(Literal::Str(name.to_string())),
        };
        let infos = self.index_infos_of_structured_type(t);
        self.find_applicable_index_info(&infos, name_type).map(|i| i.value)
    }

    /// `getIndexInfosOfStructuredType`.
    fn index_infos_of_structured_type(&mut self, t: TypeId) -> Vec<IndexInfo> {
        if self.flags(t).intersects(TypeFlags::STRUCTURED_TYPE) { self.resolve_structured_type_members(t).index_infos.clone() } else { Vec::new() }
    }

    /// `getContextualTypeForElementExpression`.
    pub(crate) fn contextual_type_for_element_expression(
        &mut self,
        t: Option<TypeId>,
        index: usize,
        length: isize,
        first_spread: isize,
        last_spread: isize,
    ) -> Option<TypeId> {
        let t = t?;
        self.map_type_opt(
            t,
            &mut |c, t| {
                let ix = index as isize;
                if let Some(info) = c.tuple_info(t) {
                    if (first_spread < 0 || ix < first_spread) && index < info.fixed_length {
                        return Some(c.type_arguments(t)[index]);
                    }
                    let offset = if length >= 0 && (last_spread < 0 || ix > last_spread) { length - ix } else { 0 };
                    let fixed_end_length = if offset > 0 && info.combined_flags.intersects(ElementFlags::VARIABLE) {
                        crate::arrays::end_element_count(&info, ElementFlags::FIXED) as isize
                    } else {
                        0
                    };
                    if offset > 0 && offset <= fixed_end_length {
                        let arity = c.type_reference_arity(t) as isize;
                        return Some(c.type_arguments(t)[(arity - offset) as usize]);
                    }
                    let tuple_index = if first_spread >= 0 { (info.fixed_length as isize).min(first_spread) } else { info.fixed_length as isize };
                    let end_skip = if length >= 0 && last_spread >= 0 { fixed_end_length.min(length - last_spread) } else { fixed_end_length };
                    return c.element_type_of_slice_of_tuple_type(t, tuple_index.max(0) as usize, end_skip.max(0) as usize, false, true);
                }
                if (first_spread < 0 || ix < first_spread)
                    && let Some(pt) = c.get_type_of_property_of_contextual_type_ex(t, &index.to_string(), None)
                {
                    return Some(pt);
                }
                c.get_iterated_type_or_element_type(crate::iteration::usage::ALLOWS_SYNC_ITERABLES, t)
            },
            true,
        )
    }

    // ------------------------------------------------------- signatures

    /// The function a node is in, by its declaration (`getContainingFunction`).
    pub(crate) fn enclosing_function(&self, f: FileId, node: NodeId) -> Option<Decl> {
        let nodes = self.sem(f).nodes();
        for anc in nodes.ancestor_ids(node) {
            match nodes.kind(anc) {
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => return Some(Self::decl(f, anc)),
                _ => {}
            }
        }
        None
    }

    /// `getFunctionFlags`: whether a function is async and whether it is a
    /// generator.
    pub(crate) fn function_flags(&self, func: Decl) -> (bool, bool) {
        match self.kind(func) {
            AstKind::Function(x) => (x.r#async, x.generator),
            AstKind::ArrowFunctionExpression(x) => (x.r#async, false),
            _ => (false, false),
        }
    }

    /// `getReturnTypeFromAnnotation`.
    pub(crate) fn return_type_from_annotation_of(&mut self, func: Decl) -> Option<TypeId> {
        let nodes = self.sem(func.file).nodes();
        match self.kind(func) {
            AstKind::Function(x) => {
                if let AstKind::MethodDefinition(m) = nodes.parent_kind(func.node)
                    && m.kind == MethodDefinitionKind::Constructor
                {
                    let class = nodes.parent_id(nodes.parent_id(nodes.parent_id(func.node)));
                    let sym = self.symbols.declared.get(&Self::decl(func.file, class)).copied()?;
                    return Some(self.get_declared_type_of_symbol(sym));
                }
                x.return_type.as_ref().map(|r| self.get_type_from_type_node(func.file, &r.type_annotation))
            }
            AstKind::ArrowFunctionExpression(x) => x.return_type.as_ref().map(|r| self.get_type_from_type_node(func.file, &r.type_annotation)),
            _ => None,
        }
    }

    /// `getContextualReturnType`.
    pub(crate) fn contextual_return_type_ex(&mut self, func: Decl, flags: ContextFlags) -> Option<TypeId> {
        if let Some(r) = self.return_type_from_annotation_of(func) {
            return Some(r);
        }
        if let Some(sig) = self.contextual_signature_for_function_like(func)
            && !self.is_resolving_return_type_of_signature(sig)
        {
            let r = self.return_type_of_signature(sig);
            let (is_async, is_generator) = self.function_flags(func);
            if is_generator {
                return Some(self.filter_type(r, |c, t| {
                    c.flags(t).intersects(TypeFlags::ANY_OR_UNKNOWN | TypeFlags::VOID | TypeFlags::INSTANTIABLE_NON_PRIMITIVE)
                        || c.generator_instantiation_assignable_to_return_type(t, is_async)
                }));
            }
            if is_async {
                return Some(self.filter_type(r, |c, t| {
                    c.flags(t).intersects(TypeFlags::ANY_OR_UNKNOWN | TypeFlags::VOID | TypeFlags::INSTANTIABLE_NON_PRIMITIVE)
                        || c.get_promised_type_of_promise(t).and_then(|p| c.get_awaited_type_no_alias(p)).is_some()
                }));
            }
            return Some(r);
        }
        let call = self.immediately_invoked_call(func)?;
        self.get_contextual_type_ex(func.file, call, flags)
    }

    pub(crate) fn contextual_return_type(&mut self, func: Decl) -> Option<TypeId> {
        self.contextual_return_type_ex(func, ContextFlags::NONE)
    }

    /// `isResolvingReturnTypeOfSignature`.
    fn is_resolving_return_type_of_signature(&self, s: SignatureId) -> bool {
        self.signature(s).resolved_return.is_none() && self.find_resolution_cycle_start(crate::checker::Resolving::Return(s)).is_some()
    }

    /// `getImmediatelyInvokedFunctionExpression`: the call a function
    /// expression is the callee of, through parentheses.
    fn immediately_invoked_call(&self, func: Decl) -> Option<NodeId> {
        let nodes = self.sem(func.file).nodes();
        if !self.is_function_expression_or_arrow(func) {
            return None;
        }
        let mut node = func.node;
        let mut parent = nodes.parent_id(node);
        while matches!(nodes.kind(parent), AstKind::ParenthesizedExpression(_)) {
            node = parent;
            parent = nodes.parent_id(node);
        }
        match nodes.kind(parent) {
            AstKind::CallExpression(c) if c.callee.node_id() == node => Some(parent),
            _ => None,
        }
    }

    fn is_function_expression_or_arrow(&self, func: Decl) -> bool {
        match self.kind(func) {
            AstKind::ArrowFunctionExpression(_) => true,
            AstKind::Function(x) => {
                x.is_expression() && !matches!(self.sem(func.file).nodes().parent_kind(func.node), AstKind::MethodDefinition(_) | AstKind::ObjectProperty(_))
            }
            _ => false,
        }
    }

    /// `isObjectLiteralMethod`: in this tree, a function that is the value
    /// of an object literal's `m() {}`.
    fn is_object_literal_method(&self, func: Decl) -> bool {
        matches!(self.sem(func.file).nodes().parent_kind(func.node), AstKind::ObjectProperty(p) if p.method)
    }

    /// `getContextualSignatureForFunctionLikeDeclaration`.
    pub(crate) fn contextual_signature_for_function_like(&mut self, func: Decl) -> Option<SignatureId> {
        if self.is_function_expression_or_arrow(func) || self.is_object_literal_method(func) || self.is_object_literal_property_function(func) {
            return self.contextual_signature(func);
        }
        None
    }

    /// `{ m: function () {} }`, which `tsc` sees as a function expression
    /// whose parent is the property.
    fn is_object_literal_property_function(&self, func: Decl) -> bool {
        matches!(self.sem(func.file).nodes().parent_kind(func.node), AstKind::ObjectProperty(p) if !p.method && p.kind == PropertyKind::Init)
    }

    /// `getContextualSignature`.
    pub(crate) fn contextual_signature(&mut self, func: Decl) -> Option<SignatureId> {
        let t = self.get_apparent_type_of_contextual_type(func.file, func.node, ContextFlags::SIGNATURE)?;
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return self.contextual_call_signature(t, func);
        }
        let mut list: Vec<SignatureId> = Vec::new();
        for current in self.ty(t).types().to_vec() {
            if let Some(s) = self.contextual_call_signature(current, func) {
                if let Some(&first) = list.first() {
                    let identical = self.compare_signatures_identical(first, s, false, true, true, &mut |c: &mut Self, a, b| {
                        if c.is_type_related_to(a, b, crate::relater::Relation::Identity) { TRUE } else { FALSE }
                    });
                    if identical == FALSE {
                        return None;
                    }
                }
                list.push(s);
            }
        }
        match list.len() {
            0 => None,
            1 => Some(list[0]),
            _ => Some(self.create_union_signature(&list)),
        }
    }

    /// `createUnionSignature`: the first signature standing for all of them,
    /// its return type the union of theirs.
    pub(crate) fn create_union_signature(&mut self, list: &[SignatureId]) -> SignatureId {
        if let Some(s) = self.union_signatures.get(list) {
            return *s;
        }
        let mut sig = self.signature(list[0]).clone();
        sig.resolved_return = None;
        sig.composite = Some((true, list.to_vec()));
        sig.target = None;
        sig.mapper = None;
        let id = self.add_signature(sig);
        self.union_signatures.insert(list.to_vec(), id);
        id
    }

    /// `getContextualCallSignature`.
    fn contextual_call_signature(&mut self, t: TypeId, func: Decl) -> Option<SignatureId> {
        let sigs = self.get_signatures_of_type(t, false);
        let applicable: Vec<SignatureId> = sigs.into_iter().filter(|s| !self.is_arity_smaller(*s, func)).collect();
        if applicable.len() == 1 {
            return Some(applicable[0]);
        }
        let first = *applicable.first()?;
        applicable.iter().all(|s| *s == first).then_some(first)
    }

    /// `isAritySmaller`: the signature takes fewer parameters than the
    /// function requires.
    fn is_arity_smaller(&mut self, s: SignatureId, func: Decl) -> bool {
        let params: &'a FormalParameters<'a> = match self.kind(func) {
            AstKind::Function(x) => &x.params,
            AstKind::ArrowFunctionExpression(x) => &x.params,
            _ => return false,
        };
        let target_count = params.items.iter().take_while(|p| p.initializer.is_none() && !p.optional).count();
        !self.has_effective_rest_parameter(s) && self.parameter_count(s) < target_count
    }

    /// `getContextuallyTypedParameterType`, for a parameter or a rest
    /// parameter by its declaration.
    pub(crate) fn contextual_parameter_type(&mut self, param: Decl) -> Option<TypeId> {
        let nodes = self.sem(param.file).nodes();
        let params = nodes.parent_id(param.node);
        let AstKind::FormalParameters(list) = nodes.kind(params) else { return None };
        let func = Self::decl(param.file, nodes.parent_id(params));
        if !self.is_context_sensitive_function_or_object_literal_method(func) {
            return None;
        }
        let is_rest = matches!(self.kind(param), AstKind::FormalParameterRest(_));
        let index = if is_rest { list.items.len() } else { list.items.iter().position(|p| p.node_id() == param.node)? };
        if let Some(call) = self.immediately_invoked_call(func) {
            return self.iife_parameter_type(param, call, index, is_rest);
        }
        let sig = self.contextual_signature(func)?;
        if is_rest {
            return Some(self.rest_type_at_position(sig, index, false));
        }
        self.try_type_at_position(sig, index)
    }

    /// The type an immediately invoked function's parameter takes from the
    /// argument in its position.
    fn iife_parameter_type(&mut self, param: Decl, call: NodeId, index: usize, is_rest: bool) -> Option<TypeId> {
        let args = self.get_effective_call_arguments(param.file, call);
        if is_rest {
            return Some(self.get_spread_argument_type(param.file, &args, index..args.len(), self.any, None, CheckMode::NORMAL));
        }
        let key = Self::decl(param.file, call);
        let cached = self.resolved_signatures.get(&key).copied();
        self.resolved_signatures.insert(key, Some(self.any_signature));
        let has_initializer = matches!(self.kind(param), AstKind::FormalParameter(p) if p.initializer.is_some());
        let t = if index < args.len() {
            let a = self.check_effective_argument(param.file, &args[index]);
            Some(self.get_widened_literal_type(a))
        } else if has_initializer {
            None
        } else {
            Some(self.undefined)
        };
        match cached {
            Some(c) => {
                self.resolved_signatures.insert(key, c);
            }
            None => {
                self.resolved_signatures.remove(&key);
            }
        }
        t
    }

    /// The type an unannotated parameter takes from its function's
    /// contextual signature; kept for callers that ask by position.
    pub fn signature_parameter_type(&mut self, sig: SignatureId, i: usize) -> Option<TypeId> {
        self.try_type_at_position(sig, i)
    }

    // -------------------------------------------------- context sensitivity

    /// `isContextSensitive`.
    pub(crate) fn is_context_sensitive(&mut self, f: FileId, e: &'a Expression<'a>) -> bool {
        match e {
            Expression::ArrowFunctionExpression(a) => self.is_context_sensitive_function_like(Self::decl(f, a.node_id())),
            Expression::FunctionExpression(func) => self.is_context_sensitive_function_like(Self::decl(f, func.node_id())),
            Expression::ObjectExpression(o) => o.properties.iter().any(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => match p.kind {
                    PropertyKind::Init if p.method => self.is_context_sensitive(f, &p.value),
                    PropertyKind::Init if !p.shorthand => self.is_context_sensitive(f, &p.value),
                    _ => false,
                },
                ObjectPropertyKind::SpreadProperty(_) => false,
            }),
            Expression::ArrayExpression(a) => a.elements.iter().any(|el| el.as_expression().is_some_and(|x| self.is_context_sensitive(f, x))),
            Expression::ConditionalExpression(c) => self.is_context_sensitive(f, &c.consequent) || self.is_context_sensitive(f, &c.alternate),
            Expression::LogicalExpression(l) if matches!(l.operator, LogicalOperator::Or | LogicalOperator::Coalesce) => {
                self.is_context_sensitive(f, &l.left) || self.is_context_sensitive(f, &l.right)
            }
            Expression::ParenthesizedExpression(p) => self.is_context_sensitive(f, &p.expression),
            Expression::YieldExpression(y) => y.argument.as_ref().is_some_and(|a| self.is_context_sensitive(f, a)),
            _ => false,
        }
    }

    /// `isContextSensitiveFunctionLikeDeclaration`.
    pub(crate) fn is_context_sensitive_function_like(&mut self, func: Decl) -> bool {
        self.has_context_sensitive_parameters(func) || self.has_context_sensitive_return_expression(func)
    }

    /// `isContextSensitiveFunctionOrObjectLiteralMethod`.
    pub(crate) fn is_context_sensitive_function_or_object_literal_method(&mut self, func: Decl) -> bool {
        (self.is_function_expression_or_arrow(func) || self.is_object_literal_method(func) || self.is_object_literal_property_function(func))
            && self.is_context_sensitive_function_like(func)
    }

    /// `hasContextSensitiveParameters`: a parameter without an annotation,
    /// or a `function` reading a `this` it does not declare.
    pub(crate) fn has_context_sensitive_parameters(&mut self, func: Decl) -> bool {
        let (params, type_params, this_param, is_arrow): (&'a FormalParameters<'a>, bool, Option<bool>, bool) = match self.kind(func) {
            AstKind::Function(x) => (&x.params, x.type_parameters.is_some(), x.this_param.as_ref().map(|t| t.type_annotation.is_some()), false),
            AstKind::ArrowFunctionExpression(x) => (&x.params, x.type_parameters.is_some(), None, true),
            _ => return false,
        };
        if type_params {
            return false;
        }
        if params.items.iter().any(|p| p.type_annotation.is_none())
            || params.rest.as_ref().is_some_and(|r| r.type_annotation.is_none())
            || this_param == Some(false)
        {
            return true;
        }
        if !is_arrow && this_param.is_none() {
            return self.function_contains_this(func);
        }
        false
    }

    /// `hasContextSensitiveReturnExpression`.
    fn has_context_sensitive_return_expression(&mut self, func: Decl) -> bool {
        match self.kind(func) {
            AstKind::Function(x) => {
                if x.type_parameters.is_some() || x.return_type.is_some() {
                    return false;
                }
                let Some(body) = x.body.as_deref() else { return false };
                self.returns_context_sensitive(func.file, body)
            }
            AstKind::ArrowFunctionExpression(x) => {
                if x.type_parameters.is_some() || x.return_type.is_some() {
                    return false;
                }
                match &x.body {
                    ArrowFunctionBody::FunctionBody(b) => self.returns_context_sensitive(func.file, b),
                    other => other.as_expression().is_some_and(|e| self.is_context_sensitive(func.file, e)),
                }
            }
            _ => false,
        }
    }

    fn returns_context_sensitive(&mut self, f: FileId, body: &'a FunctionBody<'a>) -> bool {
        let mut returns = Vec::new();
        crate::expr::collect_returns(&body.statements, &mut returns);
        returns.into_iter().flatten().any(|e| self.is_context_sensitive(f, e))
    }

    /// `NodeFlagsContainsThis`: `this` read in the function's own scope,
    /// arrows included and nested functions not.
    fn function_contains_this(&mut self, func: Decl) -> bool {
        if self.this_scanned.insert(func.file) {
            let nodes = self.sem(func.file).nodes();
            let mut found = Vec::new();
            for n in nodes.iter() {
                if !matches!(n.kind(), AstKind::ThisExpression(_) | AstKind::TSThisType(_)) {
                    continue;
                }
                for anc in nodes.ancestor_ids(n.id()) {
                    match nodes.kind(anc) {
                        AstKind::Function(_)
                        | AstKind::StaticBlock(_)
                        | AstKind::PropertyDefinition(_)
                        | AstKind::AccessorProperty(_)
                        | AstKind::Program(_) => {
                            found.push(anc);
                            break;
                        }
                        _ => {}
                    }
                }
            }
            for anc in found {
                self.contains_this.insert(Self::decl(func.file, anc));
            }
        }
        self.contains_this.contains(&func)
    }

    // ---------------------------------------------------- discrimination

    /// `discriminateContextualTypeByObjectMembers`.
    fn discriminate_contextual_type_by_object_members(&mut self, f: FileId, o: &'a ObjectExpression<'a>, contextual: TypeId) -> TypeId {
        let key = (Self::decl(f, o.node_id()), contextual);
        if let Some(t) = self.discriminated_contextual_types.get(&key) {
            return *t;
        }
        let discriminated = match self.matching_union_constituent_for_object_literal(f, o, contextual) {
            Some(t) => t,
            None => {
                let mut items: Vec<(String, TypeId)> = Vec::new();
                let mut present: Vec<String> = Vec::new();
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                    let Some(sym) = self.symbols.declared.get(&Self::decl(f, p.node_id())).copied() else { continue };
                    let name = self.symbols.get(sym).name.clone();
                    present.push(name.clone());
                    if p.kind != PropertyKind::Init || p.method {
                        continue;
                    }
                    let candidate = if p.shorthand { true } else { is_possibly_discriminant_value(&p.value) };
                    if candidate && self.is_discriminant_property(contextual, &name) {
                        let t = self.get_context_free_type_of_expression(f, &p.value);
                        items.push((name, t));
                    }
                }
                for s in self.get_properties_of_type(contextual) {
                    let sym = self.symbols.get(s);
                    if sym.flags.intersects(SymbolFlags::OPTIONAL) && !present.contains(&sym.name) {
                        let name = sym.name.clone();
                        if self.is_discriminant_property(contextual, &name) {
                            items.push((name, self.undefined));
                        }
                    }
                }
                self.discriminate_type_by_named_types(contextual, &items)
            }
        };
        self.discriminated_contextual_types.insert(key, discriminated);
        discriminated
    }

    /// `getMatchingUnionConstituentForObjectLiteral`.
    fn matching_union_constituent_for_object_literal(&mut self, f: FileId, o: &'a ObjectExpression<'a>, union: TypeId) -> Option<TypeId> {
        let key_name = self.get_key_property_name(union)?;
        let value = o.properties.iter().find_map(|p| match p {
            ObjectPropertyKind::ObjectProperty(p)
                if p.kind == PropertyKind::Init
                    && !p.method
                    && !p.shorthand
                    && crate::binder::property_key_name(&p.key).as_deref() == Some(key_name.as_str())
                    && is_possibly_discriminant_value(&p.value) =>
            {
                Some(&p.value)
            }
            _ => None,
        })?;
        let t = self.get_context_free_type_of_expression(f, value);
        self.get_constituent_type_for_key_type(union, t)
    }

    /// `discriminateTypeByDiscriminableItems` with an
    /// `ObjectLiteralDiscriminator`: each item a name and the type the
    /// literal gives it, compared by assignability.
    fn discriminate_type_by_named_types(&mut self, target: TypeId, items: &[(String, TypeId)]) -> TypeId {
        let types = self.ty(target).types().to_vec();
        let mut include: Vec<u8> = Vec::with_capacity(types.len());
        for t in &types {
            let reduced = self.get_reduced_type(*t);
            include.push(if !self.flags(*t).intersects(TypeFlags::PRIMITIVE) && !self.flags(reduced).intersects(TypeFlags::NEVER) { TRUE } else { FALSE });
        }
        for (name, prop_type) in items {
            let mut matched = false;
            for (i, t) in types.iter().enumerate() {
                if include[i] == FALSE {
                    continue;
                }
                if let Some(target_type) = self.get_type_of_property_or_index_signature_of_type(*t, name) {
                    let matches = self.distributed(*prop_type).into_iter().any(|s| self.is_type_assignable_to(s, target_type));
                    if matches {
                        matched = true;
                    } else {
                        include[i] = crate::relater::MAYBE;
                    }
                }
            }
            for v in &mut include {
                if *v == crate::relater::MAYBE {
                    *v = if matched { FALSE } else { TRUE };
                }
            }
        }
        if include.contains(&FALSE) {
            let filtered: Vec<TypeId> = types.iter().zip(&include).filter(|(_, v)| **v == TRUE).map(|(t, _)| *t).collect();
            let result = self.get_union_type_ex(&filtered, crate::checker::UnionReduction::None, None, None);
            if !self.flags(result).intersects(TypeFlags::NEVER) {
                return result;
            }
        }
        target
    }

    // ------------------------------------------------------------- const

    /// `isConstContext`: inside `as const`, through the literals around it,
    /// or a literal whose contextual type is a `const` type parameter.
    pub fn is_const_context(&mut self, f: FileId, node: NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let parent = nodes.parent_id(node);
        if parent == node {
            return false;
        }
        let assertion = match nodes.kind(parent) {
            AstKind::TSAsExpression(a) => is_const(&a.type_annotation),
            AstKind::TSTypeAssertion(a) => is_const(&a.type_annotation),
            _ => false,
        };
        if assertion {
            return true;
        }
        if self.is_valid_const_assertion_argument(f, node)
            && let Some(c) = self.get_contextual_type(f, node)
            && self.is_const_type_variable(c, 0)
        {
            return true;
        }
        match nodes.kind(parent) {
            AstKind::ParenthesizedExpression(_) | AstKind::ArrayExpression(_) | AstKind::SpreadElement(_) | AstKind::TemplateLiteral(_) => {
                self.is_const_context(f, parent)
            }
            AstKind::ObjectProperty(p) if p.value.node_id() == node => {
                let object = nodes.parent_id(parent);
                self.is_const_context(f, object)
            }
            _ => false,
        }
    }

    /// `isValidConstAssertionArgument`.
    fn is_valid_const_assertion_argument(&mut self, f: FileId, node: NodeId) -> bool {
        match self.sem(f).nodes().kind(node) {
            AstKind::StringLiteral(_)
            | AstKind::NumericLiteral(_)
            | AstKind::BigIntLiteral(_)
            | AstKind::BooleanLiteral(_)
            | AstKind::ArrayExpression(_)
            | AstKind::ObjectExpression(_)
            | AstKind::TemplateLiteral(_) => true,
            AstKind::ParenthesizedExpression(p) => self.is_valid_const_assertion_argument(f, p.expression.node_id()),
            AstKind::UnaryExpression(u) => {
                (u.operator == UnaryOperator::UnaryNegation && matches!(u.argument, Expression::NumericLiteral(_) | Expression::BigIntLiteral(_)))
                    || (u.operator == UnaryOperator::UnaryPlus && matches!(u.argument, Expression::NumericLiteral(_)))
            }
            AstKind::StaticMemberExpression(m) => self.entity_symbol(f, &m.object).is_some_and(|s| self.symbols.get(s).flags.intersects(SymbolFlags::ENUM)),
            AstKind::ComputedMemberExpression(m) => self.entity_symbol(f, &m.object).is_some_and(|s| self.symbols.get(s).flags.intersects(SymbolFlags::ENUM)),
            _ => false,
        }
    }
}

fn is_const(t: &TSType<'_>) -> bool {
    matches!(t, TSType::TSTypeReference(r) if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"))
}

fn array_element_node(e: &ArrayExpressionElement<'_>) -> Option<NodeId> {
    match e {
        ArrayExpressionElement::SpreadElement(s) => Some(s.node_id()),
        ArrayExpressionElement::Elision(_) => None,
        other => other.as_expression().map(Expression::node_id),
    }
}

/// `getSpreadIndices`.
pub(crate) fn spread_indices(a: &ArrayExpression<'_>) -> (isize, isize) {
    let mut first = -1;
    let mut last = -1;
    for (i, e) in a.elements.iter().enumerate() {
        if matches!(e, ArrayExpressionElement::SpreadElement(_)) {
            if first < 0 {
                first = i as isize;
            }
            last = i as isize;
        }
    }
    (first, last)
}

/// `isPossiblyDiscriminantValue`.
fn is_possibly_discriminant_value(e: &Expression<'_>) -> bool {
    match e {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::Identifier(_) => true,
        Expression::StaticMemberExpression(m) => is_possibly_discriminant_value(&m.object),
        Expression::ParenthesizedExpression(p) => is_possibly_discriminant_value(&p.expression),
        _ => false,
    }
}

fn binding_pattern_node(p: &BindingPattern<'_>) -> NodeId {
    match p {
        BindingPattern::BindingIdentifier(b) => b.node_id(),
        BindingPattern::ObjectPattern(o) => o.node_id(),
        BindingPattern::ArrayPattern(a) => a.node_id(),
        BindingPattern::AssignmentPattern(a) => a.node_id(),
    }
}
