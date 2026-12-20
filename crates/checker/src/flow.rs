//! The checker's half of control flow analysis, `flow.go`: the type of a
//! reference where it is read, found by walking the flow graph backwards
//! from that point to its assignments, the conditions that narrow it and the
//! top of its container.

use std::rc::Rc;

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_span::GetSpan;
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::{Checker, UnionReduction};
use crate::facts::TypeFacts;
use crate::flow_binder::{FlowData, FlowFlags, FlowGraph, FlowId, expr_id, is_string_literal_like};
use crate::symbol::{Decl, FileId, SymbolFlags, SymbolId};
use crate::types::*;

#[derive(Clone, Copy, Debug)]
pub(crate) struct FlowType {
    pub t: TypeId,
    pub incomplete: bool,
}

pub(crate) struct LoopInfo {
    key: (FileId, FlowId, String),
    types: Vec<TypeId>,
}

#[derive(Default)]
pub(crate) struct FlowCaches {
    graphs: Vec<Option<Rc<FlowGraph>>>,
    shared: Vec<(FlowId, FlowType)>,
    loop_cache: FxHashMap<(FileId, FlowId, String), TypeId>,
    pub(crate) loop_stack: Vec<LoopInfo>,
    pub(crate) type_cache: Option<FxHashMap<Decl, TypeId>>,
    pub(crate) invocation_count: u32,
    disabled: bool,
    reachable: FxHashMap<(FileId, FlowId), bool>,
    last_reachable: Option<((FileId, FlowId), bool)>,
    inline_level: u32,
    assignment_reduced: FxHashMap<(TypeId, TypeId), TypeId>,
    narrowed: FxHashMap<(TypeId, TypeId, bool, bool), TypeId>,
    evolving: FxHashMap<TypeId, TypeId>,
    final_arrays: FxHashMap<TypeId, TypeId>,
    switch_types: FxHashMap<Decl, Vec<TypeId>>,
    exhaustive: FxHashMap<Decl, Option<bool>>,
    /// The last assignment position and whether one is definite, per
    /// parameter and mutable local (`markedAssignmentSymbolLinks`).
    assignments: FxHashMap<SymbolId, (u32, bool)>,
    assignments_marked: FxHashSet<FileId>,
    /// Whether a parameter's initializer can be `undefined`, `None` while
    /// it is being checked (`parameterInitializerContainsUndefined`).
    pub(crate) initializer_is_undefined: FxHashMap<Decl, Option<bool>>,
    /// `resolvedTypePredicate`, `None` inside while it is being inferred.
    predicates: FxHashMap<SignatureId, Option<TypePredicate>>,
}

struct FlowState {
    f: FileId,
    g: Rc<FlowGraph>,
    reference: NodeId,
    declared: TypeId,
    initial: TypeId,
    container: Option<NodeId>,
    ref_key: Option<Option<String>>,
    depth: u32,
    shared_start: usize,
    shared_map: Option<FxHashMap<FlowId, FlowType>>,
    reduce_labels: Vec<(FlowId, Vec<FlowId>)>,
}

/// `AssignmentKind`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssignmentKind {
    None,
    Definite,
    Compound,
}

const ALL_TYPEOF_NE: TypeFacts = TypeFacts((1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15));

fn typeof_ne_facts(name: &str) -> TypeFacts {
    match name {
        "string" => TypeFacts::TYPEOF_NE_STRING,
        "number" => TypeFacts::TYPEOF_NE_NUMBER,
        "bigint" => TypeFacts::TYPEOF_NE_BIGINT,
        "boolean" => TypeFacts::TYPEOF_NE_BOOLEAN,
        "symbol" => TypeFacts::TYPEOF_NE_SYMBOL,
        "undefined" => TypeFacts::NE_UNDEFINED,
        "object" => TypeFacts::TYPEOF_NE_OBJECT,
        "function" => TypeFacts::TYPEOF_NE_FUNCTION,
        _ => TypeFacts::TYPEOF_NE_HOST_OBJECT,
    }
}

impl<'a> Checker<'a> {
    pub(crate) fn flow_graph(&mut self, f: FileId) -> Rc<FlowGraph> {
        let i = f as usize;
        if self.flow.graphs.len() <= i {
            self.flow.graphs.resize(i + 1, None);
        }
        if let Some(g) = &self.flow.graphs[i] {
            return Rc::clone(g);
        }
        let file = &self.files[i];
        let g = Rc::new(crate::flow_binder::bind_flow(file.sem(), file.program));
        self.flow.graphs[i] = Some(Rc::clone(&g));
        g
    }

    fn nkind(&self, f: FileId, id: NodeId) -> AstKind<'a> {
        self.sem(f).nodes().kind(id)
    }

    /// The parent of a node, past the `ChainExpression` oxc wraps a chain in.
    pub(crate) fn nparent(&self, f: FileId, id: NodeId) -> NodeId {
        let nodes = self.sem(f).nodes();
        let p = nodes.parent_id(id);
        if matches!(nodes.kind(p), AstKind::ChainExpression(_)) { nodes.parent_id(p) } else { p }
    }

    fn new_flow_type(&self, t: TypeId, incomplete: bool) -> FlowType {
        let t = if incomplete && self.flags(t).intersects(TypeFlags::NEVER) { self.silent_never } else { t };
        FlowType { t, incomplete }
    }

    /// `getFlowTypeOfReference`.
    pub(crate) fn get_flow_type_of_reference(
        &mut self,
        f: FileId,
        reference: NodeId,
        declared: TypeId,
        initial: Option<TypeId>,
        container: Option<NodeId>,
    ) -> TypeId {
        self.get_flow_type_of_reference_at(f, reference, declared, initial, container, reference)
    }

    /// `getFlowTypeOfReferenceEx` with the flow node of `location`, which
    /// is not the reference where a binding pattern stands for the
    /// variables it declares.
    pub(crate) fn get_flow_type_of_reference_at(
        &mut self,
        f: FileId,
        reference: NodeId,
        declared: TypeId,
        initial: Option<TypeId>,
        container: Option<NodeId>,
        location: NodeId,
    ) -> TypeId {
        if self.flow.disabled {
            return self.error;
        }
        let g = self.flow_graph(f);
        let Some(flow) = g.flow_of.get(&location).copied() else {
            return declared;
        };
        let mut st = FlowState {
            f,
            g,
            reference,
            declared,
            initial: initial.unwrap_or(declared),
            container,
            ref_key: None,
            depth: 0,
            shared_start: self.flow.shared.len(),
            shared_map: None,
            reduce_labels: Vec::new(),
        };
        self.flow.invocation_count += 1;
        let evolved = self.get_type_at_flow_node(&mut st, flow).t;
        self.flow.shared.truncate(st.shared_start);
        let result = if self.object_flags(evolved).intersects(ObjectFlags::EVOLVING_ARRAY) && self.is_evolving_array_operation_target(f, reference) {
            self.auto_array_type
        } else {
            self.finalize_evolving_array_type(evolved)
        };
        if result == self.unreachable_never {
            return declared;
        }
        let parent = self.nparent(f, reference);
        if matches!(self.nkind(f, parent), AstKind::TSNonNullExpression(_)) && !self.flags(result).intersects(TypeFlags::NEVER) {
            let t = self.get_type_with_facts(result, TypeFacts::NE_UNDEFINED_OR_NULL);
            if self.flags(t).intersects(TypeFlags::NEVER) {
                return declared;
            }
        }
        result
    }

    /// `getTypeAtFlowNode`.
    fn get_type_at_flow_node(&mut self, st: &mut FlowState, flow: FlowId) -> FlowType {
        if st.depth == 2000 {
            self.flow.disabled = true;
            return FlowType { t: self.error, incomplete: false };
        }
        st.depth += 1;
        let mut flow = flow;
        let mut shared_flow = None;
        loop {
            let (flags, antecedent) = {
                let n = st.g.node(flow);
                (n.flags, n.antecedent)
            };
            if flags.intersects(FlowFlags::SHARED) {
                let cached = match &st.shared_map {
                    Some(m) => m.get(&flow).copied(),
                    None => self.flow.shared[st.shared_start..].iter().find(|(x, _)| *x == flow).map(|(_, t)| *t),
                };
                if let Some(t) = cached {
                    st.depth -= 1;
                    return t;
                }
                shared_flow = Some(flow);
            }
            let t = if flags.intersects(FlowFlags::ASSIGNMENT) {
                match self.get_type_at_flow_assignment(st, flow) {
                    Some(t) => t,
                    None => {
                        flow = antecedent.expect("an assignment has an antecedent");
                        continue;
                    }
                }
            } else if flags.intersects(FlowFlags::CALL) {
                match self.get_type_at_flow_call(st, flow) {
                    Some(t) => t,
                    None => {
                        flow = antecedent.expect("a call has an antecedent");
                        continue;
                    }
                }
            } else if flags.intersects(FlowFlags::CONDITION) {
                self.get_type_at_flow_condition(st, flow)
            } else if flags.intersects(FlowFlags::SWITCH_CLAUSE) {
                self.get_type_at_switch_clause(st, flow)
            } else if flags.intersects(FlowFlags::BRANCH_LABEL) {
                let antecedents = branch_label_antecedents(&st.g, flow, &st.reduce_labels);
                if antecedents.len() == 1 {
                    flow = antecedents[0];
                    continue;
                }
                self.get_type_at_flow_branch_label(st, &antecedents)
            } else if flags.intersects(FlowFlags::LOOP_LABEL) {
                let antecedents = st.g.node(flow).antecedents.clone();
                if antecedents.len() == 1 {
                    flow = antecedents[0];
                    continue;
                }
                self.get_type_at_flow_loop_label(st, flow, &antecedents)
            } else if flags.intersects(FlowFlags::ARRAY_MUTATION) {
                match self.get_type_at_flow_array_mutation(st, flow) {
                    Some(t) => t,
                    None => {
                        flow = antecedent.expect("a mutation has an antecedent");
                        continue;
                    }
                }
            } else if flags.intersects(FlowFlags::REDUCE_LABEL) {
                let FlowData::Reduce { target, antecedents } = st.g.node(flow).data.clone() else { unreachable!("a reduce label has its data") };
                st.reduce_labels.push((target, antecedents));
                let t = self.get_type_at_flow_node(st, antecedent.expect("a reduce label has an antecedent"));
                st.reduce_labels.pop();
                t
            } else if flags.intersects(FlowFlags::START) {
                let container = st.g.node(flow).node;
                if let Some(c) = container
                    && Some(c) != st.container
                    && !self.is_access_expression(st.f, st.reference)
                    && !(matches!(self.nkind(st.f, st.reference), AstKind::ThisExpression(_))
                        && !matches!(self.nkind(st.f, c), AstKind::ArrowFunctionExpression(_)))
                    && let Some(outer) = st.g.flow_of.get(&c).copied()
                {
                    flow = outer;
                    continue;
                }
                FlowType { t: st.initial, incomplete: false }
            } else {
                FlowType { t: self.convert_auto_to_any(st.declared), incomplete: false }
            };
            if let Some(s) = shared_flow {
                if let Some(m) = &mut st.shared_map {
                    m.insert(s, t);
                } else {
                    self.flow.shared.push((s, t));
                    if self.flow.shared.len() - st.shared_start >= 16 {
                        let mut m = FxHashMap::with_capacity_and_hasher(32, Default::default());
                        for &(k, v) in &self.flow.shared[st.shared_start..] {
                            m.insert(k, v);
                        }
                        st.shared_map = Some(m);
                    }
                }
            }
            st.depth -= 1;
            return t;
        }
    }

    fn is_access_expression(&self, f: FileId, id: NodeId) -> bool {
        matches!(self.nkind(f, id), AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_))
    }

    pub(crate) fn convert_auto_to_any(&self, t: TypeId) -> TypeId {
        if t == self.auto_type {
            self.any
        } else if t == self.auto_array_type {
            self.any_array_type
        } else {
            t
        }
    }

    /// `getTypeAtFlowAssignment`.
    fn get_type_at_flow_assignment(&mut self, st: &mut FlowState, flow: FlowId) -> Option<FlowType> {
        let f = st.f;
        let node = st.g.node(flow).node?;
        let antecedent = st.g.node(flow).antecedent;
        if self.is_matching_reference(f, st.reference, node) {
            if !self.is_reachable_flow_node(f, &st.g, flow) {
                return Some(FlowType { t: self.unreachable_never, incomplete: false });
            }
            if self.assignment_target_kind(f, node) == AssignmentKind::Compound {
                let ft = self.get_type_at_flow_node(st, antecedent?);
                let base = self.base_type_of_literal(ft.t);
                return Some(self.new_flow_type(base, ft.incomplete));
            }
            if st.declared == self.auto_type || st.declared == self.auto_array_type {
                if self.is_empty_array_assignment(f, node) {
                    return Some(FlowType { t: self.get_evolving_array_type(self.never), incomplete: false });
                }
                let assigned = self.get_initial_or_assigned_type(st, node);
                let assigned = self.get_widened_literal_type(assigned);
                return Some(FlowType { t: if self.is_type_assignable_to(assigned, st.declared) { assigned } else { self.any_array_type }, incomplete: false });
            }
            let mut t = st.declared;
            if self.is_in_compound_like_assignment(f, node) {
                t = self.base_type_of_literal(t);
            }
            if self.flags(t).intersects(TypeFlags::UNION) && !self.stores_keep_declared {
                let assigned = self.get_initial_or_assigned_type(st, node);
                return Some(FlowType { t: self.get_assignment_reduced_type(t, assigned), incomplete: false });
            }
            return Some(FlowType { t, incomplete: false });
        }
        if self.contains_matching_reference(f, st.reference, node) {
            if !self.is_reachable_flow_node(f, &st.g, flow) {
                return Some(FlowType { t: self.unreachable_never, incomplete: false });
            }
            return Some(FlowType { t: st.declared, incomplete: false });
        }
        // `for (const _ in ref)` acts as a non-null assertion on `ref`.
        if let AstKind::BindingIdentifier(_) = self.nkind(f, node) {
            let declarator = self.nparent(f, node);
            if let AstKind::VariableDeclarator(_) = self.nkind(f, declarator) {
                let declaration = self.nparent(f, declarator);
                let stmt = self.nparent(f, declaration);
                if let AstKind::ForInStatement(s) = self.nkind(f, stmt) {
                    let right = expr_id(&s.right);
                    if self.is_matching_reference(f, st.reference, right) || self.optional_chain_contains_reference(f, right, st.reference) {
                        let ft = self.get_type_at_flow_node(st, antecedent?);
                        let t = self.finalize_evolving_array_type(ft.t);
                        return Some(FlowType { t: self.get_non_nullable_type(t), incomplete: false });
                    }
                }
            }
        }
        None
    }

    fn get_initial_or_assigned_type(&mut self, st: &FlowState, node: NodeId) -> TypeId {
        if self.options.closure_assignments_keep_declared
            && matches!(self.nkind(st.f, node), AstKind::BindingIdentifier(_))
            && let Some(sym) = self.node_symbol(st.f, st.reference)
            && self.is_parameter_or_mutable_local_variable(sym)
            && self.symbols.get(sym).value_declaration.is_some_and(|d| {
                matches!(self.kind(d), AstKind::VariableDeclarator(v) if v.type_annotation.is_some())
            })
            && {
                self.ensure_assignments_marked(sym);
                self.flow.assignments.get(&sym).is_some_and(|(pos, _)| *pos == u32::MAX)
            }
        {
            let declared = self.get_type_of_symbol(sym);
            return self.get_narrowable_type_for_reference(declared, st.f, st.reference, crate::expr::CheckMode::NORMAL);
        }
        let t = match self.nkind(st.f, node) {
            AstKind::BindingIdentifier(_) => self.get_initial_type(st.f, node),
            _ => self.get_assigned_type(st.f, node),
        };
        self.get_narrowable_type_for_reference(t, st.f, st.reference, crate::expr::CheckMode::NORMAL)
    }

    fn is_empty_array_assignment(&self, f: FileId, node: NodeId) -> bool {
        let p = self.nparent(f, node);
        match self.nkind(f, p) {
            AstKind::VariableDeclarator(v) => matches!(&v.init, Some(Expression::ArrayExpression(a)) if a.elements.is_empty()),
            AstKind::AssignmentExpression(a) => matches!(&a.right, Expression::ArrayExpression(x) if x.elements.is_empty()),
            _ => false,
        }
    }

    /// `getTypeAtFlowCall`: an assertion call narrows; a call to a function
    /// returning `never` ends the path.
    fn get_type_at_flow_call(&mut self, st: &mut FlowState, flow: FlowId) -> Option<FlowType> {
        let f = st.f;
        let node = st.g.node(flow).node?;
        let antecedent = st.g.node(flow).antecedent?;
        let AstKind::CallExpression(call) = self.nkind(f, node) else { return None };
        let sig = self.get_effects_signature(f, call)?;
        if let Some(p) = self.get_type_predicate_of_signature(sig)
            && matches!(p.kind, PredicateKind::AssertsThis | PredicateKind::AssertsIdentifier)
        {
            let ft = self.get_type_at_flow_node(st, antecedent);
            let t = self.finalize_evolving_array_type(ft.t);
            let narrowed = if p.ty.is_some() {
                self.narrow_type_by_type_predicate(st, t, &p, call, true)
            } else if p.kind == PredicateKind::AssertsIdentifier
                && let Some(i) = p.parameter_index
                && let Some(arg) = call.arguments.get(i).and_then(|a| a.as_expression())
            {
                self.narrow_type_by_assertion(st, t, expr_id(arg))
            } else {
                t
            };
            if narrowed == t || (self.options.assertions_keep_impossible && self.flags(narrowed).intersects(TypeFlags::NEVER)) {
                return Some(ft);
            }
            return Some(self.new_flow_type(narrowed, ft.incomplete));
        }
        let r = self.return_type_of_signature(sig);
        if self.flags(r).intersects(TypeFlags::NEVER) {
            return Some(FlowType { t: self.unreachable_never, incomplete: false });
        }
        None
    }

    fn narrow_type_by_type_predicate(&mut self, st: &mut FlowState, t: TypeId, p: &TypePredicate, call: &'a CallExpression<'a>, assume_true: bool) -> TypeId {
        let Some(pt) = p.ty else { return t };
        let object = self.global_type("Object");
        let function = self.global_type("Function");
        if self.flags(t).intersects(TypeFlags::ANY) && (Some(pt) == object || Some(pt) == function) {
            return t;
        }
        let Some(arg) = self.type_predicate_argument(p, call) else { return t };
        let f = st.f;
        if self.is_matching_reference(f, st.reference, arg) {
            return self.get_narrowed_type(t, pt, assume_true, false);
        }
        let mut t = t;
        if self.optional_chain_contains_reference(f, arg, st.reference) {
            let all_nullable = self.every_type(pt, |c, x| c.flags(x).intersects(TypeFlags::NULLABLE));
            if (assume_true && !self.has_type_facts(pt, TypeFacts::EQ_UNDEFINED)) || (!assume_true && all_nullable) {
                t = self.get_adjusted_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL);
            }
        }
        if let Some(access) = self.get_discriminant_property_access(st, arg, t) {
            return self.narrow_type_by_discriminant(f, t, access, |c, x| c.get_narrowed_type(x, pt, assume_true, false));
        }
        t
    }

    pub(crate) fn type_predicate_argument(&self, p: &TypePredicate, call: &'a CallExpression<'a>) -> Option<NodeId> {
        match p.kind {
            PredicateKind::Identifier | PredicateKind::AssertsIdentifier => {
                let i = p.parameter_index?;
                call.arguments.get(i).and_then(|a| a.as_expression()).map(expr_id)
            }
            _ => {
                let mut callee = &call.callee;
                while let Expression::ParenthesizedExpression(p) = callee {
                    callee = &p.expression;
                }
                let object = match callee {
                    Expression::StaticMemberExpression(m) => &m.object,
                    Expression::ComputedMemberExpression(m) => &m.object,
                    Expression::PrivateFieldExpression(m) => &m.object,
                    _ => return None,
                };
                let mut o = object;
                while let Expression::ParenthesizedExpression(p) = o {
                    o = &p.expression;
                }
                Some(expr_id(o))
            }
        }
    }

    fn narrow_type_by_assertion(&mut self, st: &mut FlowState, t: TypeId, expr: NodeId) -> TypeId {
        let node = self.skip_parens(st.f, expr);
        match self.nkind(st.f, node) {
            AstKind::BooleanLiteral(b) if !b.value => self.unreachable_never,
            AstKind::LogicalExpression(l) if l.operator == LogicalOperator::And => {
                let left = self.narrow_type_by_assertion(st, t, expr_id(&l.left));
                self.narrow_type_by_assertion(st, left, expr_id(&l.right))
            }
            AstKind::LogicalExpression(l) if l.operator == LogicalOperator::Or => {
                let a = self.narrow_type_by_assertion(st, t, expr_id(&l.left));
                let b = self.narrow_type_by_assertion(st, t, expr_id(&l.right));
                self.get_union_type(&[a, b])
            }
            _ => self.narrow_type(st, t, node, true),
        }
    }

    /// `getTypeAtFlowCondition`.
    fn get_type_at_flow_condition(&mut self, st: &mut FlowState, flow: FlowId) -> FlowType {
        let (node, antecedent, flags) = {
            let n = st.g.node(flow);
            (n.node.expect("a condition names its expression"), n.antecedent.expect("a condition has an antecedent"), n.flags)
        };
        let ft = self.get_type_at_flow_node(st, antecedent);
        if self.flags(ft.t).intersects(TypeFlags::NEVER) {
            return ft;
        }
        let assume_true = flags.intersects(FlowFlags::TRUE_CONDITION);
        let non_evolving = self.finalize_evolving_array_type(ft.t);
        let narrowed = self.narrow_type(st, non_evolving, node, assume_true);
        if narrowed == non_evolving {
            return ft;
        }
        self.new_flow_type(narrowed, ft.incomplete)
    }

    /// `narrowType`.
    fn narrow_type(&mut self, st: &mut FlowState, t: TypeId, expr: NodeId, assume_true: bool) -> TypeId {
        let f = st.f;

        let parent = self.nparent(f, expr);
        let is_coalesce_left = match self.nkind(f, parent) {
            AstKind::LogicalExpression(l) => l.operator == LogicalOperator::Coalesce && expr_id(&l.left) == expr,
            AstKind::AssignmentExpression(a) => a.operator == AssignmentOperator::LogicalNullish && a.left.node_id() == expr,
            _ => false,
        };
        if self.is_expression_of_optional_chain_root(f, expr) || is_coalesce_left {
            return self.narrow_type_by_optionality(st, t, expr, assume_true);
        }
        match self.nkind(f, expr) {
            AstKind::IdentifierReference(r) => {
                if !self.is_matching_reference(f, st.reference, expr)
                    && self.flow.inline_level < 5
                    && let Some(sym) = self.resolve_reference(f, r)
                    && self.is_constant_variable(sym)
                    && let Some(d) = self.symbols.get(sym).value_declaration
                    && d.file == f
                    && let AstKind::VariableDeclarator(v) = self.kind(d)
                    && v.type_annotation.is_none()
                    && let BindingPattern::BindingIdentifier(_) = &v.id
                    && let Some(init) = &v.init
                    && self.is_constant_reference(f, st.reference)
                {
                    self.flow.inline_level += 1;
                    let result = self.narrow_type(st, t, expr_id(init), assume_true);
                    self.flow.inline_level -= 1;
                    return result;
                }
                self.narrow_type_by_truthiness(st, t, expr, assume_true)
            }
            AstKind::ThisExpression(_)
            | AstKind::Super(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_) => self.narrow_type_by_truthiness(st, t, expr, assume_true),
            AstKind::CallExpression(c) => self.narrow_type_by_call_expression(st, t, c, assume_true),
            AstKind::ParenthesizedExpression(p) => self.narrow_type(st, t, expr_id(&p.expression), assume_true),
            AstKind::ChainExpression(_) => {
                let inner = self.skip_chain_expression(f, expr);
                self.narrow_type(st, t, inner, assume_true)
            }
            AstKind::TSNonNullExpression(n) => self.narrow_type(st, t, expr_id(&n.expression), assume_true),
            AstKind::TSSatisfiesExpression(s) => self.narrow_type(st, t, expr_id(&s.expression), assume_true),
            AstKind::BinaryExpression(b) => self.narrow_type_by_binary_expression(st, t, b, assume_true),
            AstKind::PrivateInExpression(p) => self.narrow_type_by_private_in(st, t, p, assume_true),
            AstKind::LogicalExpression(l) => {
                let (left, right) = (expr_id(&l.left), expr_id(&l.right));
                match (l.operator, assume_true) {
                    (LogicalOperator::And, true) => {
                        let x = self.narrow_type(st, t, left, true);
                        self.narrow_type(st, x, right, true)
                    }
                    (LogicalOperator::And, false) => {
                        let a = self.narrow_type(st, t, left, false);
                        let b = self.narrow_type(st, t, right, false);
                        self.get_union_type(&[a, b])
                    }
                    (LogicalOperator::Or, true) => {
                        let a = self.narrow_type(st, t, left, true);
                        let b = self.narrow_type(st, t, right, true);
                        self.get_union_type(&[a, b])
                    }
                    (LogicalOperator::Or, false) => {
                        let x = self.narrow_type(st, t, left, false);
                        self.narrow_type(st, x, right, false)
                    }
                    _ => t,
                }
            }
            AstKind::AssignmentExpression(a) => match a.operator {
                AssignmentOperator::Assign | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalNullish => {
                    let x = self.narrow_type(st, t, expr_id(&a.right), assume_true);
                    self.narrow_type_by_truthiness(st, x, a.left.node_id(), assume_true)
                }
                _ => t,
            },
            AstKind::SequenceExpression(s) => match s.expressions.last() {
                Some(last) => self.narrow_type(st, t, expr_id(last), assume_true),
                None => t,
            },
            AstKind::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => self.narrow_type(st, t, expr_id(&u.argument), !assume_true),
            _ => t,
        }
    }

    fn narrow_type_by_optionality(&mut self, st: &mut FlowState, t: TypeId, expr: NodeId, assume_present: bool) -> TypeId {
        let facts = if assume_present { TypeFacts::NE_UNDEFINED_OR_NULL } else { TypeFacts::EQ_UNDEFINED_OR_NULL };
        if self.is_matching_reference(st.f, st.reference, expr) {
            return self.get_adjusted_type_with_facts(t, facts);
        }
        if let Some(access) = self.get_discriminant_property_access(st, expr, t) {
            return self.narrow_type_by_discriminant(st.f, t, access, |c, x| c.get_type_with_facts(x, facts));
        }
        t
    }

    fn narrow_type_by_truthiness(&mut self, st: &mut FlowState, t: TypeId, expr: NodeId, assume_true: bool) -> TypeId {
        let facts = if assume_true { TypeFacts::TRUTHY } else { TypeFacts::FALSY };
        if self.is_matching_reference(st.f, st.reference, expr) {
            return self.get_adjusted_type_with_facts(t, facts);
        }
        let mut t = t;
        if assume_true && self.optional_chain_contains_reference(st.f, expr, st.reference) {
            t = self.get_adjusted_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL);
        }
        if let Some(access) = self.get_discriminant_property_access(st, expr, t) {
            return self.narrow_type_by_discriminant(st.f, t, access, |c, x| c.get_type_with_facts(x, facts));
        }
        t
    }

    fn narrow_type_by_call_expression(&mut self, st: &mut FlowState, t: TypeId, call: &'a CallExpression<'a>, assume_true: bool) -> TypeId {
        let f = st.f;
        if self.has_matching_argument(f, call, st.reference) {
            let signature = if assume_true || !self.is_optional_chain_node(f, call.node_id()) { self.get_effects_signature(f, call) } else { None };
            let predicate = signature.and_then(|s| self.get_type_predicate_of_signature(s));
            if let Some(p) = predicate
                && matches!(p.kind, PredicateKind::This | PredicateKind::Identifier)
            {
                let narrowed = self.narrow_type_by_type_predicate(st, t, &p, call, assume_true);
                // A predicate the platform declares tests a brand, which an
                // object literal's type, or the brand's own interface read
                // as a shape, can have and not hold.
                let brand = signature
                    .and_then(|s| self.signature(s).declaration)
                    .is_some_and(|d| self.files[d.file as usize].name.starts_with("lib."));
                let about = self.type_predicate_argument(&p, call).is_some_and(|arg| self.is_matching_reference(f, st.reference, arg));
                if self.options.brand_tests_keep_lookalikes && brand && !assume_true && about {
                    // No array passes `Array.isArray`'s false branch, a
                    // `readonly` one included, which `tsc` keeps.
                    let narrowed = if p.kind == PredicateKind::Identifier
                        && p.ty.is_some_and(|pt| {
                            self.is_array_type(pt)
                                && self.array_element_type(pt).is_some_and(|el| self.flags(el).intersects(TypeFlags::ANY))
                        })
                    {
                        self.filter_type(narrowed, |c, x| !c.is_array_or_tuple_type(x))
                    } else {
                        narrowed
                    };
                    let members = if self.flags(t).intersects(TypeFlags::UNION) { self.ty(t).types().to_vec() } else { vec![t] };
                    let lookalikes: Vec<TypeId> = members
                        .into_iter()
                        .filter(|x| {
                            Some(*x) == p.ty || (self.flags(*x).intersects(TypeFlags::OBJECT) && self.ty(*x).object_flags.intersects(ObjectFlags::ANONYMOUS))
                        })
                        .collect();
                    if lookalikes.is_empty() {
                        return narrowed;
                    }
                    let mut parts = vec![narrowed];
                    parts.extend(lookalikes);
                    return self.get_union_type(&parts);
                }
                return narrowed;
            }
        }
        t
    }

    /// `narrowTypeByBinaryExpression`.
    fn narrow_type_by_binary_expression(&mut self, st: &mut FlowState, t: TypeId, b: &'a BinaryExpression<'a>, assume_true: bool) -> TypeId {
        let f = st.f;
        match b.operator {
            BinaryOperator::Equality | BinaryOperator::Inequality | BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => {
                let op = b.operator;
                let left = self.reference_candidate(f, expr_id(&b.left));
                let right = self.reference_candidate(f, expr_id(&b.right));
                let left_e = self.reference_candidate_expr(&b.left);
                let right_e = self.reference_candidate_expr(&b.right);
                if let AstKind::UnaryExpression(u) = self.nkind(f, left)
                    && u.operator == UnaryOperator::Typeof
                    && is_string_literal_like(self.nkind(f, right))
                {
                    return self.narrow_type_by_typeof(st, t, u, op, right, assume_true);
                }
                if let AstKind::UnaryExpression(u) = self.nkind(f, right)
                    && u.operator == UnaryOperator::Typeof
                    && is_string_literal_like(self.nkind(f, left))
                {
                    return self.narrow_type_by_typeof(st, t, u, op, left, assume_true);
                }
                if self.is_matching_reference(f, st.reference, left) {
                    return self.narrow_type_by_equality(f, t, op, right_e, assume_true);
                }
                if self.is_matching_reference(f, st.reference, right) {
                    return self.narrow_type_by_equality(f, t, op, left_e, assume_true);
                }
                let mut t = t;
                if self.optional_chain_contains_reference(f, left, st.reference) {
                    t = self.narrow_type_by_optional_chain_containment(f, t, op, right_e, assume_true);
                } else if self.optional_chain_contains_reference(f, right, st.reference) {
                    t = self.narrow_type_by_optional_chain_containment(f, t, op, left_e, assume_true);
                }
                if let Some(access) = self.get_discriminant_property_access(st, left, t) {
                    return self.narrow_type_by_discriminant_property(f, t, access, op, right_e, assume_true);
                }
                if let Some(access) = self.get_discriminant_property_access(st, right, t) {
                    return self.narrow_type_by_discriminant_property(f, t, access, op, left_e, assume_true);
                }
                if self.is_matching_constructor_reference(st, left) {
                    return self.narrow_type_by_constructor(f, t, op, right_e, assume_true);
                }
                if self.is_matching_constructor_reference(st, right) {
                    return self.narrow_type_by_constructor(f, t, op, left_e, assume_true);
                }
                if let AstKind::BooleanLiteral(v) = self.nkind(f, right)
                    && !self.is_access_expression(f, left)
                {
                    return self.narrow_type_by_boolean_comparison(st, t, left, v.value, op, assume_true);
                }
                if let AstKind::BooleanLiteral(v) = self.nkind(f, left)
                    && !self.is_access_expression(f, right)
                {
                    return self.narrow_type_by_boolean_comparison(st, t, right, v.value, op, assume_true);
                }
                t
            }
            BinaryOperator::Instanceof => self.narrow_type_by_instanceof(st, t, b, assume_true),
            BinaryOperator::In => {
                let target = self.reference_candidate(f, expr_id(&b.right));
                if self.is_matching_reference(f, st.reference, target) {
                    let left = self.get_type_of_expression(f, &b.left);
                    if let Some(name) = self.property_name_of_type(left) {
                        return self.narrow_type_by_in_keyword(t, left, &name, assume_true);
                    }
                }
                t
            }
            _ => t,
        }
    }

    fn narrow_type_by_private_in(&mut self, st: &mut FlowState, t: TypeId, p: &'a PrivateInExpression<'a>, assume_true: bool) -> TypeId {
        let target = self.reference_candidate(st.f, expr_id(&p.right));
        if !self.is_matching_reference(st.f, st.reference, target) {
            return t;
        }
        let Some(class) = self.class_of_private_name(st.f, p.node_id()) else { return t };
        let target_type = self.get_declared_type_of_symbol(class);
        self.get_narrowed_type(t, target_type, assume_true, true)
    }

    /// The class whose body declares the private name `#x in` is testing.
    fn class_of_private_name(&self, f: FileId, node: NodeId) -> Option<SymbolId> {
        let nodes = self.sem(f).nodes();
        for a in nodes.ancestor_ids(node) {
            if let AstKind::Class(_) = nodes.kind(a) {
                return self.symbols.declared.get(&Self::decl(f, a)).copied();
            }
        }
        None
    }

    /// `narrowTypeByEquality`.
    fn narrow_type_by_equality(&mut self, f: FileId, t: TypeId, op: BinaryOperator, value: &'a Expression<'a>, assume_true: bool) -> TypeId {
        if self.flags(t).intersects(TypeFlags::ANY) {
            return t;
        }
        let assume_true = if matches!(op, BinaryOperator::Inequality | BinaryOperator::StrictInequality) { !assume_true } else { assume_true };
        let value_type = self.get_type_of_expression(f, value);
        let double_equals = matches!(op, BinaryOperator::Equality | BinaryOperator::Inequality);
        let vf = self.flags(value_type);
        if vf.intersects(TypeFlags::NULLABLE) {
            let facts = if double_equals {
                if assume_true { TypeFacts::EQ_UNDEFINED_OR_NULL } else { TypeFacts::NE_UNDEFINED_OR_NULL }
            } else if vf.intersects(TypeFlags::NULL) {
                if assume_true { TypeFacts::EQ_NULL } else { TypeFacts::NE_NULL }
            } else if assume_true {
                TypeFacts::EQ_UNDEFINED
            } else {
                TypeFacts::NE_UNDEFINED
            };
            return self.get_adjusted_type_with_facts(t, facts);
        }
        if assume_true {
            if !double_equals && (self.flags(t).intersects(TypeFlags::UNKNOWN) || self.some_type(t, |c, x| c.is_empty_anonymous_object_type(x))) {
                if vf.intersects(TypeFlags::PRIMITIVE | TypeFlags::NON_PRIMITIVE) || self.is_empty_anonymous_object_type(value_type) {
                    return value_type;
                }
                if vf.intersects(TypeFlags::OBJECT) {
                    return self.non_primitive;
                }
            }
            if !double_equals && vf.intersects(TypeFlags::PRIMITIVE) && self.is_uniform_union_type(t) {
                let regular = self.get_regular_type(value_type);
                if self.union_contains_type(t, regular) {
                    return regular;
                }
            }
            let filtered =
                self.filter_type(t, |c, x| c.are_types_comparable(x, value_type) || (double_equals && is_coercible_under_double_equals(c, x, value_type)));
            return self.replace_primitives_with_literals(filtered, value_type);
        }
        if is_unit_type(self, value_type) {
            if self.is_uniform_union_type(t) {
                let regular = self.get_regular_type(value_type);
                let filtered = self.remove_type(t, regular);
                if filtered != t {
                    return filtered;
                }
            }
            return self.filter_type(t, |c, x| !(c.is_unit_like_type(x) && c.are_types_comparable(x, value_type)));
        }
        t
    }

    /// `narrowTypeByTypeof`.
    fn narrow_type_by_typeof(
        &mut self,
        st: &mut FlowState,
        t: TypeId,
        typeof_expr: &'a UnaryExpression<'a>,
        op: BinaryOperator,
        literal: NodeId,
        assume_true: bool,
    ) -> TypeId {
        let f = st.f;
        let assume_true = if matches!(op, BinaryOperator::Inequality | BinaryOperator::StrictInequality) { !assume_true } else { assume_true };
        let text = literal_text(self.nkind(f, literal));
        let target = self.reference_candidate(f, expr_id(&typeof_expr.argument));
        if !self.is_matching_reference(f, st.reference, target) {
            let mut t = t;
            if self.optional_chain_contains_reference(f, target, st.reference) && assume_true == (text != "undefined") {
                t = self.get_adjusted_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL);
            }
            if let Some(access) = self.get_discriminant_property_access(st, target, t) {
                return self.narrow_type_by_discriminant(f, t, access, |c, x| c.narrow_type_by_literal_expression(x, &text, assume_true));
            }
            return t;
        }
        self.narrow_type_by_literal_expression(t, &text, assume_true)
    }

    fn narrow_type_by_literal_expression(&mut self, t: TypeId, text: &str, assume_true: bool) -> TypeId {
        if assume_true {
            return self.narrow_type_by_type_name(t, text);
        }
        self.get_adjusted_type_with_facts(t, typeof_ne_facts(text))
    }

    fn narrow_type_by_type_name(&mut self, t: TypeId, name: &str) -> TypeId {
        match name {
            "string" => self.narrow_type_by_type_facts(t, self.string, TypeFacts::TYPEOF_EQ_STRING),
            "number" => self.narrow_type_by_type_facts(t, self.number, TypeFacts::TYPEOF_EQ_NUMBER),
            "bigint" => self.narrow_type_by_type_facts(t, self.bigint, TypeFacts::TYPEOF_EQ_BIGINT),
            "boolean" => self.narrow_type_by_type_facts(t, self.boolean, TypeFacts::TYPEOF_EQ_BOOLEAN),
            "symbol" => self.narrow_type_by_type_facts(t, self.es_symbol, TypeFacts::TYPEOF_EQ_SYMBOL),
            "object" => {
                if self.flags(t).intersects(TypeFlags::ANY) {
                    return t;
                }
                let a = self.narrow_type_by_type_facts(t, self.non_primitive, TypeFacts::TYPEOF_EQ_OBJECT);
                let b = self.narrow_type_by_type_facts(t, self.null, TypeFacts::EQ_NULL);
                self.get_union_type(&[a, b])
            }
            "function" => {
                if self.flags(t).intersects(TypeFlags::ANY) {
                    return t;
                }
                let function = self.global_type("Function").unwrap_or(self.error);
                self.narrow_type_by_type_facts(t, function, TypeFacts::TYPEOF_EQ_FUNCTION)
            }
            "undefined" => self.narrow_type_by_type_facts(t, self.undefined, TypeFacts::EQ_UNDEFINED),
            _ => self.narrow_type_by_type_facts(t, self.non_primitive, TypeFacts::TYPEOF_EQ_HOST_OBJECT),
        }
    }

    fn narrow_type_by_type_facts(&mut self, t: TypeId, implied: TypeId, facts: TypeFacts) -> TypeId {
        self.map_type(t, |c, x| {
            if c.is_type_strict_subtype_of(x, implied) {
                if c.has_type_facts(x, facts) { x } else { c.never }
            } else if c.is_type_subtype_of(implied, x) {
                implied
            } else if c.has_type_facts(x, facts) {
                c.get_intersection_type(&[x, implied], None)
            } else {
                c.never
            }
        })
    }

    fn narrow_type_by_discriminant_property(
        &mut self,
        f: FileId,
        t: TypeId,
        access: NodeId,
        op: BinaryOperator,
        value: &'a Expression<'a>,
        assume_true: bool,
    ) -> TypeId {
        self.narrow_type_by_discriminant(f, t, access, |c, x| c.narrow_type_by_equality(f, x, op, value, assume_true))
    }

    /// `narrowTypeByDiscriminant`: the union's members whose property the
    /// narrowed property type is comparable to.
    fn narrow_type_by_discriminant(&mut self, f: FileId, t: TypeId, access: NodeId, narrow: impl FnOnce(&mut Self, TypeId) -> TypeId) -> TypeId {
        let Some(name) = self.accessed_property_name(f, access) else { return t };
        let optional_chain = self.is_optional_chain_node(f, access);
        let non_null_access = matches!(self.nkind(f, self.nparent(f, access)), AstKind::TSNonNullExpression(_));
        let remove_nullable = (optional_chain || non_null_access) && self.maybe_type_of_kind(t, TypeFlags::NULLABLE);
        let non_null = if remove_nullable { self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL) } else { t };
        let Some(mut prop_type) = self.get_type_of_property_of_type(non_null, &name) else { return t };
        if remove_nullable && optional_chain {
            prop_type = self.add_optionality(prop_type);
        }
        let narrowed = narrow(self, prop_type);
        self.filter_type(t, |c, x| {
            let d = c.get_type_of_property_or_index_signature_of_type(x, &name).unwrap_or(c.unknown);
            !c.flags(d).intersects(TypeFlags::NEVER) && !c.flags(narrowed).intersects(TypeFlags::NEVER) && c.are_types_comparable(narrowed, d)
        })
    }

    fn is_matching_constructor_reference(&mut self, st: &FlowState, expr: NodeId) -> bool {
        let f = st.f;
        let (name, object) = match self.nkind(f, expr) {
            AstKind::StaticMemberExpression(m) => (Some(m.property.name.to_string()), expr_id(&m.object)),
            AstKind::ComputedMemberExpression(m) => (string_literal_value(&m.expression), expr_id(&m.object)),
            _ => return false,
        };
        name.as_deref() == Some("constructor") && self.is_matching_reference(f, st.reference, object)
    }

    fn narrow_type_by_constructor(&mut self, f: FileId, t: TypeId, op: BinaryOperator, identifier: &'a Expression<'a>, assume_true: bool) -> TypeId {
        let equals = matches!(op, BinaryOperator::Equality | BinaryOperator::StrictEquality);
        if (assume_true && !equals) || (!assume_true && equals) {
            return t;
        }
        let it = self.get_type_of_expression(f, identifier);
        if !self.is_function_type(it) && !self.is_constructor_type(it) {
            return t;
        }
        let Some(proto) = self.get_property_of_type(it, "prototype") else { return t };
        let proto_type = self.get_type_of_symbol(proto);
        if self.flags(proto_type).intersects(TypeFlags::ANY) {
            return t;
        }
        let candidate = proto_type;
        if Some(candidate) == self.global_type("Object") || Some(candidate) == self.global_type("Function") {
            return t;
        }
        if self.flags(t).intersects(TypeFlags::ANY) {
            return candidate;
        }
        self.filter_type(t, |c, x| c.is_constructed_by(x, candidate))
    }

    fn is_constructed_by(&mut self, source: TypeId, target: TypeId) -> bool {
        let class = |c: &Self, x: TypeId| c.flags(x).intersects(TypeFlags::OBJECT) && c.object_flags(x).intersects(ObjectFlags::CLASS);
        if class(self, source) || class(self, target) {
            return self.ty(source).symbol == self.ty(target).symbol;
        }
        self.is_type_subtype_of(source, target)
    }

    fn narrow_type_by_boolean_comparison(&mut self, st: &mut FlowState, t: TypeId, expr: NodeId, value: bool, op: BinaryOperator, assume_true: bool) -> TypeId {
        let positive = !matches!(op, BinaryOperator::StrictInequality | BinaryOperator::Inequality);
        let assume_true = (assume_true != value) != positive;
        self.narrow_type(st, t, expr, assume_true)
    }

    /// `narrowTypeByInstanceof`.
    fn narrow_type_by_instanceof(&mut self, st: &mut FlowState, t: TypeId, b: &'a BinaryExpression<'a>, assume_true: bool) -> TypeId {
        let f = st.f;
        let left = self.reference_candidate(f, expr_id(&b.left));
        if !self.is_matching_reference(f, st.reference, left) {
            if assume_true && self.optional_chain_contains_reference(f, left, st.reference) {
                return self.get_adjusted_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL);
            }
            return t;
        }
        // Boxed `Number` / `Boolean` wrapper objects are never constructed in
        // ferrits (`build/expr.rs` folds `x instanceof Number|Boolean` to `false`).
        // Narrowing `assume_true` through the minimal `Number`/`Boolean` lib stub
        // would produce `{}` and corrupt `typeof x === "number" || x instanceof Number`.
        if let Expression::Identifier(id) = b.right.without_parentheses()
            && matches!(id.name.as_str(), "Number" | "Boolean")
            && self
                .resolve_reference(f, id)
                .is_none_or(|sym| self.symbols.globals.get(id.name.as_str()) == Some(&sym))
        {
            return if assume_true { self.never } else { t };
        }
        let right_type = self.get_type_of_expression(f, &b.right);
        let object = self.global_type("Object").unwrap_or(self.error);
        if !self.is_type_derived_from(right_type, object) {
            return t;
        }
        // A `[Symbol.hasInstance]` whose first parameter is a type
        // predicate narrows by that predicate.
        if let Some(sig) = self.get_instanceof_effects_signature(f, b)
            && let Some(p) = self.get_type_predicate_of_signature(sig)
            && p.kind == PredicateKind::Identifier
            && p.parameter_index == Some(0)
            && let Some(pt) = p.ty
        {
            return self.get_narrowed_type(t, pt, assume_true, true);
        }
        let function = self.global_type("Function").unwrap_or(self.error);
        if !self.is_type_derived_from(right_type, function) {
            return t;
        }
        let instance = self.map_type(right_type, |c, x| c.get_instance_type(x));
        let any = self.flags(t).intersects(TypeFlags::ANY);
        if (any && (instance == object || instance == function))
            || (!assume_true && !(self.flags(instance).intersects(TypeFlags::OBJECT) && !self.is_empty_anonymous_object_type(instance)))
        {
            return t;
        }
        self.get_narrowed_type(t, instance, assume_true, true)
    }

    fn get_instance_type(&mut self, constructor: TypeId) -> TypeId {
        if let Some(p) = self.get_type_of_property_of_type(constructor, "prototype")
            && !self.flags(p).intersects(TypeFlags::ANY)
        {
            return p;
        }
        let sigs = self.resolve_structured_type_members(constructor).construct_signatures.clone();
        if !sigs.is_empty() {
            let returns: Vec<TypeId> = sigs
                .into_iter()
                .map(|s| {
                    let e = self.erased_signature(s);
                    self.return_type_of_signature(e)
                })
                .collect();
            return self.get_union_type(&returns);
        }
        self.empty_object
    }

    /// `getNarrowedType`.
    pub(crate) fn get_narrowed_type(&mut self, t: TypeId, candidate: TypeId, assume_true: bool, check_derived: bool) -> TypeId {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return self.get_narrowed_type_worker(t, candidate, assume_true, check_derived);
        }
        let key = (t, candidate, assume_true, check_derived);
        if let Some(n) = self.flow.narrowed.get(&key) {
            return *n;
        }
        let n = self.get_narrowed_type_worker(t, candidate, assume_true, check_derived);
        self.flow.narrowed.insert(key, n);
        n
    }

    fn get_narrowed_type_worker(&mut self, t: TypeId, candidate: TypeId, assume_true: bool, check_derived: bool) -> TypeId {
        if !assume_true {
            if t == candidate {
                return self.never;
            }
            if check_derived {
                return self.filter_type(t, |c, x| !c.is_type_derived_from(x, candidate));
            }
            let t = if self.flags(t).intersects(TypeFlags::UNKNOWN) { self.unknown_union() } else { t };
            let true_type = self.get_narrowed_type(t, candidate, true, false);
            let filtered = self.filter_type(t, |c, x| !c.is_type_subset_of(x, true_type));
            return self.recombine_unknown_type(filtered);
        }
        if self.flags(t).intersects(TypeFlags::ANY_OR_UNKNOWN) {
            return candidate;
        }
        if t == candidate {
            return candidate;
        }
        let narrowed = self.map_type(candidate, |c, n| {
            let direct = c.map_type(t, |c, x| {
                if check_derived {
                    if c.is_type_derived_from(x, n) {
                        x
                    } else if c.is_type_derived_from(n, x) {
                        n
                    } else {
                        c.never
                    }
                } else if c.is_type_strict_subtype_of(x, n) {
                    x
                } else if c.is_type_strict_subtype_of(n, x) {
                    n
                } else if c.is_type_subtype_of(x, n) {
                    x
                } else if c.is_type_subtype_of(n, x) {
                    n
                } else {
                    c.never
                }
            });
            if !c.flags(direct).intersects(TypeFlags::NEVER) {
                return direct;
            }
            c.map_type(t, |c, x| {
                if c.maybe_type_of_kind(x, TypeFlags::INSTANTIABLE) {
                    let constraint = c.base_constraint_of_type(x);
                    let related = match constraint {
                        None => true,
                        Some(k) => {
                            if check_derived {
                                c.is_type_derived_from(n, k)
                            } else {
                                c.is_type_subtype_of(n, k)
                            }
                        }
                    };
                    if related {
                        return c.get_intersection_type(&[x, n], None);
                    }
                }
                c.never
            })
        });
        if !self.flags(narrowed).intersects(TypeFlags::NEVER) {
            narrowed
        } else if self.is_type_subtype_of(candidate, t) {
            candidate
        } else if self.is_type_assignable_to(t, candidate) {
            t
        } else if self.is_type_assignable_to(candidate, t) {
            candidate
        } else {
            self.get_intersection_type(&[t, candidate], None)
        }
    }

    fn narrow_type_by_in_keyword(&mut self, t: TypeId, name_type: TypeId, name: &str, assume_true: bool) -> TypeId {
        let known = self.some_type(t, |c, x| c.is_type_presence_possible(x, name, true));
        if known {
            return self.filter_type(t, |c, x| c.is_type_presence_possible(x, name, assume_true));
        }
        if assume_true && let Some(record) = self.global_symbol("Record") {
            let r = self.type_reference_to_symbol(record, vec![name_type, self.unknown]);
            return self.get_intersection_type(&[t, r], None);
        }
        t
    }

    fn is_type_presence_possible(&mut self, t: TypeId, name: &str, assume_true: bool) -> bool {
        if let Some(p) = self.get_property_of_type(t, name) {
            return self.symbols.get(p).flags.intersects(SymbolFlags::OPTIONAL) || assume_true;
        }
        self.applicable_index_info(t, name).is_some() || !assume_true
    }

    fn narrow_type_by_optional_chain_containment(&mut self, f: FileId, t: TypeId, op: BinaryOperator, value: &'a Expression<'a>, assume_true: bool) -> TypeId {
        let equals = matches!(op, BinaryOperator::Equality | BinaryOperator::StrictEquality);
        let nullable = if matches!(op, BinaryOperator::Equality | BinaryOperator::Inequality) { TypeFlags::NULLABLE } else { TypeFlags::UNDEFINED };
        let vt = self.get_type_of_expression(f, value);
        let remove = (equals != assume_true && self.every_type(vt, |c, x| c.flags(x).intersects(nullable)))
            || (equals == assume_true && self.every_type(vt, |c, x| !c.flags(x).intersects(TypeFlags::ANY_OR_UNKNOWN | nullable)));
        if remove { self.get_adjusted_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL) } else { t }
    }

    // ------------------------------------------------------------ switch

    fn get_type_at_switch_clause(&mut self, st: &mut FlowState, flow: FlowId) -> FlowType {
        let f = st.f;
        let FlowData::Switch { statement, start, end } = st.g.node(flow).data.clone() else { unreachable!("a switch clause has its data") };
        let antecedent = st.g.node(flow).antecedent.expect("a switch clause has an antecedent");
        let AstKind::SwitchStatement(s) = self.nkind(f, statement) else { unreachable!("a switch clause names its switch") };
        let expr = self.skip_parens(f, expr_id(&s.discriminant));
        let ft = self.get_type_at_flow_node(st, antecedent);
        let mut t = ft.t;
        let (start, end) = (start as usize, end as usize);
        if self.is_matching_reference(f, st.reference, expr) {
            t = self.narrow_type_by_switch_on_discriminant(f, t, s, start, end);
        } else if let AstKind::UnaryExpression(u) = self.nkind(f, expr)
            && u.operator == UnaryOperator::Typeof
            && self.is_matching_reference(f, st.reference, expr_id(&u.argument))
        {
            t = self.narrow_type_by_switch_on_typeof(t, s, start, end);
        } else if let AstKind::BooleanLiteral(b) = self.nkind(f, expr)
            && b.value
        {
            t = self.narrow_type_by_switch_on_true(st, t, s, start, end);
        } else {
            if self.optional_chain_contains_reference(f, expr, st.reference) {
                t = self.narrow_type_by_switch_optional_chain_containment(f, t, s, start, end, |c, x| {
                    !c.flags(x).intersects(TypeFlags::UNDEFINED | TypeFlags::NEVER)
                });
            } else if let AstKind::UnaryExpression(u) = self.nkind(f, expr)
                && u.operator == UnaryOperator::Typeof
                && self.optional_chain_contains_reference(f, expr_id(&u.argument), st.reference)
            {
                t = self.narrow_type_by_switch_optional_chain_containment(f, t, s, start, end, |c, x| {
                    !(c.flags(x).intersects(TypeFlags::NEVER) || matches!(&c.ty(x).data, TypeData::Literal { value: Literal::Str(v), .. } if v == "undefined"))
                });
            }
            if let Some(access) = self.get_discriminant_property_access(st, expr, t) {
                t = self.narrow_type_by_discriminant(f, t, access, |c, x| c.narrow_type_by_switch_on_discriminant(f, x, s, start, end));
            }
        }
        self.new_flow_type(t, ft.incomplete)
    }

    fn get_switch_clause_types(&mut self, f: FileId, s: &'a SwitchStatement<'a>) -> Vec<TypeId> {
        let key = Self::decl(f, s.node_id());
        if let Some(t) = self.flow.switch_types.get(&key) {
            return t.clone();
        }
        let mut types = Vec::with_capacity(s.cases.len());
        for c in &s.cases {
            types.push(match &c.test {
                Some(t) => {
                    let x = self.get_type_of_expression(f, t);
                    self.get_regular_type(x)
                }
                None => self.never,
            });
        }
        self.flow.switch_types.insert(key, types.clone());
        types
    }

    /// `narrowTypeBySwitchOnDiscriminant`.
    fn narrow_type_by_switch_on_discriminant(&mut self, f: FileId, t: TypeId, s: &'a SwitchStatement<'a>, start: usize, end: usize) -> TypeId {
        let switch_types = self.get_switch_clause_types(f, s);
        if switch_types.is_empty() {
            return t;
        }
        let clause_types = switch_types[start..end].to_vec();
        let has_default = start == end || clause_types.contains(&self.never);
        if self.flags(t).intersects(TypeFlags::UNKNOWN) && !has_default {
            let mut ground: Option<Vec<TypeId>> = None;
            for (i, &x) in clause_types.iter().enumerate() {
                let xf = self.flags(x);
                if xf.intersects(TypeFlags::PRIMITIVE | TypeFlags::NON_PRIMITIVE) {
                    if let Some(g) = &mut ground {
                        g.push(x);
                    }
                } else if xf.intersects(TypeFlags::OBJECT) {
                    let g = ground.get_or_insert_with(|| clause_types[..i].to_vec());
                    g.push(self.non_primitive);
                } else {
                    return t;
                }
            }
            return self.get_union_type(&ground.unwrap_or(clause_types));
        }
        let discriminant = self.get_union_type(&clause_types);
        let case_type = if self.flags(discriminant).intersects(TypeFlags::NEVER) {
            self.never
        } else {
            let mut case = None;
            if self.flags(discriminant).intersects(TypeFlags::PRIMITIVE) && self.is_uniform_union_type(t) {
                let regular = self.get_regular_type(discriminant);
                if self.union_contains_type(t, regular) {
                    case = Some(regular);
                }
            }
            match case {
                Some(c) => c,
                None => {
                    let filtered = self.filter_type(t, |c, x| c.are_types_comparable(discriminant, x));
                    self.replace_primitives_with_literals(filtered, discriminant)
                }
            }
        };
        if !has_default {
            return case_type;
        }
        let default_type = self.filter_type(t, |c, x| {
            if !c.is_unit_like_type(x) {
                return true;
            }
            let u = if c.flags(x).intersects(TypeFlags::UNDEFINED) {
                c.undefined
            } else {
                let e = c.extract_unit_type(x);
                c.get_regular_type(e)
            };
            !switch_types.iter().any(|st| is_unit_type(c, *st) && c.are_types_comparable(*st, u))
        });
        if self.flags(case_type).intersects(TypeFlags::NEVER) {
            return default_type;
        }
        self.get_union_type(&[case_type, default_type])
    }

    fn switch_typeof_witnesses(&self, s: &'a SwitchStatement<'a>) -> Option<Vec<String>> {
        let mut witnesses = vec![String::new(); s.cases.len()];
        for (i, c) in s.cases.iter().enumerate() {
            if let Some(t) = &c.test {
                let text = string_literal_value(t)?;
                if !witnesses.contains(&text) {
                    witnesses[i] = text;
                }
            }
        }
        Some(witnesses)
    }

    fn not_equal_facts_from_typeof_switch(start: usize, end: usize, witnesses: &[String]) -> TypeFacts {
        let mut facts = TypeFacts::NONE;
        for (i, w) in witnesses.iter().enumerate() {
            if (i < start || i >= end) && !w.is_empty() {
                facts |= typeof_ne_facts(w);
            }
        }
        facts
    }

    fn narrow_type_by_switch_on_typeof(&mut self, t: TypeId, s: &'a SwitchStatement<'a>, start: usize, end: usize) -> TypeId {
        let Some(witnesses) = self.switch_typeof_witnesses(s) else { return t };
        let default_index = s.cases.iter().position(|c| c.test.is_none());
        let has_default = start == end || default_index.is_some_and(|d| d >= start && d < end);
        if has_default {
            let not_equal = Self::not_equal_facts_from_typeof_switch(start, end, &witnesses);
            return self.filter_type(t, |c, x| c.get_type_facts(x, not_equal) == not_equal);
        }
        let parts: Vec<TypeId> = witnesses[start..end].iter().map(|w| if w.is_empty() { self.never } else { self.narrow_type_by_type_name(t, w) }).collect();
        self.get_union_type(&parts)
    }

    fn narrow_type_by_switch_on_true(&mut self, st: &mut FlowState, t: TypeId, s: &'a SwitchStatement<'a>, start: usize, end: usize) -> TypeId {
        let default_index = s.cases.iter().position(|c| c.test.is_none());
        let has_default = start == end || default_index.is_some_and(|d| d >= start && d < end);
        let mut t = t;
        for c in &s.cases[..start] {
            if let Some(e) = &c.test {
                t = self.narrow_type(st, t, expr_id(e), false);
            }
        }
        if has_default {
            for c in &s.cases[end..] {
                if let Some(e) = &c.test {
                    t = self.narrow_type(st, t, expr_id(e), false);
                }
            }
            return t;
        }
        let mut parts = Vec::new();
        for c in &s.cases[start..end] {
            parts.push(match &c.test {
                Some(e) => self.narrow_type(st, t, expr_id(e), true),
                None => self.never,
            });
        }
        self.get_union_type(&parts)
    }

    fn narrow_type_by_switch_optional_chain_containment(
        &mut self,
        f: FileId,
        t: TypeId,
        s: &'a SwitchStatement<'a>,
        start: usize,
        end: usize,
        check: impl Fn(&Self, TypeId) -> bool,
    ) -> TypeId {
        let types = self.get_switch_clause_types(f, s);
        if start != end && types[start..end].iter().all(|x| check(self, *x)) {
            return self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL);
        }
        t
    }

    /// `isExhaustiveSwitchStatement`.
    pub(crate) fn is_exhaustive_switch_statement(&mut self, f: FileId, s: &'a SwitchStatement<'a>) -> bool {
        let key = Self::decl(f, s.node_id());
        match self.flow.exhaustive.get(&key) {
            Some(Some(v)) => return *v,
            Some(None) => {
                self.flow.exhaustive.insert(key, Some(false));
                return false;
            }
            None => {}
        }
        self.flow.exhaustive.insert(key, None);
        let v = self.compute_exhaustive_switch_statement(f, s);
        if let Some(None) = self.flow.exhaustive.get(&key) {
            self.flow.exhaustive.insert(key, Some(v));
        }
        self.flow.exhaustive.get(&key).copied().flatten().unwrap_or(false)
    }

    fn compute_exhaustive_switch_statement(&mut self, f: FileId, s: &'a SwitchStatement<'a>) -> bool {
        if let Expression::UnaryExpression(u) = &s.discriminant
            && u.operator == UnaryOperator::Typeof
        {
            let Some(witnesses) = self.switch_typeof_witnesses(s) else { return false };
            let operand = self.check_expression_cached(f, &u.argument);
            let constraint = self.base_constraint_of_type(operand).unwrap_or(operand);
            let not_equal = Self::not_equal_facts_from_typeof_switch(0, 0, &witnesses);
            if self.flags(constraint).intersects(TypeFlags::ANY_OR_UNKNOWN) {
                return ALL_TYPEOF_NE.0 & not_equal.0 == ALL_TYPEOF_NE.0;
            }
            return !self.some_type(constraint, |c, x| c.get_type_facts(x, not_equal) == not_equal);
        }
        let t = self.check_expression_cached(f, &s.discriminant);
        let t = self.base_constraint_of_type(t).unwrap_or(t);
        if !is_literal_type(self, t) {
            return false;
        }
        let switch_types = self.get_switch_clause_types(f, s);
        if switch_types.is_empty() || switch_types.iter().any(|x| !self.flags(*x).intersects(TypeFlags::UNIT | TypeFlags::NEVER)) {
            return false;
        }
        let regular = self.map_type(t, |c, x| c.get_regular_type(x));
        let members = if self.flags(regular).intersects(TypeFlags::UNION) { self.ty(regular).types().to_vec() } else { vec![regular] };
        members.iter().all(|m| switch_types.contains(m))
    }

    // ------------------------------------------------------------ labels

    /// `getTypeAtFlowBranchLabel`.
    fn get_type_at_flow_branch_label(&mut self, st: &mut FlowState, antecedents: &[FlowId]) -> FlowType {
        let mut types: Vec<TypeId> = Vec::new();
        let mut subtype_reduction = false;
        let mut seen_incomplete = false;
        let mut bypass = None;
        // Past a path that is the declared type, when the reference is always
        // assigned, only subtypes of it are left to see.
        let always_assigned = st.declared == st.initial;
        for &a in antecedents {
            if bypass.is_none()
                && st.g.node(a).flags.intersects(FlowFlags::SWITCH_CLAUSE)
                && matches!(st.g.node(a).data, FlowData::Switch { start, end, .. } if start == end)
            {
                bypass = Some(a);
                continue;
            }
            let ft = self.get_type_at_flow_node(st, a);
            if always_assigned && ft.t == st.declared {
                return FlowType { t: ft.t, incomplete: false };
            }
            if !types.contains(&ft.t) {
                types.push(ft.t);
            }
            if !self.is_type_subset_of(ft.t, st.initial) {
                subtype_reduction = true;
            }
            seen_incomplete |= ft.incomplete;
        }
        if let Some(b) = bypass {
            let ft = self.get_type_at_flow_node(st, b);
            let FlowData::Switch { statement, .. } = st.g.node(b).data.clone() else { unreachable!("a bypass is a switch clause") };
            if !self.flags(ft.t).intersects(TypeFlags::NEVER) && !types.contains(&ft.t) {
                let AstKind::SwitchStatement(s) = self.nkind(st.f, statement) else { unreachable!("a bypass names its switch") };
                if !self.is_exhaustive_switch_statement(st.f, s) {
                    if always_assigned && ft.t == st.declared {
                        return FlowType { t: ft.t, incomplete: false };
                    }
                    types.push(ft.t);
                    if !self.is_type_subset_of(ft.t, st.initial) {
                        subtype_reduction = true;
                    }
                    seen_incomplete |= ft.incomplete;
                }
            }
        }
        let reduction = if subtype_reduction { UnionReduction::Subtype } else { UnionReduction::Literal };
        let t = self.get_union_or_evolving_array_type(st, &types, reduction);
        self.new_flow_type(t, seen_incomplete)
    }

    fn get_union_or_evolving_array_type(&mut self, st: &FlowState, types: &[TypeId], reduction: UnionReduction) -> TypeId {
        if self.is_evolving_array_type_list(types) {
            let elements: Vec<TypeId> = types.iter().map(|t| self.element_type_of_evolving_array(*t)).collect();
            let u = self.get_union_type(&elements);
            return self.get_evolving_array_type(u);
        }
        let finalized: Vec<TypeId> = types.iter().map(|t| self.finalize_evolving_array_type(*t)).collect();
        let u = self.get_union_type_ex(&finalized, reduction, None, None);
        let result = self.recombine_unknown_type(u);
        if result != st.declared
            && self.flags(result).intersects(TypeFlags::UNION)
            && self.flags(st.declared).intersects(TypeFlags::UNION)
            && self.ty(result).types() == self.ty(st.declared).types()
        {
            return st.declared;
        }
        result
    }

    /// `getTypeAtFlowLoopLabel`.
    fn get_type_at_flow_loop_label(&mut self, st: &mut FlowState, flow: FlowId, antecedents: &[FlowId]) -> FlowType {
        if st.ref_key.is_none() {
            st.ref_key = Some(self.flow_reference_key(st));
        }
        let Some(Some(ref_key)) = st.ref_key.clone() else {
            return FlowType { t: st.declared, incomplete: false };
        };
        let key = (st.f, flow, ref_key);
        if let Some(t) = self.flow.loop_cache.get(&key) {
            return FlowType { t: *t, incomplete: false };
        }
        let in_process = self.flow.loop_stack.iter().find(|l| l.key == key && !l.types.is_empty()).map(|l| l.types.clone());
        if let Some(types) = in_process {
            let t = self.get_union_or_evolving_array_type(st, &types, UnionReduction::Literal);
            return self.new_flow_type(t, true);
        }
        let mut types: Vec<TypeId> = Vec::new();
        let mut subtype_reduction = false;
        let mut first: Option<FlowType> = None;
        for &a in antecedents {
            let ft = if first.is_none() {
                let ft = self.get_type_at_flow_node(st, a);
                first = Some(ft);
                ft
            } else {
                self.flow.loop_stack.push(LoopInfo { key: key.clone(), types: types.clone() });
                let save = self.flow.type_cache.take();
                let ft = self.get_type_at_flow_node(st, a);
                self.flow.type_cache = save;
                self.flow.loop_stack.pop();
                if let Some(t) = self.flow.loop_cache.get(&key) {
                    return FlowType { t: *t, incomplete: false };
                }
                ft
            };
            if !types.contains(&ft.t) {
                types.push(ft.t);
            }
            if !self.is_type_subset_of(ft.t, st.initial) {
                subtype_reduction = true;
            }
            if ft.t == st.declared {
                break;
            }
        }
        let reduction = if subtype_reduction { UnionReduction::Subtype } else { UnionReduction::Literal };
        let result = self.get_union_or_evolving_array_type(st, &types, reduction);
        if first.is_some_and(|x| x.incomplete) {
            return self.new_flow_type(result, true);
        }
        self.flow.loop_cache.insert(key, result);
        FlowType { t: result, incomplete: false }
    }

    /// `getFlowReferenceKey`: the symbol and property names of a dotted
    /// reference, with its declared and initial types and container.
    fn flow_reference_key(&mut self, st: &FlowState) -> Option<String> {
        let mut out = String::new();
        // A host's narrowing modes read stores and assertions apart, so
        // they key apart.
        if self.stores_keep_declared {
            out.push('s');
        }
        if self.options.assertions_keep_impossible {
            out.push('a');
        }
        if self.write_flow_cache_key(st.f, &mut out, st.reference, st.declared, st.initial, st.container) { Some(out) } else { None }
    }

    fn write_flow_cache_key(&mut self, f: FileId, out: &mut String, node: NodeId, declared: TypeId, initial: TypeId, container: Option<NodeId>) -> bool {
        use std::fmt::Write as _;
        match self.nkind(f, node) {
            AstKind::IdentifierReference(r) => {
                let Some(sym) = self.resolve_reference(f, r) else { return false };
                let _ = write!(out, "{}", sym.0);
                self.write_flow_key_tail(out, declared, initial, container);
                true
            }
            AstKind::ThisExpression(_) => {
                self.write_flow_key_tail(out, declared, initial, container);
                true
            }
            AstKind::TSNonNullExpression(n) => self.write_flow_cache_key(f, out, expr_id(&n.expression), declared, initial, container),
            AstKind::ParenthesizedExpression(p) => self.write_flow_cache_key(f, out, expr_id(&p.expression), declared, initial, container),
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_) => {
                let object = self.access_object(f, node).expect("an access has an object");
                if let Some(name) = self.accessed_property_name(f, node) {
                    if !self.write_flow_cache_key(f, out, object, declared, initial, container) {
                        return false;
                    }
                    out.push('.');
                    out.push_str(&name);
                    return true;
                }
                if let AstKind::ComputedMemberExpression(m) = self.nkind(f, node)
                    && let Expression::Identifier(arg) = &m.expression
                    && let Some(sym) = self.resolve_reference(f, arg)
                    && (self.is_constant_variable(sym) || (self.is_parameter_or_mutable_local_variable(sym) && !self.is_symbol_assigned(sym)))
                {
                    if !self.write_flow_cache_key(f, out, object, declared, initial, container) {
                        return false;
                    }
                    let _ = write!(out, ".@{}", sym.0);
                    return true;
                }
                false
            }
            AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_) | AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                let _ = write!(out, "{}#{}", node.index(), declared.0);
                true
            }
            AstKind::BindingProperty(_) => {
                let (Some((object, _)), Some(name)) = (self.destructured_access(f, node), self.accessed_property_name(f, node)) else {
                    return false;
                };
                if !self.write_flow_cache_key(f, out, object, declared, initial, container) {
                    return false;
                }
                out.push('.');
                out.push_str(&name);
                true
            }
            _ => false,
        }
    }

    fn write_flow_key_tail(&self, out: &mut String, declared: TypeId, initial: TypeId, container: Option<NodeId>) {
        use std::fmt::Write as _;
        let _ = write!(out, ":{}", declared.0);
        if initial != declared {
            let _ = write!(out, "={}", initial.0);
        }
        if let Some(c) = container {
            let _ = write!(out, "@{}", c.index());
        }
    }

    // ------------------------------------------------------ evolving arrays

    /// `getTypeAtFlowArrayMutation`.
    fn get_type_at_flow_array_mutation(&mut self, st: &mut FlowState, flow: FlowId) -> Option<FlowType> {
        if st.declared != self.auto_type && st.declared != self.auto_array_type {
            return None;
        }
        let f = st.f;
        let node = st.g.node(flow).node?;
        let antecedent = st.g.node(flow).antecedent?;
        let (object, call, assignment) = match self.nkind(f, node) {
            AstKind::CallExpression(c) => match &c.callee {
                Expression::StaticMemberExpression(m) => (expr_id(&m.object), Some(c), None),
                _ => return None,
            },
            AstKind::AssignmentExpression(a) => match &a.left {
                AssignmentTarget::ComputedMemberExpression(m) => (expr_id(&m.object), None, Some((a, &**m))),
                _ => return None,
            },
            _ => return None,
        };
        let candidate = self.reference_candidate(f, object);
        if !self.is_matching_reference(f, st.reference, candidate) {
            return None;
        }
        let ft = self.get_type_at_flow_node(st, antecedent);
        if !self.object_flags(ft.t).intersects(ObjectFlags::EVOLVING_ARRAY) {
            return Some(ft);
        }
        let mut evolved = ft.t;
        if let Some(c) = call {
            for a in &c.arguments {
                if let Some(e) = a.as_expression() {
                    evolved = self.add_evolving_array_element_type(f, evolved, e);
                }
            }
        } else if let Some((a, m)) = assignment {
            let index = self.get_context_free_type_of_expression(f, &m.expression);
            if self.is_type_assignable_to_kind(index, TypeFlags::NUMBER_LIKE, false) {
                evolved = self.add_evolving_array_element_type(f, evolved, &a.right);
            }
        }
        Some(self.new_flow_type(evolved, ft.incomplete))
    }

    pub(crate) fn get_evolving_array_type(&mut self, element: TypeId) -> TypeId {
        if let Some(t) = self.flow.evolving.get(&element) {
            return *t;
        }
        let mut ty = Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::EvolvingArray { element }));
        ty.object_flags = ObjectFlags::EVOLVING_ARRAY;
        let t = self.add(ty);
        self.flow.evolving.insert(element, t);
        t
    }

    fn element_type_of_evolving_array(&self, t: TypeId) -> TypeId {
        match self.ty(t).data {
            TypeData::Object(ObjectKind::EvolvingArray { element }) => element,
            _ => self.never,
        }
    }

    fn is_evolving_array_type_list(&self, types: &[TypeId]) -> bool {
        let mut has = false;
        for &t in types {
            if !self.flags(t).intersects(TypeFlags::NEVER) {
                if !self.object_flags(t).intersects(ObjectFlags::EVOLVING_ARRAY) {
                    return false;
                }
                has = true;
            }
        }
        has
    }

    /// `isEvolvingArrayOperationTarget`: `x` in `x.length`, `x.push(v)`,
    /// `x.unshift(v)` or `x[n] = v`.
    pub(crate) fn is_evolving_array_operation_target(&mut self, f: FileId, node: NodeId) -> bool {
        let root = self.reference_root(f, node);
        let parent = self.nparent(f, root);
        let length_push_or_unshift = match self.nkind(f, parent) {
            AstKind::StaticMemberExpression(m) if expr_id(&m.object) == root => {
                let name = m.property.name.as_str();
                name == "length"
                    || (matches!(name, "push" | "unshift")
                        && matches!(self.nkind(f, self.nparent(f, parent)), AstKind::CallExpression(c) if c.callee.node_id() == parent))
            }
            _ => false,
        };
        if length_push_or_unshift {
            return true;
        }
        if let AstKind::ComputedMemberExpression(m) = self.nkind(f, parent)
            && expr_id(&m.object) == root
            && let AstKind::AssignmentExpression(a) = self.nkind(f, self.nparent(f, parent))
            && a.operator == AssignmentOperator::Assign
            && a.left.node_id() == parent
        {
            let index = self.get_type_of_expression(f, &m.expression);
            return self.is_type_assignable_to_kind(index, TypeFlags::NUMBER_LIKE, false);
        }
        false
    }

    fn add_evolving_array_element_type(&mut self, f: FileId, evolving: TypeId, e: &'a Expression<'a>) -> TypeId {
        let t = self.get_context_free_type_of_expression(f, e);
        let base = self.base_type_of_literal(t);
        let new_element = self.regular_object_literal(base);
        let element = self.element_type_of_evolving_array(evolving);
        if self.is_type_subset_of(new_element, element) {
            return evolving;
        }
        let u = self.get_union_type(&[element, new_element]);
        self.get_evolving_array_type(u)
    }

    pub(crate) fn finalize_evolving_array_type(&mut self, t: TypeId) -> TypeId {
        let TypeData::Object(ObjectKind::EvolvingArray { element }) = self.ty(t).data else { return t };
        if let Some(x) = self.flow.final_arrays.get(&t) {
            return *x;
        }
        let r = if self.flags(element).intersects(TypeFlags::NEVER) {
            self.auto_array_type
        } else if self.flags(element).intersects(TypeFlags::UNION) {
            let members = self.ty(element).types().to_vec();
            let u = self.get_union_type_ex(&members, UnionReduction::Subtype, None, None);
            self.create_array_type(u, false)
        } else {
            self.create_array_type(element, false)
        };
        self.flow.final_arrays.insert(t, r);
        r
    }

    // -------------------------------------------------------- references

    pub(crate) fn skip_parens(&self, f: FileId, id: NodeId) -> NodeId {
        let mut id = id;
        while let AstKind::ParenthesizedExpression(p) = self.nkind(f, id) {
            id = expr_id(&p.expression);
        }
        id
    }

    /// The object of an access expression.
    fn access_object(&self, f: FileId, id: NodeId) -> Option<NodeId> {
        match self.nkind(f, id) {
            AstKind::StaticMemberExpression(m) => Some(expr_id(&m.object)),
            AstKind::ComputedMemberExpression(m) => Some(expr_id(&m.object)),
            AstKind::PrivateFieldExpression(m) => Some(expr_id(&m.object)),
            _ => None,
        }
    }

    /// The node a chain element continues from, for optional chains.
    pub(crate) fn chain_object(&self, f: FileId, id: NodeId) -> Option<NodeId> {
        match self.nkind(f, id) {
            AstKind::StaticMemberExpression(m) => Some(expr_id(&m.object)),
            AstKind::ComputedMemberExpression(m) => Some(expr_id(&m.object)),
            AstKind::PrivateFieldExpression(m) => Some(expr_id(&m.object)),
            AstKind::CallExpression(c) => Some(expr_id(&c.callee)),
            AstKind::TSNonNullExpression(n) => Some(expr_id(&n.expression)),
            _ => None,
        }
    }

    pub(crate) fn is_chain_root(&self, f: FileId, id: NodeId) -> bool {
        match self.nkind(f, id) {
            AstKind::StaticMemberExpression(m) => m.optional,
            AstKind::ComputedMemberExpression(m) => m.optional,
            AstKind::PrivateFieldExpression(m) => m.optional,
            AstKind::CallExpression(c) => c.optional,
            _ => false,
        }
    }

    /// Whether a node is part of an optional chain, at or past its `?.`.
    pub(crate) fn is_optional_chain_node(&self, f: FileId, id: NodeId) -> bool {
        // A trailing `!` ends a chain rather than continuing it: it is part of
        // the chain only where another access follows (`tryReparseOptionalChain`).
        if matches!(self.nkind(f, id), AstKind::TSNonNullExpression(_)) && matches!(self.nkind(f, self.sem(f).nodes().parent_id(id)), AstKind::ChainExpression(_)) {
            return false;
        }
        let mut node = id;
        loop {
            let nodes = self.sem(f).nodes();
            let p = nodes.parent_id(node);
            match nodes.kind(p) {
                AstKind::ChainExpression(_) => break,
                _ if self.chain_object(f, p) == Some(node) => node = p,
                _ => return false,
            }
        }
        let mut cur = Some(id);
        while let Some(n) = cur {
            if self.is_chain_root(f, n) {
                return true;
            }
            cur = self.chain_object(f, n).filter(|o| self.chain_object(f, *o).is_some());
        }
        false
    }

    pub(crate) fn is_expression_of_optional_chain_root(&self, f: FileId, id: NodeId) -> bool {
        let p = self.nparent(f, id);
        self.is_chain_root(f, p) && self.chain_object(f, p) == Some(id) && self.is_optional_chain_node(f, p)
    }

    pub(crate) fn node_symbol(&self, f: FileId, id: NodeId) -> Option<SymbolId> {
        match self.nkind(f, id) {
            AstKind::IdentifierReference(r) => self.resolve_reference(f, r),
            AstKind::BindingIdentifier(b) => self.binding_symbol(f, b),
            _ => None,
        }
    }

    /// `isMatchingReference`.
    /// `getParentElementAccess`, with where its flow is read: a binding
    /// property stands for `parent["name"]`, the parent being the
    /// declaration's initializer or the property this pattern is the value
    /// of. `tsc` builds a synthetic element access for it; here the property
    /// node is the reference and this is its object.
    fn destructured_access(&self, f: FileId, property: NodeId) -> Option<(NodeId, NodeId)> {
        let AstKind::BindingProperty(_) = self.nkind(f, property) else { return None };
        let pattern = self.nparent(f, property);
        let owner = self.nparent(f, pattern);
        match self.nkind(f, owner) {
            AstKind::VariableDeclarator(v) => {
                let initializer = expr_id(v.init.as_ref()?);
                Some((initializer, initializer))
            }
            AstKind::BindingProperty(_) => {
                let (_, location) = self.destructured_access(f, owner)?;
                Some((owner, location))
            }
            _ => None,
        }
    }

    /// `getFlowTypeOfDestructuring`: what a property read by a binding
    /// pattern holds where the pattern is, `declared` narrowed by the tests
    /// and stores on the way there.
    pub(crate) fn get_flow_type_of_destructuring(&mut self, f: FileId, property: NodeId, declared: TypeId) -> TypeId {
        match self.destructured_access(f, property) {
            Some((_, location)) if self.accessed_property_name(f, property).is_some() => {
                self.get_flow_type_of_reference_at(f, property, declared, None, None, location)
            }
            _ => declared,
        }
    }

    pub(crate) fn is_matching_reference(&mut self, f: FileId, source: NodeId, target: NodeId) -> bool {
        match self.nkind(f, target) {
            AstKind::ParenthesizedExpression(p) => return self.is_matching_reference(f, source, expr_id(&p.expression)),
            AstKind::TSNonNullExpression(n) => return self.is_matching_reference(f, source, expr_id(&n.expression)),
            AstKind::ChainExpression(_) => return self.is_matching_reference(f, source, self.skip_chain_expression(f, target)),
            AstKind::AssignmentExpression(a) => {
                return a.operator == AssignmentOperator::Assign && self.is_matching_reference(f, source, a.left.node_id());
            }
            AstKind::SequenceExpression(s) => {
                return s.expressions.last().is_some_and(|l| self.is_matching_reference(f, source, expr_id(l)));
            }
            _ => {}
        }
        match self.nkind(f, source) {
            AstKind::ImportMeta(_) => matches!(self.nkind(f, target), AstKind::ImportMeta(_)),
            AstKind::NewTarget(_) => matches!(self.nkind(f, target), AstKind::NewTarget(_)),
            AstKind::IdentifierReference(_) | AstKind::BindingIdentifier(_) => match self.nkind(f, target) {
                AstKind::IdentifierReference(_) | AstKind::BindingIdentifier(_) => {
                    let s = self.node_symbol(f, source);
                    s.is_some() && s == self.node_symbol(f, target)
                }
                _ => false,
            },
            AstKind::ThisExpression(_) => matches!(self.nkind(f, target), AstKind::ThisExpression(_)),
            AstKind::Super(_) => matches!(self.nkind(f, target), AstKind::Super(_)),
            AstKind::TSNonNullExpression(n) => self.is_matching_reference(f, expr_id(&n.expression), target),
            AstKind::ParenthesizedExpression(p) => self.is_matching_reference(f, expr_id(&p.expression), target),
            AstKind::ChainExpression(_) => self.is_matching_reference(f, self.skip_chain_expression(f, source), target),
            AstKind::TSSatisfiesExpression(s) => self.is_matching_reference(f, expr_id(&s.expression), target),
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_) => {
                if let Some(sn) = self.accessed_property_name(f, source)
                    && self.is_access_expression(f, target)
                    && let Some(tn) = self.accessed_property_name(f, target)
                {
                    let (so, to) = (self.access_object(f, source).expect("access"), self.access_object(f, target).expect("access"));
                    return tn == sn && self.is_matching_reference(f, so, to);
                }
                if let (AstKind::ComputedMemberExpression(sm), AstKind::ComputedMemberExpression(tm)) = (self.nkind(f, source), self.nkind(f, target))
                    && let (Expression::Identifier(sa), Expression::Identifier(ta)) = (&sm.expression, &tm.expression)
                    && let Some(sym) = self.resolve_reference(f, sa)
                    && Some(sym) == self.resolve_reference(f, ta)
                    && (self.is_constant_variable(sym) || (self.is_parameter_or_mutable_local_variable(sym) && !self.is_symbol_assigned(sym)))
                {
                    return self.is_matching_reference(f, expr_id(&sm.object), expr_id(&tm.object));
                }
                false
            }
            AstKind::SequenceExpression(s) => s.expressions.last().is_some_and(|l| self.is_matching_reference(f, expr_id(l), target)),
            AstKind::BindingProperty(_) => {
                if let Some(sn) = self.accessed_property_name(f, source)
                    && self.is_access_expression(f, target)
                    && let Some(tn) = self.accessed_property_name(f, target)
                    && let Some((so, _)) = self.destructured_access(f, source)
                {
                    let to = self.access_object(f, target).expect("access");
                    return tn == sn && self.is_matching_reference(f, so, to);
                }
                false
            }
            _ => false,
        }
    }

    /// `getAccessedPropertyName`.
    pub(crate) fn accessed_property_name(&mut self, f: FileId, access: NodeId) -> Option<String> {
        match self.nkind(f, access) {
            AstKind::StaticMemberExpression(m) => Some(m.property.name.to_string()),
            AstKind::PrivateFieldExpression(m) => Some(format!("#{}", m.field.name)),
            AstKind::ComputedMemberExpression(m) => match &m.expression {
                Expression::StringLiteral(s) => Some(s.value.to_string()),
                Expression::NumericLiteral(n) => Some(crate::binder::number_name(n.value)),
                Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                    Some(t.quasis.iter().map(|q| q.value.cooked.map(|c| c.to_string()).unwrap_or_default()).collect())
                }
                e if crate::flow_binder::is_entity_name_expression(e) => self.name_from_entity_name_expression(f, e),
                _ => None,
            },
            AstKind::BindingProperty(p) => crate::binder::property_key_name(&p.key),
            AstKind::BindingIdentifier(_) => {
                let AstKind::ArrayPattern(a) = self.nkind(f, self.nparent(f, access)) else { return None };
                let index = a.elements.iter().position(|e| e.as_ref().is_some_and(|e| matches!(e, BindingPattern::BindingIdentifier(b) if b.node_id() == access)))?;
                Some(index.to_string())
            }
            _ => None,
        }
    }

    /// `getNarrowedTypeOfSymbol`: a variable destructured from a union,
    /// const or a parameter never assigned, is read off the union as the
    /// conditions on its siblings narrow it.
    pub(crate) fn get_narrowed_type_of_symbol(&mut self, f: FileId, s: SymbolId, location: NodeId) -> TypeId {
        let t = self.get_type_of_symbol(s);
        let Some(at) = self.narrowing_pattern(f, s) else { return t };
        let key = Self::decl(f, location);
        if !self.in_check_identifier.insert(key) {
            return t;
        }
        let parent_type = self.declared_type_of_binding(f, at.pattern);
        self.in_check_identifier.remove(&key);
        self.narrow_through_pattern(f, at, parent_type, location).unwrap_or(t)
    }

    /// The pattern a destructured name was read out of, where a test on a
    /// sibling it declares narrows the parent it came from.
    pub(crate) fn narrowing_pattern(&mut self, f: FileId, s: SymbolId) -> Option<NarrowingPattern> {
        let d = self.symbols.get(s).value_declaration?;
        if d.file != f {
            return None;
        }
        // The declaration a destructured name has is its parameter or
        // declarator; the element is its identifier in the pattern.
        let pattern = match self.nkind(f, d.node) {
            AstKind::FormalParameter(p) => &p.pattern,
            AstKind::VariableDeclarator(v) => &v.id,
            _ => return None,
        };
        let element = pattern.get_binding_identifiers().into_iter().find(|b| self.binding_symbol(f, b) == Some(s)).map(|b| b.node_id())?;
        let parent = self.nparent(f, element);
        let pattern = match self.nkind(f, parent) {
            AstKind::BindingProperty(_) => self.nparent(f, parent),
            AstKind::ArrayPattern(_) => parent,
            _ => return None,
        };
        let count = match self.nkind(f, pattern) {
            AstKind::ObjectPattern(o) => o.properties.len() + usize::from(o.rest.is_some()),
            AstKind::ArrayPattern(a) => a.elements.len() + usize::from(a.rest.is_some()),
            _ => return None,
        };
        if count < 2 {
            return None;
        }
        let mut root = self.nparent(f, pattern);
        while let AstKind::BindingProperty(_) | AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_) | AstKind::AssignmentPattern(_) | AstKind::BindingRestElement(_) =
            self.nkind(f, root)
        {
            root = self.nparent(f, root);
        }
        let is_parameter = matches!(self.nkind(f, root), AstKind::FormalParameter(_));
        let constant = matches!(self.nkind(f, root), AstKind::VariableDeclarator(_))
            && matches!(self.nkind(f, self.nparent(f, root)), AstKind::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const);
        if !constant && !is_parameter {
            return None;
        }
        Some(NarrowingPattern { element, pattern, root, is_parameter })
    }

    /// An element's type read out of its parent as narrowed where `location`
    /// is; nothing where the parent is not a union or a parameter's names are
    /// assigned to.
    pub(crate) fn narrow_through_pattern(&mut self, f: FileId, at: NarrowingPattern, parent_type: TypeId, location: NodeId) -> Option<TypeId> {
        let constraint = self.map_type(parent_type, |c, x| c.base_constraint_or_type(x));
        if !self.flags(constraint).intersects(TypeFlags::UNION) || (at.is_parameter && self.is_some_symbol_assigned(f, at.root)) {
            return None;
        }
        let narrowed = self.get_flow_type_of_reference_at(f, at.pattern, constraint, Some(constraint), None, location);
        if self.flags(narrowed).intersects(TypeFlags::NEVER) {
            return Some(self.never);
        }
        Some(self.binding_element_type_from_parent(f, at.element, None, Some(narrowed)))
    }

    /// `isSomeSymbolAssigned`: any variable a parameter's pattern declares
    /// is assigned somewhere.
    fn is_some_symbol_assigned(&mut self, f: FileId, parameter: NodeId) -> bool {
        let AstKind::FormalParameter(p) = self.nkind(f, parameter) else { return false };
        let ids: Vec<SymbolId> = p.pattern.get_binding_identifiers().iter().filter_map(|b| self.binding_symbol(f, b)).collect();
        ids.into_iter().any(|s| self.is_symbol_assigned(s))
    }

    fn name_from_entity_name_expression(&mut self, f: FileId, e: &'a Expression<'a>) -> Option<String> {
        let Expression::Identifier(r) = e else { return None };
        let sym = self.resolve_reference(f, r)?;
        if !self.is_constant_variable(sym) && !self.symbols.get(sym).flags.intersects(SymbolFlags::ENUM_MEMBER) {
            return None;
        }
        let t = self.get_type_of_symbol(sym);
        self.property_name_of_type(t)
    }

    /// The property name a literal or unique symbol type spells.
    pub(crate) fn property_name_of_type(&self, t: TypeId) -> Option<String> {
        match &self.ty(t).data {
            TypeData::Literal { value: Literal::Str(s), .. } => Some(s.clone()),
            TypeData::Literal { value: Literal::Num(bits), .. } => Some(crate::binder::number_name(f64::from_bits(*bits))),
            TypeData::UniqueSymbol { name } => Some(name.clone()),
            _ => None,
        }
    }

    /// `isConstantReference`.
    fn is_constant_reference(&mut self, f: FileId, node: NodeId) -> bool {
        match self.nkind(f, node) {
            AstKind::ThisExpression(_) => true,
            AstKind::IdentifierReference(r) => match self.resolve_reference(f, r) {
                Some(sym) => {
                    self.is_constant_variable(sym)
                        || (self.is_parameter_or_mutable_local_variable(sym) && !self.is_symbol_assigned(sym))
                        || self.symbols.get(sym).value_declaration.is_some_and(|d| matches!(self.kind(d), AstKind::Function(func) if func.is_expression()))
                }
                None => false,
            },
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_) => {
                let object = self.access_object(f, node).expect("access");
                if !self.is_constant_reference(f, object) {
                    return false;
                }
                match self.resolved_symbols.get(&Self::decl(f, node)).copied() {
                    Some(p) => self.is_readonly_symbol(p),
                    None => false,
                }
            }
            _ => false,
        }
    }

    /// `containsMatchingReference`: `target` is a prefix of the dotted
    /// `source`.
    pub(crate) fn contains_matching_reference(&mut self, f: FileId, source: NodeId, target: NodeId) -> bool {
        let mut s = source;
        while let Some(o) = self.access_object(f, s) {
            s = o;
            if self.is_matching_reference(f, s, target) {
                return true;
            }
        }
        false
    }

    pub(crate) fn optional_chain_contains_reference(&mut self, f: FileId, source: NodeId, target: NodeId) -> bool {
        let mut s = self.skip_chain_expression(f, source);
        while self.is_optional_chain_node(f, s) {
            let Some(o) = self.chain_object(f, s) else { return false };
            s = o;
            if self.is_matching_reference(f, s, target) {
                return true;
            }
        }
        false
    }

    /// The outermost access a `ChainExpression` wraps, which is the node
    /// `tsc`'s tree has in its place.
    pub(crate) fn skip_chain_expression(&self, f: FileId, id: NodeId) -> NodeId {
        match self.nkind(f, id) {
            AstKind::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(x) => x.node_id(),
                ChainElement::TSNonNullExpression(x) => x.node_id(),
                ChainElement::ComputedMemberExpression(x) => x.node_id(),
                ChainElement::StaticMemberExpression(x) => x.node_id(),
                ChainElement::PrivateFieldExpression(x) => x.node_id(),
            },
            _ => id,
        }
    }

    /// `getReferenceCandidate`.
    fn reference_candidate(&self, f: FileId, id: NodeId) -> NodeId {
        match self.nkind(f, id) {
            AstKind::ParenthesizedExpression(p) => self.reference_candidate(f, expr_id(&p.expression)),
            AstKind::ChainExpression(_) => self.reference_candidate(f, self.skip_chain_expression(f, id)),
            AstKind::AssignmentExpression(a)
                if matches!(
                    a.operator,
                    AssignmentOperator::Assign | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalNullish
                ) =>
            {
                self.reference_candidate(f, a.left.node_id())
            }
            AstKind::SequenceExpression(s) => match s.expressions.last() {
                Some(l) => self.reference_candidate(f, expr_id(l)),
                None => id,
            },
            _ => id,
        }
    }

    /// The expression `getReferenceCandidate` names, where it is one.
    fn reference_candidate_expr(&self, e: &'a Expression<'a>) -> &'a Expression<'a> {
        match e {
            Expression::ParenthesizedExpression(p) => self.reference_candidate_expr(&p.expression),
            Expression::SequenceExpression(s) => match s.expressions.last() {
                Some(l) => self.reference_candidate_expr(l),
                None => e,
            },
            _ => e,
        }
    }

    fn reference_root(&self, f: FileId, node: NodeId) -> NodeId {
        let p = self.nparent(f, node);
        match self.nkind(f, p) {
            AstKind::ParenthesizedExpression(_) => self.reference_root(f, p),
            AstKind::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign && a.left.node_id() == node => self.reference_root(f, p),
            AstKind::SequenceExpression(s) if s.expressions.last().is_some_and(|l| expr_id(l) == node) => self.reference_root(f, p),
            _ => node,
        }
    }

    fn has_matching_argument(&mut self, f: FileId, call: &'a CallExpression<'a>, reference: NodeId) -> bool {
        for a in &call.arguments {
            let Some(e) = a.as_expression() else { continue };
            let id = expr_id(e);
            if self.is_or_contains_matching_reference(f, reference, id) || self.optional_chain_contains_reference(f, id, reference) {
                return true;
            }
        }
        if let Expression::StaticMemberExpression(m) = &call.callee {
            return self.is_or_contains_matching_reference(f, reference, expr_id(&m.object));
        }
        false
    }

    fn is_or_contains_matching_reference(&mut self, f: FileId, source: NodeId, target: NodeId) -> bool {
        self.is_matching_reference(f, source, target) || self.contains_matching_reference(f, source, target)
    }

    /// `getDiscriminantPropertyAccess`.
    fn get_discriminant_property_access(&mut self, st: &FlowState, expr: NodeId, computed: TypeId) -> Option<NodeId> {
        let union = |c: &Self, t: TypeId| c.flags(t).intersects(TypeFlags::UNION);
        if !union(self, st.declared) && !union(self, computed) {
            return None;
        }
        let access = self.candidate_discriminant_property_access(st, expr)?;
        let name = self.accessed_property_name(st.f, access)?;
        let t = if union(self, st.declared) && self.is_type_subset_of(computed, st.declared) { st.declared } else { computed };
        if self.is_discriminant_property(t, &name) { Some(access) } else { None }
    }

    fn candidate_discriminant_property_access(&mut self, st: &FlowState, expr: NodeId) -> Option<NodeId> {
        let f = st.f;
        // A binding pattern standing for its variables
        // (`getNarrowedTypeOfSymbol`): a sibling variable it declares, with
        // no default and not a rest, is a candidate.
        if matches!(self.nkind(f, st.reference), AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_)) {
            let AstKind::IdentifierReference(r) = self.nkind(f, expr) else { return None };
            let sym = self.resolve_reference(f, r)?;
            let element = match self.nkind(f, st.reference) {
                AstKind::ObjectPattern(o) => o.properties.iter().find_map(|p| match &p.value {
                    BindingPattern::BindingIdentifier(b) if self.binding_symbol(f, b) == Some(sym) => Some(p.node_id()),
                    _ => None,
                }),
                AstKind::ArrayPattern(a) => a.elements.iter().flatten().find_map(|e| match e {
                    BindingPattern::BindingIdentifier(b) if self.binding_symbol(f, b) == Some(sym) => Some(b.node_id()),
                    _ => None,
                }),
                _ => None,
            };
            return element;
        }
        if self.is_access_expression(f, expr) {
            let object = self.access_object(f, expr)?;
            if self.is_matching_reference(f, st.reference, object) {
                return Some(expr);
            }
            return None;
        }
        if let AstKind::IdentifierReference(r) = self.nkind(f, expr) {
            let sym = self.resolve_reference(f, r)?;
            if !self.is_constant_variable(sym) {
                return None;
            }
            let d = self.symbols.get(sym).value_declaration?;
            if d.file != f {
                return None;
            }
            if let AstKind::VariableDeclarator(v) = self.kind(d) {
                if v.type_annotation.is_none()
                    && let BindingPattern::BindingIdentifier(_) = &v.id
                    && let Some(init) = &v.init
                {
                    let init = self.skip_parens(f, expr_id(init));
                    if let Some(object) = self.access_object(f, init)
                        && self.is_matching_reference(f, st.reference, object)
                    {
                        return Some(init);
                    }
                }
                // `const { kind: x } = obj` makes `x` an alias for `obj.kind`.
                if let BindingPattern::ObjectPattern(o) = &v.id
                    && v.type_annotation.is_none()
                    && let Some(init) = &v.init
                {
                    let init = self.skip_parens(f, expr_id(init));
                    let is_reference = matches!(self.nkind(f, init), AstKind::IdentifierReference(_)) || self.is_access_expression(f, init);
                    if is_reference && self.is_matching_reference(f, st.reference, init) {
                        for p in &o.properties {
                            if let BindingPattern::BindingIdentifier(b) = &p.value
                                && self.binding_symbol(f, b) == Some(sym)
                            {
                                return Some(p.node_id());
                            }
                        }
                    }
                }
            }
        }
        None
    }

    // ------------------------------------------------- initial and assigned

    /// `getInitialType` of a name a declaration binds: its initializer, or
    /// what destructuring the initializer gives it.
    fn get_initial_type(&mut self, f: FileId, node: NodeId) -> TypeId {
        let p = self.sem(f).nodes().parent_id(node);
        match self.nkind(f, p) {
            AstKind::VariableDeclarator(v) => {
                if let Some(init) = &v.init {
                    return self.get_type_of_initializer(f, init);
                }
                let declaration = self.sem(f).nodes().parent_id(p);
                let stmt = self.sem(f).nodes().parent_id(declaration);
                match self.nkind(f, stmt) {
                    AstKind::ForInStatement(_) => self.string,
                    AstKind::ForOfStatement(s) => self.check_right_hand_side_of_for_of(f, s),
                    _ => self.error,
                }
            }
            AstKind::AssignmentPattern(a) => {
                let t = self.get_initial_type(f, p);
                self.get_type_with_default(f, t, &a.right)
            }
            AstKind::BindingProperty(bp) => {
                let pattern = self.sem(f).nodes().parent_id(p);
                let parent_type = self.get_initial_type(f, pattern);
                match crate::binder::property_key_name(&bp.key) {
                    Some(name) => self.type_of_destructured_property(parent_type, &name),
                    None => self.error,
                }
            }
            AstKind::ArrayPattern(a) => {
                let parent_type = self.get_initial_type(f, p);
                let index = a.elements.iter().position(|e| e.as_ref().is_some_and(|e| binding_pattern_id(e) == node)).unwrap_or(0);
                self.type_of_destructured_array_element(parent_type, index)
            }
            AstKind::BindingRestElement(_) => {
                let pattern = self.sem(f).nodes().parent_id(p);
                let parent_type = self.get_initial_type(f, pattern);
                match self.nkind(f, pattern) {
                    AstKind::ArrayPattern(_) => self.type_of_destructured_spread_expression(parent_type),
                    _ => parent_type,
                }
            }
            _ => self.error,
        }
    }

    fn get_type_of_initializer(&mut self, f: FileId, init: &'a Expression<'a>) -> TypeId {
        if let Some(t) = self.node_types.get(&Self::decl(f, init.node_id())) {
            return *t;
        }
        self.get_type_of_expression(f, init)
    }

    /// `getAssignedType` of an assignment target.
    fn get_assigned_type(&mut self, f: FileId, node: NodeId) -> TypeId {
        let p = self.sem(f).nodes().parent_id(node);
        match self.nkind(f, p) {
            AstKind::ForInStatement(_) => self.string,
            AstKind::ForOfStatement(s) => self.check_right_hand_side_of_for_of(f, s),
            AstKind::AssignmentExpression(a) if a.left.node_id() == node => self.get_type_of_expression(f, &a.right),
            AstKind::UnaryExpression(u) if u.operator == UnaryOperator::Delete => self.undefined,
            AstKind::ArrayAssignmentTarget(a) => {
                let parent_type = self.get_assigned_type(f, p);
                let index = a.elements.iter().position(|e| e.as_ref().is_some_and(|e| e.node_id() == node)).unwrap_or(0);
                self.type_of_destructured_array_element(parent_type, index)
            }
            AstKind::AssignmentTargetWithDefault(d) => {
                let t = self.get_assigned_type(f, p);
                self.get_type_with_default(f, t, &d.init)
            }
            AstKind::AssignmentTargetRest(_) => {
                let pattern = self.sem(f).nodes().parent_id(p);
                let parent_type = self.get_assigned_type(f, pattern);
                match self.nkind(f, pattern) {
                    AstKind::ArrayAssignmentTarget(_) => self.type_of_destructured_spread_expression(parent_type),
                    _ => parent_type,
                }
            }
            AstKind::AssignmentTargetPropertyIdentifier(i) => {
                let pattern = self.sem(f).nodes().parent_id(p);
                let parent_type = self.get_assigned_type(f, pattern);
                let t = self.type_of_destructured_property(parent_type, i.binding.name.as_str());
                match &i.init {
                    Some(d) => self.get_type_with_default(f, t, d),
                    None => t,
                }
            }
            AstKind::AssignmentTargetPropertyProperty(pp) => {
                let pattern = self.sem(f).nodes().parent_id(p);
                let parent_type = self.get_assigned_type(f, pattern);
                match crate::binder::property_key_name(&pp.name) {
                    Some(name) => self.type_of_destructured_property(parent_type, &name),
                    None => self.error,
                }
            }
            _ => self.error,
        }
    }

    /// `checkRightHandSideOfForOf`.
    pub(crate) fn check_right_hand_side_of_for_of(&mut self, f: FileId, s: &'a ForOfStatement<'a>) -> TypeId {
        let t = self.check_expression_cached(f, &s.right);
        let t = self.check_non_null_type(t);
        let usage = if s.r#await { crate::iteration::usage::FOR_AWAIT_OF } else { crate::iteration::usage::FOR_OF };
        self.check_iterated_type_or_element_type(usage, t)
    }

    pub(crate) fn type_of_destructured_property(&mut self, t: TypeId, name: &str) -> TypeId {
        if let Some(p) = self.get_type_of_property_of_type(t, name) {
            return p;
        }
        if let Some(v) = self.applicable_index_info(t, name) {
            return if self.options.no_unchecked_indexed_access { self.get_union_type(&[v, self.undefined]) } else { v };
        }
        self.error
    }

    pub(crate) fn type_of_destructured_array_element(&mut self, t: TypeId, index: usize) -> TypeId {
        if self.every_type(t, |c, x| c.is_tuple_type(x))
            && let Some(e) = self.tuple_element_type(t, index)
        {
            return e;
        }
        let e = self.check_iterated_type_or_element_type(crate::iteration::usage::DESTRUCTURING, t);
        self.include_undefined_in_index_signature(e)
    }

    fn tuple_element_type(&mut self, t: TypeId, index: usize) -> Option<TypeId> {
        if self.flags(t).intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            let mut out = Vec::new();
            for m in members {
                out.push(self.tuple_element_type(m, index)?);
            }
            return Some(self.get_union_type(&out));
        }
        let name = index.to_string();
        self.get_type_of_property_of_type(t, &name).or_else(|| {
            let args = self.type_arguments(t);
            let TypeData::Object(ObjectKind::Reference { target, .. }) = &self.ty(t).data else { return None };
            let TypeData::Object(ObjectKind::TupleTarget { element_flags, .. }) = &self.ty(*target).data else { return None };
            let rest = element_flags.iter().position(|e| e.intersects(ElementFlags::VARIABLE))?;
            if index >= rest { args.get(rest).copied() } else { None }
        })
    }

    pub(crate) fn type_of_destructured_spread_expression(&mut self, t: TypeId) -> TypeId {
        let e = self.check_iterated_type_or_element_type(crate::iteration::usage::DESTRUCTURING, t);
        self.create_array_type(e, false)
    }

    fn get_type_with_default(&mut self, f: FileId, t: TypeId, default: &'a Expression<'a>) -> TypeId {
        let non_undefined = self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED);
        let d = self.get_type_of_expression(f, default);
        self.get_union_type(&[non_undefined, d])
    }

    /// `getAssignmentReducedType`: the declared type's members some member
    /// of the assigned type is assignable to.
    fn get_assignment_reduced_type(&mut self, declared: TypeId, assigned: TypeId) -> TypeId {
        if declared == assigned {
            return declared;
        }
        if self.flags(assigned).intersects(TypeFlags::NEVER) {
            return assigned;
        }
        if let Some(t) = self.flow.assignment_reduced.get(&(declared, assigned)) {
            return *t;
        }
        let filtered = self.filter_type(declared, |c, t| c.type_maybe_assignable_to(assigned, t));
        let reduced = if self.flags(assigned).intersects(TypeFlags::BOOLEAN_LITERAL) && self.is_fresh_literal(assigned) {
            self.map_type(filtered, |c, t| c.get_fresh_literal(t))
        } else {
            filtered
        };
        let result = if self.is_type_assignable_to(assigned, reduced) { reduced } else { declared };
        self.flow.assignment_reduced.insert((declared, assigned), result);
        result
    }

    fn type_maybe_assignable_to(&mut self, source: TypeId, target: TypeId) -> bool {
        if !self.flags(source).intersects(TypeFlags::UNION) {
            return self.is_type_assignable_to(source, target);
        }
        let members = self.ty(source).types().to_vec();
        if members.contains(&target) {
            return true;
        }
        members.into_iter().any(|m| self.is_type_assignable_to(m, target))
    }

    /// `getNarrowableTypeForReference`: a generic type constrained to a
    /// union reads as its constraint where it is about to be dereferenced
    /// or where what it is assigned to is not generic, so the flow can
    /// narrow the constraint.
    pub(crate) fn get_narrowable_type_for_reference(&mut self, t: TypeId, f: FileId, reference: NodeId, mode: crate::expr::CheckMode) -> TypeId {
        let t = match self.ty(t).data {
            TypeData::Substitution { base, constraint } if self.flags(constraint).intersects(TypeFlags::UNKNOWN) => base,
            _ => t,
        };
        let substitute = !mode.has(crate::expr::CheckMode::INFERENTIAL)
            && self.some_type(t, |c, x| c.is_generic_type_with_union_constraint(x))
            && (self.is_constraint_position(t, f, reference) || self.has_contextual_type_with_no_generic_types(f, reference));
        if substitute {
            return self.map_type(t, |c, x| c.base_constraint_or_type(x));
        }
        t
    }

    pub(crate) fn is_generic_type_with_union_constraint(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().any(|m| self.is_generic_type_with_union_constraint(m));
        }
        self.flags(t).intersects(TypeFlags::INSTANTIABLE) && {
            let c = self.base_constraint_or_type(t);
            self.flags(c).intersects(TypeFlags::NULLABLE | TypeFlags::UNION)
        }
    }

    fn is_generic_type_without_nullable_constraint(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().any(|m| self.is_generic_type_without_nullable_constraint(m));
        }
        self.flags(t).intersects(TypeFlags::INSTANTIABLE) && {
            let c = self.base_constraint_or_type(t);
            !self.maybe_type_of_kind(c, TypeFlags::NULLABLE)
        }
    }

    /// `isConstraintPosition`. `obj[x]` with both generic is left `T[K]`.
    fn is_constraint_position(&mut self, t: TypeId, f: FileId, node: NodeId) -> bool {
        let p = self.nparent(f, node);
        match self.nkind(f, p) {
            AstKind::StaticMemberExpression(m) => expr_id(&m.object) == node,
            AstKind::PrivateFieldExpression(m) => expr_id(&m.object) == node,
            AstKind::CallExpression(c) => expr_id(&c.callee) == node,
            AstKind::NewExpression(n) => expr_id(&n.callee) == node,
            AstKind::ComputedMemberExpression(m) if expr_id(&m.object) == node => {
                let both_generic = self.some_type(t, |c, x| c.is_generic_type_without_nullable_constraint(x)) && {
                    let i = self.get_type_of_expression(f, &m.expression);
                    self.is_generic_index_type(i)
                };
                !both_generic
            }
            _ => false,
        }
    }

    /// `hasContextualTypeWithNoGenericTypes`.
    fn has_contextual_type_with_no_generic_types(&mut self, f: FileId, node: NodeId) -> bool {
        if !matches!(
            self.nkind(f, node),
            AstKind::IdentifierReference(_) | AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_)
        ) {
            return false;
        }
        match self.get_contextual_type_ex(f, node, crate::contextual::ContextFlags::NONE) {
            Some(c) => !self.is_generic_type(c),
            None => false,
        }
    }

    // ------------------------------------------------- the expression type

    /// `getTypeOfExpression`: an expression's type computed afresh, kept
    /// only where control flow analysis went into it.
    pub(crate) fn get_type_of_expression(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        if let Some(t) = self.get_quick_type_of_expression(f, e) {
            return t;
        }
        let key = Self::decl(f, e.node_id());
        if let Some(t) = self.flow.type_cache.as_ref().and_then(|c| c.get(&key)) {
            return *t;
        }
        let start = self.flow.invocation_count;
        let t = self.check_expression(f, e);
        if self.flow.invocation_count != start {
            self.flow.type_cache.get_or_insert_with(FxHashMap::default).insert(key, t);
        }
        t
    }

    /// `getQuickTypeOfExpression`: a type that needs no flow analysis and
    /// no look at the arguments.
    pub(crate) fn get_quick_type_of_expression(&mut self, f: FileId, e: &'a Expression<'a>) -> Option<TypeId> {
        let expr = e.without_parentheses();
        match expr {
            Expression::AwaitExpression(a) => {
                let t = self.get_quick_type_of_expression(f, &a.argument)?;
                Some(self.get_awaited_type(t))
            }
            Expression::CallExpression(c)
                if !matches!(c.callee, Expression::Super(_)) && !self.is_symbol_or_symbol_for_call(f, c) && !c.optional && !self.is_optional_chain_node(f, c.node_id()) =>
            {
                let callee = self.check_non_null_expression(f, &c.callee);
                self.return_type_of_single_non_generic_signature(callee, false)
            }
            Expression::NewExpression(n) => {
                let callee = self.check_non_null_expression(f, &n.callee);
                self.return_type_of_single_non_generic_signature(callee, true)
            }
            Expression::TSAsExpression(a) if !is_const_type_reference(&a.type_annotation) => Some(self.get_type_from_type_node(f, &a.type_annotation)),
            Expression::TSTypeAssertion(a) if !is_const_type_reference(&a.type_annotation) => Some(self.get_type_from_type_node(f, &a.type_annotation)),
            _ if matches!(
                e,
                Expression::StringLiteral(_)
                    | Expression::NumericLiteral(_)
                    | Expression::BigIntLiteral(_)
                    | Expression::BooleanLiteral(_)
                    | Expression::NullLiteral(_)
                    | Expression::RegExpLiteral(_)
                    | Expression::TemplateLiteral(_)
            ) && !matches!(e, Expression::TemplateLiteral(t) if !t.expressions.is_empty()) =>
            {
                Some(self.check_expression(f, e))
            }
            _ => None,
        }
    }

    /// `isSymbolOrSymbolForCall`: `Symbol()` and `Symbol.for()`.
    pub(crate) fn is_symbol_or_symbol_for_call(&mut self, f: FileId, c: &'a CallExpression<'a>) -> bool {
        let callee = c.callee.without_parentheses();
        let left = match callee {
            Expression::Identifier(id) if id.name == "Symbol" => callee,
            Expression::StaticMemberExpression(m) if m.property.name == "for" => m.object.without_parentheses(),
            _ => return false,
        };
        let Expression::Identifier(id) = left else { return false };
        if id.name != "Symbol" {
            return false;
        }
        self.resolve_reference(f, id).is_some_and(|s| self.global_symbol("Symbol") == Some(s))
    }

    /// `getReturnTypeOfSingleNonGenericSignature`.
    fn return_type_of_single_non_generic_signature(&mut self, t: TypeId, construct: bool) -> Option<TypeId> {
        if !self.flags(t).intersects(TypeFlags::OBJECT) {
            return None;
        }
        let r = self.resolve_structured_type_members(t);
        let s = match (construct, r.call_signatures.as_slice(), r.construct_signatures.as_slice()) {
            (false, [s], []) | (true, [], [s]) => *s,
            _ => return None,
        };
        if !self.signature(s).type_parameters.is_empty() {
            return None;
        }
        Some(self.return_type_of_signature(s))
    }

    /// `checkNonNullExpression`.
    pub(crate) fn check_non_null_expression(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        let t = self.check_expression(f, e);
        self.check_non_null_type(t)
    }

    /// `checkNonNullType`, without the report.
    pub(crate) fn check_non_null_type(&mut self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::UNKNOWN) {
            return self.error;
        }
        if self.get_type_facts(t, TypeFacts::IS_UNDEFINED_OR_NULL).intersects(TypeFacts::IS_UNDEFINED_OR_NULL) {
            let n = self.get_non_nullable_type(t);
            if self.flags(n).intersects(TypeFlags::NULLABLE | TypeFlags::NEVER) {
                return self.error;
            }
            return n;
        }
        t
    }

    // --------------------------------------------------- assignment kinds

    /// `getAssignmentTargetKind`.
    pub(crate) fn assignment_target_kind(&self, f: FileId, node: NodeId) -> AssignmentKind {
        let mut child = node;
        let nodes = self.sem(f).nodes();
        loop {
            let p = nodes.parent_id(child);
            match nodes.kind(p) {
                AstKind::AssignmentExpression(a) => {
                    if a.left.node_id() != child {
                        return AssignmentKind::None;
                    }
                    return if a.operator == AssignmentOperator::Assign || a.operator.is_logical() {
                        AssignmentKind::Definite
                    } else {
                        AssignmentKind::Compound
                    };
                }
                AstKind::UpdateExpression(_) => return AssignmentKind::Compound,
                AstKind::ForInStatement(s) => {
                    return if s.left.node_id() == child { AssignmentKind::Definite } else { AssignmentKind::None };
                }
                AstKind::ForOfStatement(s) => {
                    return if s.left.node_id() == child { AssignmentKind::Definite } else { AssignmentKind::None };
                }
                AstKind::ParenthesizedExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSSatisfiesExpression(_)
                | AstKind::TSTypeAssertion(_)
                    if matches!(nodes.kind(nodes.parent_id(p)), AstKind::AssignmentExpression(_) | AstKind::UpdateExpression(_)) =>
                {
                    child = p;
                }
                AstKind::ArrayAssignmentTarget(_)
                | AstKind::ObjectAssignmentTarget(_)
                | AstKind::AssignmentTargetWithDefault(_)
                | AstKind::AssignmentTargetRest(_)
                | AstKind::AssignmentTargetPropertyIdentifier(_)
                | AstKind::AssignmentTargetPropertyProperty(_) => {
                    if let AstKind::AssignmentTargetWithDefault(d) = nodes.kind(p)
                        && d.binding.node_id() != child
                    {
                        return AssignmentKind::None;
                    }
                    if let AstKind::AssignmentTargetPropertyIdentifier(i) = nodes.kind(p)
                        && i.binding.node_id() != child
                    {
                        return AssignmentKind::None;
                    }
                    child = p;
                    if let AstKind::AssignmentExpression(_) | AstKind::ForInStatement(_) | AstKind::ForOfStatement(_) = nodes.kind(nodes.parent_id(p)) {
                        return AssignmentKind::Definite;
                    }
                }
                _ => return AssignmentKind::None,
            }
        }
    }

    /// `isInCompoundLikeAssignment`: `x = x << 1` and the like.
    fn is_in_compound_like_assignment(&self, f: FileId, node: NodeId) -> bool {
        let p = self.nparent(f, node);
        let AstKind::AssignmentExpression(a) = self.nkind(f, p) else { return false };
        if a.operator != AssignmentOperator::Assign || a.left.node_id() != node {
            return false;
        }
        let mut right = &a.right;
        while let Expression::ParenthesizedExpression(x) = right {
            right = &x.expression;
        }
        matches!(right, Expression::BinaryExpression(b) if is_shift_operator_or_higher(b.operator))
    }

    // --------------------------------------------------------- variables

    pub(crate) fn is_constant_variable(&self, sym: SymbolId) -> bool {
        let s = self.symbols.get(sym);
        if !s.flags.intersects(SymbolFlags::VARIABLE) {
            return false;
        }
        let Some(d) = s.value_declaration else { return false };
        let nodes = self.sem(d.file).nodes();
        match nodes.kind(d.node) {
            AstKind::VariableDeclarator(_) => {
                matches!(nodes.parent_kind(d.node), AstKind::VariableDeclaration(v) if matches!(v.kind, VariableDeclarationKind::Const | VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing))
            }
            _ => false,
        }
    }

    pub(crate) fn is_parameter_or_mutable_local_variable(&self, sym: SymbolId) -> bool {
        let Some(d) = self.symbols.get(sym).value_declaration else { return false };
        match self.kind(d) {
            AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_) | AstKind::CatchParameter(_) => true,
            AstKind::VariableDeclarator(_) => self.is_mutable_local_variable_declaration(d),
            _ => false,
        }
    }

    /// `isMutableLocalVariableDeclaration`: a `let` neither exported nor at
    /// the top of a script.
    pub(crate) fn is_mutable_local_variable_declaration(&self, d: Decl) -> bool {
        let nodes = self.sem(d.file).nodes();
        let declaration = nodes.parent_id(d.node);
        let AstKind::VariableDeclaration(v) = nodes.kind(declaration) else { return false };
        if v.kind != VariableDeclarationKind::Let {
            return false;
        }
        let stmt = nodes.parent_id(declaration);
        if matches!(nodes.kind(stmt), AstKind::ExportDeclaration(_)) {
            return false;
        }
        let at_top = matches!(nodes.kind(stmt), AstKind::Program(_));
        !(at_top && !self.files[d.file as usize].is_module())
    }

    /// `getControlFlowContainer`.
    pub(crate) fn control_flow_container(&self, f: FileId, node: NodeId) -> Option<NodeId> {
        let nodes = self.sem(f).nodes();
        for a in nodes.ancestor_ids(node) {
            match nodes.kind(a) {
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) if !self.is_iife(f, a) => return Some(a),
                AstKind::TSCallSignatureDeclaration(_)
                | AstKind::TSConstructSignatureDeclaration(_)
                | AstKind::TSMethodSignature(_)
                | AstKind::TSFunctionType(_)
                | AstKind::TSConstructorType(_) => return Some(a),
                AstKind::TSModuleBlock(_) | AstKind::Program(_) | AstKind::PropertyDefinition(_) => return Some(a),
                _ => {}
            }
        }
        None
    }

    fn is_iife(&self, f: FileId, func: NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let mut child = func;
        let mut p = nodes.parent_id(func);
        while let AstKind::ParenthesizedExpression(_) = nodes.kind(p) {
            child = p;
            p = nodes.parent_id(p);
        }
        matches!(nodes.kind(p), AstKind::CallExpression(c) if c.callee.node_id() == child)
    }

    pub(crate) fn is_function_expression_or_arrow_or_literal_method(&self, f: FileId, node: NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        match nodes.kind(node) {
            AstKind::ArrowFunctionExpression(_) => true,
            AstKind::Function(func) => {
                if func.is_declaration() {
                    return false;
                }
                match nodes.parent_kind(node) {
                    AstKind::MethodDefinition(_) => {
                        let body = nodes.parent_id(nodes.parent_id(node));
                        let class = nodes.parent_id(body);
                        matches!(nodes.kind(class), AstKind::Class(c) if c.r#type == ClassType::ClassExpression)
                    }
                    _ => true,
                }
            }
            _ => false,
        }
    }

    // ------------------------------------------------- assignment marking

    pub(crate) fn is_symbol_assigned(&mut self, sym: SymbolId) -> bool {
        self.ensure_assignments_marked(sym);
        self.flow.assignments.get(&sym).is_some_and(|(pos, _)| *pos != 0)
    }

    pub(crate) fn is_symbol_assigned_definitely(&mut self, sym: SymbolId) -> bool {
        self.ensure_assignments_marked(sym);
        self.flow.assignments.get(&sym).is_some_and(|(_, d)| *d)
    }

    /// `isPastLastAssignment`.
    pub(crate) fn is_past_last_assignment(&mut self, sym: SymbolId, f: FileId, location: NodeId) -> bool {
        self.ensure_assignments_marked(sym);
        let last = self.flow.assignments.get(&sym).map_or(0, |(p, _)| *p);
        last == 0 || last < self.sem(f).nodes().kind(location).span().start
    }

    fn ensure_assignments_marked(&mut self, sym: SymbolId) {
        let Some(d) = self.symbols.get(sym).value_declaration else { return };
        if !self.flow.assignments_marked.insert(d.file) {
            return;
        }
        self.mark_file_assignments(d.file);
    }

    fn function_or_source_file(&self, f: FileId, node: NodeId) -> Option<NodeId> {
        let nodes = self.sem(f).nodes();
        std::iter::once(node).chain(nodes.ancestor_ids(node)).find(|a| matches!(nodes.kind(*a), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) | AstKind::Program(_)))
    }

    /// `markNodeAssignments` across an entire file in a single O(N) pass:
    /// every identifier in `f` that is assigned records its last assignment's
    /// position on its symbol.
    fn mark_file_assignments(&mut self, f: FileId) {
        let mut updates: Vec<(SymbolId, u32, bool)> = Vec::new();
        {
            let nodes = self.sem(f).nodes();
            for n in nodes.iter() {
                if !matches!(n.kind(), AstKind::IdentifierReference(_)) {
                    continue;
                }
                let id = n.id();
                let kind = self.assignment_target_kind(f, id);
                if kind == AssignmentKind::None {
                    continue;
                }
                let Some(sym) = self.node_symbol(f, id) else { continue };
                if !self.is_parameter_or_mutable_local_variable(sym) {
                    continue;
                }
                let referencing = self.function_or_source_file(f, id);
                let decl = self.symbols.get(sym).value_declaration;
                let declaring = decl.and_then(|d| if d.file == f { self.function_or_source_file(f, d.node) } else { None });
                let pos = if referencing.is_some() && referencing == declaring {
                    let decl_start = decl.map_or(0, |d| self.node_start(d));
                    self.extend_assignment_position(f, id, decl_start)
                } else {
                    u32::MAX
                };
                updates.push((sym, pos, kind == AssignmentKind::Definite));
            }
        }
        for (sym, pos, is_definite) in updates {
            let entry = self.flow.assignments.entry(sym).or_insert((0, false));
            entry.0 = entry.0.max(pos);
            entry.1 |= is_definite;
        }
    }

    fn extend_assignment_position(&self, f: FileId, node: NodeId, declaration_start: u32) -> u32 {
        let nodes = self.sem(f).nodes();
        let mut pos = nodes.kind(node).span().start;
        let mut n = node;
        loop {
            let span = nodes.kind(n).span();
            if span.start <= declaration_start {
                break;
            }
            match nodes.kind(n) {
                AstKind::VariableDeclaration(_)
                | AstKind::ExpressionStatement(_)
                | AstKind::IfStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::WithStatement(_)
                | AstKind::SwitchStatement(_)
                | AstKind::TryStatement(_)
                | AstKind::Class(_) => pos = span.end,
                _ => {}
            }
            let p = nodes.parent_id(n);
            if p == n {
                break;
            }
            n = p;
        }
        pos
    }

    // ------------------------------------------------------- reachability

    /// `isReachableFlowNode`.
    pub(crate) fn is_reachable_flow_node(&mut self, f: FileId, g: &Rc<FlowGraph>, flow: FlowId) -> bool {
        let mut reduce = Vec::new();
        let r = self.is_reachable_flow_node_worker(f, g, flow, false, &mut reduce);
        self.flow.last_reachable = Some(((f, flow), r));
        r
    }

    fn is_reachable_flow_node_worker(&mut self, f: FileId, g: &Rc<FlowGraph>, flow: FlowId, no_cache: bool, reduce: &mut Vec<(FlowId, Vec<FlowId>)>) -> bool {
        let mut flow = flow;
        let mut no_cache = no_cache;
        loop {
            if let Some((k, r)) = self.flow.last_reachable
                && k == (f, flow)
            {
                return r;
            }
            let n = g.node(flow);
            let flags = n.flags;
            if flags.intersects(FlowFlags::SHARED) {
                if !no_cache && reduce.is_empty() {
                    if let Some(r) = self.flow.reachable.get(&(f, flow)) {
                        return *r;
                    }
                    let r = self.is_reachable_flow_node_worker(f, g, flow, true, reduce);
                    self.flow.reachable.insert((f, flow), r);
                    return r;
                }
                no_cache = false;
            }
            if flags.intersects(FlowFlags::ASSIGNMENT | FlowFlags::CONDITION | FlowFlags::ARRAY_MUTATION) {
                flow = n.antecedent.expect("antecedent");
            } else if flags.intersects(FlowFlags::CALL) {
                if let Some(node) = n.node
                    && let AstKind::CallExpression(call) = self.nkind(f, node)
                    && let Some(sig) = self.get_effects_signature(f, call)
                {
                    if let Some(p) = self.get_type_predicate_of_signature(sig)
                        && p.kind == PredicateKind::AssertsIdentifier
                        && p.ty.is_none()
                        && let Some(i) = p.parameter_index
                        && let Some(arg) = call.arguments.get(i).and_then(|a| a.as_expression())
                        && is_false_expression(arg)
                    {
                        return false;
                    }
                    let r = self.return_type_of_signature(sig);
                    if self.flags(r).intersects(TypeFlags::NEVER) {
                        return false;
                    }
                }
                flow = g.node(flow).antecedent.expect("antecedent");
            } else if flags.intersects(FlowFlags::BRANCH_LABEL) {
                let antecedents = branch_label_antecedents(g, flow, reduce);
                for a in antecedents {
                    if self.is_reachable_flow_node_worker(f, g, a, false, reduce) {
                        return true;
                    }
                }
                return false;
            } else if flags.intersects(FlowFlags::LOOP_LABEL) {
                match n.antecedents.first() {
                    Some(a) => flow = *a,
                    None => return false,
                }
            } else if flags.intersects(FlowFlags::SWITCH_CLAUSE) {
                if let FlowData::Switch { statement, start, end } = n.data
                    && start == end
                    && let AstKind::SwitchStatement(s) = self.nkind(f, statement)
                    && self.is_exhaustive_switch_statement(f, s)
                {
                    return false;
                }
                flow = g.node(flow).antecedent.expect("antecedent");
            } else if flags.intersects(FlowFlags::REDUCE_LABEL) {
                self.flow.last_reachable = None;
                let FlowData::Reduce { target, antecedents } = n.data.clone() else { unreachable!("reduce data") };
                reduce.push((target, antecedents));
                let r = self.is_reachable_flow_node_worker(f, g, n.antecedent.expect("antecedent"), false, reduce);
                reduce.pop();
                return r;
            } else {
                return !flags.intersects(FlowFlags::UNREACHABLE);
            }
        }
    }

    // ---------------------------------------------- effects and predicates

    /// `getEffectsSignature`: the one signature a call that may assert or
    /// end the path resolves to.
    pub(crate) fn get_effects_signature(&mut self, f: FileId, call: &'a CallExpression<'a>) -> Option<SignatureId> {
        let key = Self::decl(f, call.node_id());
        if let Some(s) = self.effects_signatures.get(&key) {
            return *s;
        }
        self.effects_signatures.insert(key, None);
        let parent_is_statement = matches!(self.nkind(f, self.nparent(f, call.node_id())), AstKind::ExpressionStatement(_));
        let func_type = if parent_is_statement {
            self.get_type_of_dotted_name(f, &call.callee)
        } else if !matches!(call.callee, Expression::Super(_)) {
            let t = self.check_expression_cached(f, &call.callee);
            Some(self.get_non_nullable_type(t))
        } else {
            None
        };
        let apparent = match func_type {
            Some(t) => self.apparent_type(t),
            None => self.unknown,
        };
        let sigs = if self.flags(apparent).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::UNION) {
            self.resolve_structured_type_members(apparent).call_signatures.clone()
        } else {
            Vec::new()
        };
        let mut sig = None;
        if sigs.len() == 1 && self.signature(sigs[0]).type_parameters.is_empty() {
            sig = Some(sigs[0]);
        } else if sigs.iter().any(|s| self.has_type_predicate_or_never_return_type(*s)) {
            sig = self.resolved_signatures.get(&key).copied().flatten().or_else(|| {
                self.check_expression_cached_call(f, call);
                self.resolved_signatures.get(&key).copied().flatten()
            });
        }
        let sig = sig.filter(|s| self.has_type_predicate_or_never_return_type(*s));
        self.effects_signatures.insert(key, sig);
        sig
    }

    /// `getEffectsSignature` for `instanceof`: the `[Symbol.hasInstance]`
    /// method of the right side, where it predicates or never returns.
    fn get_instanceof_effects_signature(&mut self, f: FileId, b: &'a BinaryExpression<'a>) -> Option<SignatureId> {
        let key = Self::decl(f, b.node_id());
        if let Some(s) = self.effects_signatures.get(&key) {
            return *s;
        }
        self.effects_signatures.insert(key, None);
        let right = self.get_type_of_expression(f, &b.right);
        let sigs = match self.has_instance_method_of_object_type(right) {
            Some(m) => self.get_signatures_of_type(m, false),
            None => Vec::new(),
        };
        let mut sig = None;
        if sigs.len() == 1 && self.signature(sigs[0]).type_parameters.is_empty() {
            sig = Some(sigs[0]);
        } else if sigs.iter().any(|s| self.has_type_predicate_or_never_return_type(*s)) {
            sig = Some(self.get_resolved_signature(f, b.node_id(), crate::expr::CheckMode::NORMAL));
        }
        let sig = sig.filter(|s| self.has_type_predicate_or_never_return_type(*s));
        self.effects_signatures.insert(key, sig);
        sig
    }

    fn check_expression_cached_call(&mut self, f: FileId, call: &'a CallExpression<'a>) {
        self.check_call_expression(f, call, crate::expr::CheckMode::NORMAL);
    }

    fn has_type_predicate_or_never_return_type(&mut self, s: SignatureId) -> bool {
        if self.get_type_predicate_of_signature(s).is_some() {
            return true;
        }
        match self.return_type_from_annotation(s) {
            Some(r) => self.flags(r).intersects(TypeFlags::NEVER),
            None => false,
        }
    }

    /// `getTypeOfDottedName`: the callee's type where it can be had with no
    /// flow analysis, which is what keeps an assertion from depending on
    /// itself.
    fn get_type_of_dotted_name(&mut self, f: FileId, e: &'a Expression<'a>) -> Option<TypeId> {
        match e {
            Expression::Identifier(r) => {
                let sym = self.resolve_reference(f, r)?;
                let sym = self.resolve_alias(sym);
                self.get_explicit_type_of_symbol(sym)
            }
            Expression::ThisExpression(t) => self.explicit_this_type(f, t.node_id()),
            Expression::StaticMemberExpression(m) => {
                let t = self.get_type_of_dotted_name(f, &m.object)?;
                let apparent = self.apparent_type(t);
                let p = self.get_property_of_type(apparent, m.property.name.as_str())?;
                self.get_explicit_type_of_symbol(p)
            }
            Expression::ParenthesizedExpression(p) => self.get_type_of_dotted_name(f, &p.expression),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => {
                    let t = self.get_type_of_dotted_name(f, &m.object)?;
                    let t = self.get_non_nullable_type(t);
                    let apparent = self.apparent_type(t);
                    let p = self.get_property_of_type(apparent, m.property.name.as_str())?;
                    self.get_explicit_type_of_symbol(p)
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn get_explicit_type_of_symbol(&mut self, sym: SymbolId) -> Option<TypeId> {
        let flags = self.symbols.get(sym).flags;
        if flags.intersects(SymbolFlags::FUNCTION | SymbolFlags::METHOD | SymbolFlags::CLASS | SymbolFlags::VALUE_MODULE) {
            return Some(self.get_type_of_symbol(sym));
        }
        if flags.intersects(SymbolFlags::VARIABLE | SymbolFlags::PROPERTY) {
            let d = self.symbols.get(sym).value_declaration?;
            let annotated = match self.kind(d) {
                AstKind::VariableDeclarator(v) => v.type_annotation.is_some(),
                AstKind::PropertyDefinition(p) => p.type_annotation.is_some(),
                AstKind::TSPropertySignature(p) => p.type_annotation.is_some(),
                AstKind::FormalParameter(p) => p.type_annotation.is_some(),
                _ => false,
            };
            if annotated {
                return Some(self.get_type_of_symbol(sym));
            }
        }
        None
    }

    /// `getTypePredicateOfSignature`.
    pub(crate) fn get_type_predicate_of_signature(&mut self, s: SignatureId) -> Option<TypePredicate> {
        if let Some(p) = self.flow.predicates.get(&s) {
            return p.clone();
        }
        self.flow.predicates.insert(s, None);
        let p = self.resolve_type_predicate_of_signature(s);
        self.flow.predicates.insert(s, p.clone());
        p
    }

    fn resolve_type_predicate_of_signature(&mut self, s: SignatureId) -> Option<TypePredicate> {
        let sig = self.signature(s).clone();
        if let (Some(target), Some(m)) = (sig.target, sig.mapper) {
            let p = self.get_type_predicate_of_signature(target)?;
            let ty = p.ty.map(|t| self.instantiate_type(t, Some(m)));
            return Some(TypePredicate { ty, ..p });
        }
        let d = sig.declaration?;
        let Some(ret) = self.return_type_node_of(d) else {
            // A function that says nothing of what it answers may still
            // answer a test of one of its parameters.
            let boolean = sig.resolved_return.is_none_or(|r| self.flags(r).intersects(TypeFlags::BOOLEAN));
            return if boolean && !sig.parameters.is_empty() { self.get_type_predicate_from_body(d) } else { None };
        };
        let TSType::TSTypePredicate(p) = ret else { return None };
        let ty = p.type_annotation.as_ref().map(|a| self.get_type_from_type_node(d.file, &a.type_annotation));
        let (kind, parameter_name, parameter_index) = match &p.parameter_name {
            TSTypePredicateName::This(_) => (if p.asserts { PredicateKind::AssertsThis } else { PredicateKind::This }, None, None),
            TSTypePredicateName::Identifier(id) => {
                let index = self.parameter_index_of(d, id.name.as_str());
                (if p.asserts { PredicateKind::AssertsIdentifier } else { PredicateKind::Identifier }, Some(id.name.to_string()), index)
            }
        };
        Some(TypePredicate { kind, parameter_name, parameter_index, ty })
    }

    /// `checkIfExpressionRefinesParameter`: what `expr` being true makes of
    /// the parameter declared at `param`, where that is narrower than its
    /// declared type and `expr` being false leaves nothing of it.
    pub(crate) fn check_if_expression_refines_parameter(&mut self, func: Decl, expr: NodeId, param: NodeId, declared: TypeId) -> Option<TypeId> {
        let true_type = self.flow_type_under_condition(func, expr, param, declared, declared, true);
        if true_type == declared {
            return None;
        }
        let false_type = self.flow_type_under_condition(func, expr, param, declared, true_type, false);
        let false_type = self.get_reduced_type(false_type);
        self.flags(false_type).intersects(TypeFlags::NEVER).then_some(true_type)
    }

    /// A reference's type where `expr`, the condition a function answers,
    /// is `assume_true`: the condition flow node `tsc` makes for it, over
    /// the flow the expression or its statement was bound at.
    fn flow_type_under_condition(&mut self, func: Decl, expr: NodeId, reference: NodeId, declared: TypeId, initial: TypeId, assume_true: bool) -> TypeId {
        if self.flow.disabled {
            return self.error;
        }
        let f = func.file;
        let g = self.flow_graph(f);
        // A `return`'s flow where the expression has none of its own; an
        // arrow's expression body starts afresh, the parameter at `initial`.
        let parent = self.nparent(f, expr);
        let antecedent = g.flow_of.get(&expr).copied().or_else(|| {
            matches!(self.nkind(f, parent), AstKind::ReturnStatement(_)).then(|| g.flow_of.get(&parent).copied()).flatten()
        });
        let mut st = FlowState {
            f,
            g,
            reference,
            declared,
            initial,
            container: Some(func.node),
            ref_key: None,
            depth: 0,
            shared_start: self.flow.shared.len(),
            shared_map: None,
            reduce_labels: Vec::new(),
        };
        let at = match antecedent {
            Some(a) => self.get_type_at_flow_node(&mut st, a).t,
            None => initial,
        };
        let t = if self.flags(at).intersects(TypeFlags::NEVER) {
            at
        } else {
            let at = self.finalize_evolving_array_type(at);
            self.narrow_type(&mut st, at, expr, assume_true)
        };
        self.flow.shared.truncate(st.shared_start);
        t
    }

    fn return_type_from_annotation(&mut self, s: SignatureId) -> Option<TypeId> {
        let sig = self.signature(s).clone();
        if let (Some(target), Some(m)) = (sig.target, sig.mapper) {
            let r = self.return_type_from_annotation(target)?;
            return Some(self.instantiate_type(r, Some(m)));
        }
        let d = sig.declaration?;
        let ret = self.return_type_node_of(d)?;
        Some(self.get_type_from_type_node(d.file, ret))
    }

    /// The return type annotation of a function-like declaration.
    fn return_type_node_of(&self, d: Decl) -> Option<&'a TSType<'a>> {
        match self.kind(d) {
            AstKind::Function(func) => func.return_type.as_ref().map(|r| &r.type_annotation),
            AstKind::ArrowFunctionExpression(a) => a.return_type.as_ref().map(|r| &r.type_annotation),
            AstKind::MethodDefinition(m) => m.value.return_type.as_ref().map(|r| &r.type_annotation),
            AstKind::TSMethodSignature(m) => m.return_type.as_ref().map(|r| &r.type_annotation),
            AstKind::TSCallSignatureDeclaration(c) => c.return_type.as_ref().map(|r| &r.type_annotation),
            AstKind::TSFunctionType(t) => Some(&t.return_type.type_annotation),
            AstKind::TSPropertySignature(p) => match p.type_annotation.as_ref().map(|a| &a.type_annotation) {
                Some(TSType::TSFunctionType(t)) => Some(&t.return_type.type_annotation),
                _ => None,
            },
            _ => None,
        }
    }

    fn parameter_index_of(&self, d: Decl, name: &str) -> Option<usize> {
        let params: &'a FormalParameters<'a> = match self.kind(d) {
            AstKind::Function(func) => &func.params,
            AstKind::ArrowFunctionExpression(a) => &a.params,
            AstKind::MethodDefinition(m) => &m.value.params,
            AstKind::TSMethodSignature(m) => &m.params,
            AstKind::TSCallSignatureDeclaration(c) => &c.params,
            AstKind::TSFunctionType(t) => &t.params,
            AstKind::TSPropertySignature(p) => match p.type_annotation.as_ref().map(|a| &a.type_annotation) {
                Some(TSType::TSFunctionType(t)) => &t.params,
                _ => return None,
            },
            _ => return None,
        };
        params.items.iter().position(|p| matches!(&p.pattern, BindingPattern::BindingIdentifier(b) if b.name == name))
    }

    // --------------------------------------------------- type predicates

    pub(crate) fn every_type(&mut self, t: TypeId, mut f: impl FnMut(&mut Self, TypeId) -> bool) -> bool {
        if self.flags(t).intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().all(|m| f(self, m));
        }
        f(self, t)
    }

    pub(crate) fn some_type(&mut self, t: TypeId, mut f: impl FnMut(&mut Self, TypeId) -> bool) -> bool {
        if self.flags(t).intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().any(|m| f(self, m));
        }
        f(self, t)
    }

    /// `isTypeSubsetOf`.
    pub(crate) fn is_type_subset_of(&self, source: TypeId, target: TypeId) -> bool {
        if source == target || self.flags(source).intersects(TypeFlags::NEVER) {
            return true;
        }
        if !self.flags(target).intersects(TypeFlags::UNION) {
            return false;
        }
        let targets = self.ty(target).types();
        if self.flags(source).intersects(TypeFlags::UNION) {
            let sources = self.ty(source).types();
            if sources.len() > targets.len() {
                return false;
            }
            if targets.len() <= 12 {
                return sources.iter().all(|t| targets.contains(t));
            }
            if sources.len().saturating_mul(8) < targets.len() {
                return sources.iter().all(|&s| self.sorted_types_contains(targets, s));
            }
            // Both unions are sorted by `compare_types`: O(N + M) two-pointer merge.
            let mut j = 0usize;
            for &s in sources {
                while j < targets.len() {
                    match self.compare_types(targets[j], s) {
                        std::cmp::Ordering::Less => j += 1,
                        std::cmp::Ordering::Equal => break,
                        std::cmp::Ordering::Greater => return false,
                    }
                }
                if j >= targets.len() {
                    return false;
                }
                j += 1;
            }
            return true;
        }
        self.sorted_types_contains(targets, source)
    }

    pub(crate) fn are_types_comparable(&mut self, a: TypeId, b: TypeId) -> bool {
        self.is_type_comparable_to(a, b) || self.is_type_comparable_to(b, a)
    }

    fn recombine_unknown_type(&mut self, t: TypeId) -> TypeId {
        if t == self.unknown_union() { self.unknown } else { t }
    }

    /// `isUniformUnionType`: a union of literals with no enum among them.
    fn is_uniform_union_type(&self, t: TypeId) -> bool {
        self.flags(t).intersects(TypeFlags::UNION) && self.ty(t).types().iter().all(|m| self.flags(*m).intersects(TypeFlags::PRIMITIVE))
    }

    fn union_contains_type(&self, union: TypeId, t: TypeId) -> bool {
        self.sorted_types_contains(self.ty(union).types(), t)
    }

    fn remove_type(&mut self, t: TypeId, target: TypeId) -> TypeId {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return if t == target { self.never } else { t };
        }
        self.filter_type(t, |_, x| x != target)
    }

    fn is_unit_like_type(&mut self, t: TypeId) -> bool {
        let t = self.base_constraint_of_type(t).unwrap_or(t);
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            return self.ty(t).types().iter().any(|m| is_unit_type(self, *m));
        }
        is_unit_type(self, t)
    }

    fn extract_unit_type(&self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::INTERSECTION)
            && let Some(u) = self.ty(t).types().iter().find(|m| is_unit_type(self, **m))
        {
            return *u;
        }
        t
    }

    /// `replacePrimitivesWithLiterals`.
    fn replace_primitives_with_literals(&mut self, with_primitives: TypeId, with_literals: TypeId) -> TypeId {
        if self.maybe_type_of_kind(with_primitives, TypeFlags::STRING | TypeFlags::TEMPLATE_LITERAL | TypeFlags::NUMBER | TypeFlags::BIG_INT)
            && self.maybe_type_of_kind(
                with_literals,
                TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING | TypeFlags::NUMBER_LITERAL | TypeFlags::BIG_INT_LITERAL,
            )
        {
            return self.map_type(with_primitives, |c, t| {
                let tf = c.flags(t);
                if tf.intersects(TypeFlags::STRING) {
                    c.filter_type(with_literals, |c, x| {
                        c.flags(x).intersects(TypeFlags::STRING | TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
                    })
                } else if tf.intersects(TypeFlags::NUMBER) {
                    c.filter_type(with_literals, |c, x| c.flags(x).intersects(TypeFlags::NUMBER | TypeFlags::NUMBER_LITERAL))
                } else if tf.intersects(TypeFlags::BIG_INT) {
                    c.filter_type(with_literals, |c, x| c.flags(x).intersects(TypeFlags::BIG_INT | TypeFlags::BIG_INT_LITERAL))
                } else {
                    t
                }
            });
        }
        with_primitives
    }

    /// `isTypeDerivedFrom`.
    fn is_type_derived_from(&mut self, source: TypeId, target: TypeId) -> bool {
        let sf = self.flags(source);
        if sf.intersects(TypeFlags::UNION) {
            let members = self.ty(source).types().to_vec();
            return members.into_iter().all(|m| self.is_type_derived_from(m, target));
        }
        if self.flags(target).intersects(TypeFlags::UNION) {
            let members = self.ty(target).types().to_vec();
            return members.into_iter().any(|m| self.is_type_derived_from(source, m));
        }
        if sf.intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(source).types().to_vec();
            return members.into_iter().any(|m| self.is_type_derived_from(m, target));
        }
        if sf.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE) {
            let c = self.base_constraint_of_type(source).unwrap_or(self.unknown);
            return self.is_type_derived_from(c, target);
        }
        if self.is_empty_anonymous_object_type(target) {
            return sf.intersects(TypeFlags::OBJECT | TypeFlags::NON_PRIMITIVE);
        }
        if Some(target) == self.global_type("Object") {
            return sf.intersects(TypeFlags::OBJECT | TypeFlags::NON_PRIMITIVE) && !self.is_empty_anonymous_object_type(source);
        }
        if Some(target) == self.global_type("Function") {
            return sf.intersects(TypeFlags::OBJECT) && self.is_function_object_type(source);
        }
        if self.has_base_type(source, target) {
            return true;
        }
        if self.is_array_type(target) && !self.is_readonly_array_type(target) {
            let readonly = self.global_type("ReadonlyArray");
            return readonly.is_some_and(|r| self.is_type_derived_from(source, r));
        }
        false
    }

    /// `isFunctionObjectType`.
    pub(crate) fn is_function_object_type(&mut self, t: TypeId) -> bool {
        if self.object_flags(t).intersects(ObjectFlags::EVOLVING_ARRAY) {
            return false;
        }
        let r = self.resolve_structured_type_members(t);
        if !r.call_signatures.is_empty() || !r.construct_signatures.is_empty() {
            return true;
        }
        let has_bind = r.property_map.contains_key("bind");
        has_bind && self.global_type("Function").is_some_and(|f| self.is_type_subtype_of(t, f))
    }

    /// Whether `target` is `source`'s class or interface or one of its bases.
    pub(crate) fn has_base_type(&mut self, source: TypeId, target: TypeId) -> bool {
        let target = match &self.ty(target).data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => *target,
            _ => target,
        };
        let mut stack = vec![source];
        let mut seen = FxHashSet::default();
        while let Some(t) = stack.pop() {
            if !seen.insert(t) {
                continue;
            }
            let own = match &self.ty(t).data {
                TypeData::Object(ObjectKind::Reference { target, .. }) => *target,
                _ => t,
            };
            if own == target {
                return true;
            }
            if self.object_flags(own).intersects(ObjectFlags::CLASS | ObjectFlags::INTERFACE) {
                stack.extend(self.get_base_types(own));
            }
        }
        false
    }

    fn is_function_type(&mut self, t: TypeId) -> bool {
        self.flags(t).intersects(TypeFlags::OBJECT) && !self.resolve_structured_type_members(t).call_signatures.is_empty()
    }

    pub(crate) fn is_constructor_type(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) && !self.resolve_structured_type_members(t).construct_signatures.is_empty() {
            return true;
        }
        if self.flags(t).intersects(TypeFlags::TYPE_VARIABLE) {
            return self.base_constraint_of_type(t).is_some_and(|c| self.is_constructor_type(c));
        }
        false
    }

    /// `isDiscriminantProperty`: a union property whose types differ across
    /// the union and include a literal.
    pub(crate) fn is_discriminant_property(&mut self, t: TypeId, name: &str) -> bool {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return false;
        }
        let Some(p) = self.get_union_or_intersection_property(t, name, false) else { return false };
        let flags = self.symbols.get(p).check_flags;
        if !flags.intersects(crate::symbol::CheckFlags::SYNTHETIC_PROPERTY) {
            return false;
        }
        let non_uniform_and_literal = crate::symbol::CheckFlags::HAS_NON_UNIFORM_TYPE | crate::symbol::CheckFlags::HAS_LITERAL_PART;
        if !flags.contains(non_uniform_and_literal) {
            return false;
        }
        let pt = self.get_type_of_symbol(p);
        !self.is_generic_type(pt)
    }

    pub(crate) fn get_type_of_property_of_type(&mut self, t: TypeId, name: &str) -> Option<TypeId> {
        let apparent = self.apparent_type(t);
        let p = self.get_property_of_type(apparent, name)?;
        Some(self.get_type_of_symbol(p))
    }

    pub(crate) fn get_type_of_property_or_index_signature_of_type(&mut self, t: TypeId, name: &str) -> Option<TypeId> {
        if let Some(p) = self.get_type_of_property_of_type(t, name) {
            return Some(p);
        }
        let v = self.applicable_index_info(t, name)?;
        Some(self.add_optionality(v))
    }

    /// The value type of the index signature a property name reads.
    pub(crate) fn applicable_index_info(&mut self, t: TypeId, name: &str) -> Option<TypeId> {
        self.applicable_index_info_for_name(t, name).map(|i| i.value)
    }
}

/// `TypePredicate`.
#[derive(Clone, Debug)]
pub(crate) struct TypePredicate {
    pub kind: PredicateKind,
    pub parameter_name: Option<String>,
    pub parameter_index: Option<usize>,
    pub ty: Option<TypeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PredicateKind {
    This,
    Identifier,
    AssertsThis,
    AssertsIdentifier,
}

fn branch_label_antecedents(g: &FlowGraph, flow: FlowId, reduce: &[(FlowId, Vec<FlowId>)]) -> Vec<FlowId> {
    for (target, antecedents) in reduce.iter().rev() {
        if *target == flow {
            return antecedents.clone();
        }
    }
    g.node(flow).antecedents.clone()
}

fn binding_pattern_id(p: &BindingPattern<'_>) -> NodeId {
    match p {
        BindingPattern::BindingIdentifier(b) => b.node_id(),
        BindingPattern::ObjectPattern(o) => o.node_id(),
        BindingPattern::ArrayPattern(a) => a.node_id(),
        BindingPattern::AssignmentPattern(a) => a.node_id(),
    }
}

pub(crate) fn is_unit_type(c: &Checker<'_>, t: TypeId) -> bool {
    c.flags(t).intersects(TypeFlags::UNIT)
}

pub(crate) fn is_literal_type(c: &Checker<'_>, t: TypeId) -> bool {
    let f = c.flags(t);
    if f.intersects(TypeFlags::BOOLEAN) {
        return true;
    }
    if f.intersects(TypeFlags::UNION) {
        return c.ty(t).types().iter().all(|m| is_unit_type(c, *m));
    }
    is_unit_type(c, t)
}

fn is_coercible_under_double_equals(c: &Checker<'_>, source: TypeId, target: TypeId) -> bool {
    c.flags(source).intersects(TypeFlags::NUMBER | TypeFlags::STRING | TypeFlags::BOOLEAN_LITERAL)
        && c.flags(target).intersects(TypeFlags::NUMBER | TypeFlags::STRING | TypeFlags::BOOLEAN)
}

fn is_false_expression(e: &Expression<'_>) -> bool {
    match e {
        Expression::BooleanLiteral(b) => !b.value,
        Expression::ParenthesizedExpression(p) => is_false_expression(&p.expression),
        Expression::LogicalExpression(l) => match l.operator {
            LogicalOperator::And => is_false_expression(&l.left) || is_false_expression(&l.right),
            LogicalOperator::Or => is_false_expression(&l.left) && is_false_expression(&l.right),
            _ => false,
        },
        _ => false,
    }
}

fn is_shift_operator_or_higher(op: BinaryOperator) -> bool {
    !matches!(
        op,
        BinaryOperator::Equality
            | BinaryOperator::Inequality
            | BinaryOperator::StrictEquality
            | BinaryOperator::StrictInequality
            | BinaryOperator::LessThan
            | BinaryOperator::LessEqualThan
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterEqualThan
            | BinaryOperator::Instanceof
            | BinaryOperator::In
            | BinaryOperator::BitwiseAnd
            | BinaryOperator::BitwiseXOR
            | BinaryOperator::BitwiseOR
    )
}

fn string_literal_value(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => Some(s.value.to_string()),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            Some(t.quasis.iter().map(|q| q.value.cooked.map(|c| c.to_string()).unwrap_or_default()).collect())
        }
        _ => None,
    }
}

fn literal_text(k: AstKind<'_>) -> String {
    match k {
        AstKind::StringLiteral(s) => s.value.to_string(),
        AstKind::TemplateLiteral(t) => t.quasis.iter().map(|q| q.value.cooked.map(|c| c.to_string()).unwrap_or_default()).collect(),
        _ => String::new(),
    }
}

/// `isConstTypeReference`: `as const`.
pub(crate) fn is_const_type_reference(t: &TSType<'_>) -> bool {
    matches!(t, TSType::TSTypeReference(r) if matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name == "const"))
}

/// A destructured name's place: its element, the pattern, the declarator or
/// parameter at the pattern's root, and whether that is a parameter.
#[derive(Clone, Copy)]
pub(crate) struct NarrowingPattern {
    element: NodeId,
    pub(crate) pattern: NodeId,
    root: NodeId,
    is_parameter: bool,
}
