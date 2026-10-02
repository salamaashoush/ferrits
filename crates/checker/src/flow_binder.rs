//! The binder's half of control flow analysis: the flow graph `binder.go`
//! builds as it walks a file, with a flow node at every point a reference
//! can be narrowed or assigned and the node each reference was read at.
//!
//! oxc wraps an optional chain in a `ChainExpression` that `tsc` has no node
//! for, so the element inside it stands for the chain everywhere here: a
//! condition, a reference and a flow node all name the element.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

/// `FlowFlags`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FlowFlags(u32);

impl FlowFlags {
    pub const UNREACHABLE: Self = Self(1 << 0);
    pub const START: Self = Self(1 << 1);
    pub const BRANCH_LABEL: Self = Self(1 << 2);
    pub const LOOP_LABEL: Self = Self(1 << 3);
    pub const ASSIGNMENT: Self = Self(1 << 4);
    pub const TRUE_CONDITION: Self = Self(1 << 5);
    pub const FALSE_CONDITION: Self = Self(1 << 6);
    pub const SWITCH_CLAUSE: Self = Self(1 << 7);
    pub const ARRAY_MUTATION: Self = Self(1 << 8);
    pub const CALL: Self = Self(1 << 9);
    pub const REDUCE_LABEL: Self = Self(1 << 10);
    pub const REFERENCED: Self = Self(1 << 11);
    pub const SHARED: Self = Self(1 << 12);
    pub const CONDITION: Self = Self((1 << 5) | (1 << 6));

    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl std::ops::BitOr for FlowFlags {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FlowId(pub u32);

pub const UNREACHABLE_FLOW: FlowId = FlowId(0);

#[derive(Clone, Debug)]
pub enum FlowData {
    None,
    /// `FlowSwitchClauseData`: the clauses `start..end` of a switch; an empty
    /// range is the path past a switch with no default clause.
    Switch {
        statement: NodeId,
        start: u32,
        end: u32,
    },
    /// `FlowReduceLabelData`: while passing this node, `target` has these
    /// antecedents instead of its own.
    Reduce {
        target: FlowId,
        antecedents: Vec<FlowId>,
    },
}

#[derive(Clone, Debug)]
pub struct FlowNode {
    pub flags: FlowFlags,
    pub node: Option<NodeId>,
    pub antecedent: Option<FlowId>,
    pub antecedents: Vec<FlowId>,
    pub data: FlowData,
}

#[derive(Default)]
pub struct FlowGraph {
    pub nodes: Vec<FlowNode>,
    /// The flow node current where each reference, statement, function
    /// expression and binding element was bound.
    pub flow_of: FxHashMap<NodeId, FlowId>,
    /// `EndFlowNode`: a function body's flow where it falls off the end.
    pub end_flow: FxHashMap<NodeId, FlowId>,
    /// `ReturnFlowNode` of a constructor or static block.
    pub return_flow: FxHashMap<NodeId, FlowId>,
    /// `FallthroughFlowNode` of a case clause that falls into the next.
    pub fallthrough: FxHashMap<NodeId, FlowId>,
    /// Statements no flow reaches.
    pub unreachable: FxHashSet<NodeId>,
    /// Functions whose body has a `return` with or without a value.
    pub explicit_return: FxHashSet<NodeId>,
}

impl FlowGraph {
    pub fn node(&self, id: FlowId) -> &FlowNode {
        &self.nodes[id.0 as usize]
    }
}

struct ActiveLabel {
    name: String,
    break_target: FlowId,
    continue_target: Option<FlowId>,
}

pub fn bind_flow<'a>(semantic: crate::nodes::FileSemantic<'a>, program: &Program<'a>) -> FlowGraph {
    let mut b = FlowBinder {
        sem: semantic,
        _file: std::marker::PhantomData,
        g: FlowGraph::default(),
        current: UNREACHABLE_FLOW,
        break_target: None,
        continue_target: None,
        return_target: None,
        exception_target: None,
        true_target: None,
        false_target: None,
        pre_switch_case_flow: None,
        labels: Vec::new(),
        has_explicit_return: false,
        has_flow_effects: false,
        in_assignment_pattern: false,
    };
    b.g.nodes.push(FlowNode { flags: FlowFlags::UNREACHABLE, node: None, antecedent: None, antecedents: Vec::new(), data: FlowData::None });
    b.current = b.new_flow(FlowFlags::START, None, None);
    b.bind_statements_functions_first(&program.body);
    b.g
}

struct FlowBinder<'s, 'a> {
    sem: crate::nodes::FileSemantic<'a>,
    _file: std::marker::PhantomData<&'s ()>,
    g: FlowGraph,
    current: FlowId,
    break_target: Option<FlowId>,
    continue_target: Option<FlowId>,
    return_target: Option<FlowId>,
    exception_target: Option<FlowId>,
    true_target: Option<FlowId>,
    false_target: Option<FlowId>,
    pre_switch_case_flow: Option<FlowId>,
    labels: Vec<ActiveLabel>,
    has_explicit_return: bool,
    has_flow_effects: bool,
    in_assignment_pattern: bool,
}

/// The node an expression stands for: an optional chain is its element.
pub fn expr_id(e: &Expression<'_>) -> NodeId {
    match e {
        Expression::ChainExpression(c) => chain_element_id(&c.expression),
        other => other.node_id(),
    }
}

pub fn chain_element_id(e: &ChainElement<'_>) -> NodeId {
    match e {
        ChainElement::CallExpression(c) => c.node_id(),
        ChainElement::TSNonNullExpression(n) => n.node_id(),
        ChainElement::ComputedMemberExpression(m) => m.node_id(),
        ChainElement::StaticMemberExpression(m) => m.node_id(),
        ChainElement::PrivateFieldExpression(m) => m.node_id(),
    }
}

impl<'s, 'a> FlowBinder<'s, 'a> {
    fn kind(&self, id: NodeId) -> AstKind<'a> {
        self.sem.nodes().kind(id)
    }

    /// The parent of a node, past the `ChainExpression` oxc wraps a chain in.
    fn parent(&self, id: NodeId) -> NodeId {
        let p = self.sem.nodes().parent_id(id);
        if matches!(self.kind(p), AstKind::ChainExpression(_)) { self.sem.nodes().parent_id(p) } else { p }
    }

    // --------------------------------------------------------- flow nodes

    fn new_flow(&mut self, flags: FlowFlags, node: Option<NodeId>, antecedent: Option<FlowId>) -> FlowId {
        let id = FlowId(self.g.nodes.len() as u32);
        self.g.nodes.push(FlowNode { flags, node, antecedent, antecedents: Vec::new(), data: FlowData::None });
        id
    }

    fn flags(&self, id: FlowId) -> FlowFlags {
        self.g.nodes[id.0 as usize].flags
    }

    fn set_referenced(&mut self, id: FlowId) {
        let n = &mut self.g.nodes[id.0 as usize];
        if n.flags.intersects(FlowFlags::REFERENCED) {
            n.flags = n.flags | FlowFlags::SHARED;
        } else {
            n.flags = n.flags | FlowFlags::REFERENCED;
        }
    }

    fn branch_label(&mut self) -> FlowId {
        self.new_flow(FlowFlags::BRANCH_LABEL, None, None)
    }

    fn loop_label(&mut self) -> FlowId {
        self.new_flow(FlowFlags::LOOP_LABEL, None, None)
    }

    fn add_antecedent(&mut self, label: FlowId, antecedent: FlowId) {
        if self.flags(antecedent).intersects(FlowFlags::UNREACHABLE) {
            return;
        }
        if self.g.nodes[label.0 as usize].antecedents.contains(&antecedent) {
            return;
        }
        self.g.nodes[label.0 as usize].antecedents.push(antecedent);
        self.set_referenced(antecedent);
    }

    fn finish_label(&mut self, label: FlowId) -> FlowId {
        let a = &self.g.nodes[label.0 as usize].antecedents;
        match a.len() {
            0 => UNREACHABLE_FLOW,
            1 => a[0],
            _ => label,
        }
    }

    /// `createFlowCondition`.
    fn condition(&mut self, flags: FlowFlags, antecedent: FlowId, expr: Option<NodeId>) -> FlowId {
        if self.flags(antecedent).intersects(FlowFlags::UNREACHABLE) {
            return antecedent;
        }
        let Some(expr) = expr else {
            return if flags.intersects(FlowFlags::TRUE_CONDITION) { antecedent } else { UNREACHABLE_FLOW };
        };
        let literal = match self.kind(expr) {
            AstKind::BooleanLiteral(b) => Some(b.value),
            _ => None,
        };
        if let Some(v) = literal
            && ((v && flags.intersects(FlowFlags::FALSE_CONDITION)) || (!v && flags.intersects(FlowFlags::TRUE_CONDITION)))
            && !self.is_expression_of_optional_chain_root(expr)
            && !self.is_nullish_coalesce(self.parent(expr))
        {
            return UNREACHABLE_FLOW;
        }
        if !self.is_narrowing_expression(expr) {
            return antecedent;
        }
        self.set_referenced(antecedent);
        self.new_flow(flags, Some(expr), Some(antecedent))
    }

    fn mutation(&mut self, flags: FlowFlags, antecedent: FlowId, node: NodeId) -> FlowId {
        self.set_referenced(antecedent);
        self.has_flow_effects = true;
        let result = self.new_flow(flags, Some(node), Some(antecedent));
        if let Some(t) = self.exception_target {
            self.add_antecedent(t, result);
        }
        result
    }

    fn switch_clause(&mut self, antecedent: FlowId, statement: NodeId, start: u32, end: u32) -> FlowId {
        self.set_referenced(antecedent);
        let id = self.new_flow(FlowFlags::SWITCH_CLAUSE, None, Some(antecedent));
        self.g.nodes[id.0 as usize].data = FlowData::Switch { statement, start, end };
        id
    }

    fn flow_call(&mut self, antecedent: FlowId, node: NodeId) -> FlowId {
        self.set_referenced(antecedent);
        self.has_flow_effects = true;
        self.new_flow(FlowFlags::CALL, Some(node), Some(antecedent))
    }

    fn reduce_label(&mut self, target: FlowId, antecedents: Vec<FlowId>, antecedent: FlowId) -> FlowId {
        let id = self.new_flow(FlowFlags::REDUCE_LABEL, None, Some(antecedent));
        self.g.nodes[id.0 as usize].data = FlowData::Reduce { target, antecedents };
        id
    }

    fn with_branches(&mut self, t: Option<FlowId>, f: Option<FlowId>, action: impl FnOnce(&mut Self)) {
        let (st, sf) = (self.true_target, self.false_target);
        self.true_target = t;
        self.false_target = f;
        action(self);
        self.true_target = st;
        self.false_target = sf;
    }

    /// `bindCondition`.
    fn bind_condition(&mut self, e: Option<&Expression<'a>>, t: FlowId, f: FlowId) {
        self.with_branches(Some(t), Some(f), |b| {
            if let Some(e) = e {
                b.visit_expression(e);
            }
        });
        let id = e.map(expr_id);
        let consumed = id.is_some_and(|id| self.is_logical_assignment(id) || self.is_logical_expression(id) || self.is_outermost_optional_chain(id));
        if !consumed {
            let c = self.condition(FlowFlags::TRUE_CONDITION, self.current, id);
            self.add_antecedent(t, c);
            let c = self.condition(FlowFlags::FALSE_CONDITION, self.current, id);
            self.add_antecedent(f, c);
        }
    }

    fn bind_iterative(&mut self, body: &Statement<'a>, break_target: FlowId, continue_target: FlowId) {
        let (sb, sc) = (self.break_target, self.continue_target);
        self.break_target = Some(break_target);
        self.continue_target = Some(continue_target);
        self.visit_statement(body);
        self.break_target = sb;
        self.continue_target = sc;
    }

    /// `setContinueTarget`: a loop's labels continue at its continue target.
    fn set_continue_target(&mut self, loop_node: NodeId, target: FlowId) -> FlowId {
        let mut node = loop_node;
        let mut i = self.labels.len();
        while i > 0 && matches!(self.kind(self.sem.nodes().parent_id(node)), AstKind::LabeledStatement(_)) {
            i -= 1;
            self.labels[i].continue_target = Some(target);
            node = self.sem.nodes().parent_id(node);
        }
        target
    }

    fn bind_statements_functions_first(&mut self, list: &[Statement<'a>]) {
        for s in list {
            if is_function_declaration(s) {
                self.visit_statement(s);
            }
        }
        for s in list {
            if !is_function_declaration(s) {
                self.visit_statement(s);
            }
        }
    }

    // ----------------------------------------------------------- containers

    /// `bindContainer` for a function-like node: a flow graph of its own
    /// unless it is invoked where it stands.
    fn bind_function_container(&mut self, node: NodeId, start_node: bool, immediately_invoked: bool, is_constructor: bool, body: impl FnOnce(&mut Self)) {
        let save_current = self.current;
        let save_break = self.break_target.take();
        let save_continue = self.continue_target.take();
        let save_return = self.return_target;
        let save_exception = self.exception_target.take();
        let save_labels = std::mem::take(&mut self.labels);
        let save_explicit = self.has_explicit_return;
        if !immediately_invoked {
            self.current = self.new_flow(FlowFlags::START, if start_node { Some(node) } else { None }, None);
        }
        self.return_target = if immediately_invoked || is_constructor { Some(self.branch_label()) } else { None };
        self.has_explicit_return = false;
        body(self);
        if !self.flags(self.current).intersects(FlowFlags::UNREACHABLE) {
            self.g.end_flow.insert(node, self.current);
        }
        if self.has_explicit_return {
            self.g.explicit_return.insert(node);
        }
        if let Some(r) = self.return_target {
            self.add_antecedent(r, self.current);
            self.current = self.finish_label(r);
            if is_constructor {
                self.g.return_flow.insert(node, self.current);
            }
        }
        if !immediately_invoked {
            self.current = save_current;
        }
        self.break_target = save_break;
        self.continue_target = save_continue;
        self.return_target = save_return;
        self.exception_target = save_exception;
        self.labels = save_labels;
        self.has_explicit_return = save_explicit;
    }

    /// A container with a flow graph of its own and nothing to return to: a
    /// property initializer or a namespace body.
    fn bind_isolated_container(&mut self, body: impl FnOnce(&mut Self)) {
        let save_current = self.current;
        let save_break = self.break_target.take();
        let save_continue = self.continue_target.take();
        let save_return = self.return_target.take();
        let save_exception = self.exception_target.take();
        let save_labels = std::mem::take(&mut self.labels);
        self.current = self.new_flow(FlowFlags::START, None, None);
        body(self);
        self.current = save_current;
        self.break_target = save_break;
        self.continue_target = save_continue;
        self.return_target = save_return;
        self.exception_target = save_exception;
        self.labels = save_labels;
    }

    /// `getImmediatelyInvokedFunctionExpression`.
    fn is_immediately_invoked(&self, node: NodeId) -> bool {
        let mut child = node;
        let mut p = self.sem.nodes().parent_id(node);
        while let AstKind::ParenthesizedExpression(_) = self.kind(p) {
            child = p;
            p = self.sem.nodes().parent_id(p);
        }
        matches!(self.kind(p), AstKind::CallExpression(c) if c.callee.node_id() == child)
    }

    /// Whether a function is a method or accessor of an object literal or a
    /// class expression, whose flow continues from where it is written.
    fn is_object_literal_or_class_expression_method(&self, func: NodeId) -> bool {
        let p = self.sem.nodes().parent_id(func);
        match self.kind(p) {
            AstKind::ObjectProperty(o) => o.method || o.kind != PropertyKind::Init,
            AstKind::MethodDefinition(_) => {
                let body = self.sem.nodes().parent_id(p);
                let class = self.sem.nodes().parent_id(body);
                matches!(self.kind(class), AstKind::Class(c) if c.r#type == ClassType::ClassExpression)
            }
            _ => false,
        }
    }

    // ------------------------------------------------------ assignments

    /// `bindAssignmentTargetFlow`.
    fn bind_assignment_target_flow(&mut self, t: &AssignmentTarget<'a>) {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                for e in a.elements.iter().flatten() {
                    self.bind_destructuring_target_flow(e);
                }
                if let Some(r) = &a.rest {
                    self.bind_assignment_target_flow(&r.target);
                }
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                for p in &o.properties {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(i) => {
                            self.bind_reference_assignment(i.binding.node_id());
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => self.bind_destructuring_target_flow(&p.binding),
                    }
                }
                if let Some(r) = &o.rest {
                    self.bind_assignment_target_flow(&r.target);
                }
            }
            other => self.bind_reference_assignment(other.node_id()),
        }
    }

    fn bind_reference_assignment(&mut self, id: NodeId) {
        if self.is_narrowable_reference(id) {
            self.current = self.mutation(FlowFlags::ASSIGNMENT, self.current, id);
        }
    }

    fn bind_destructuring_target_flow(&mut self, t: &AssignmentTargetMaybeDefault<'a>) {
        match t {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => self.bind_assignment_target_flow(&d.binding),
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.bind_assignment_target_flow(t);
                }
            }
        }
    }

    /// `bindInitializedVariableFlow`: an assignment for each name a
    /// declaration binds, at the name.
    fn bind_initialized_variable_flow(&mut self, p: &BindingPattern<'a>) {
        match p {
            BindingPattern::BindingIdentifier(id) => {
                self.current = self.mutation(FlowFlags::ASSIGNMENT, self.current, id.node_id());
            }
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    self.bind_initialized_variable_flow(&prop.value);
                }
                if let Some(r) = &o.rest {
                    self.bind_initialized_variable_flow(&r.argument);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for e in a.elements.iter().flatten() {
                    self.bind_initialized_variable_flow(e);
                }
                if let Some(r) = &a.rest {
                    self.bind_initialized_variable_flow(&r.argument);
                }
            }
            BindingPattern::AssignmentPattern(a) => self.bind_initialized_variable_flow(&a.left),
        }
    }

    /// `bindInitializer`: a default that only runs sometimes joins the path
    /// that skipped it.
    fn bind_initializer(&mut self, e: &Expression<'a>) {
        let entry = self.current;
        self.visit_expression(e);
        if entry == UNREACHABLE_FLOW || entry == self.current {
            return;
        }
        let exit = self.branch_label();
        self.add_antecedent(exit, entry);
        self.add_antecedent(exit, self.current);
        self.current = self.finish_label(exit);
    }

    // --------------------------------------------------- logical and chains

    fn bind_logical_like(
        &mut self,
        node: NodeId,
        op_is_and: bool,
        left: &dyn Fn(&mut Self, FlowId, FlowId),
        right: &dyn Fn(&mut Self, FlowId, FlowId),
        assignment: Option<&AssignmentTarget<'a>>,
        t: FlowId,
        f: FlowId,
    ) {
        let pre_right = self.branch_label();
        if op_is_and {
            left(self, pre_right, f);
        } else {
            left(self, t, pre_right);
        }
        self.current = self.finish_label(pre_right);
        match assignment {
            Some(target) => {
                right(self, t, f);
                self.bind_assignment_target_flow(target);
                let c = self.condition(FlowFlags::TRUE_CONDITION, self.current, Some(node));
                self.add_antecedent(t, c);
                let c = self.condition(FlowFlags::FALSE_CONDITION, self.current, Some(node));
                self.add_antecedent(f, c);
            }
            None => right(self, t, f),
        }
    }

    /// The top-level half of `bindBinaryExpressionFlow` for `&&`, `||`, `??`
    /// and their assignments.
    fn bind_logical_flow(&mut self, node: NodeId, run: impl Fn(&mut Self, FlowId, FlowId)) {
        if self.is_top_level_logical_expression(node) {
            let post = self.branch_label();
            let save_current = self.current;
            let save_effects = self.has_flow_effects;
            self.has_flow_effects = false;
            run(self, post, post);
            self.current = if self.has_flow_effects { self.finish_label(post) } else { save_current };
            self.has_flow_effects = self.has_flow_effects || save_effects;
        } else {
            let (t, f) = (self.true_target.unwrap_or(UNREACHABLE_FLOW), self.false_target.unwrap_or(UNREACHABLE_FLOW));
            run(self, t, f);
        }
    }

    /// `bindOptionalChainFlow` for the element a `ChainExpression` holds.
    fn bind_optional_chain_flow(&mut self, e: &ChainElement<'a>) {
        let id = chain_element_id(e);
        if self.is_top_level_logical_expression(id) {
            let post = self.branch_label();
            let save_current = self.current;
            let save_effects = self.has_flow_effects;
            self.bind_optional_chain(ChainNode::Element(e), post, post);
            self.current = if self.has_flow_effects { self.finish_label(post) } else { save_current };
            self.has_flow_effects = self.has_flow_effects || save_effects;
        } else {
            let (t, f) = (self.true_target.unwrap_or(UNREACHABLE_FLOW), self.false_target.unwrap_or(UNREACHABLE_FLOW));
            self.bind_optional_chain(ChainNode::Element(e), t, f);
        }
    }

    /// `bindOptionalChain`: `a?.b.c` bound as `a && a.b.c`.
    fn bind_optional_chain(&mut self, node: ChainNode<'_, 'a>, t: FlowId, f: FlowId) {
        let id = node.id();
        self.mark_access(id);
        let pre_chain = if node.is_root() { Some(self.branch_label()) } else { None };
        self.bind_optional_expression(node.object(), pre_chain.unwrap_or(t), f);
        if let Some(p) = pre_chain {
            self.current = self.finish_label(p);
        }
        self.with_branches(Some(t), Some(f), |b| b.bind_optional_chain_rest(node));
        if self.is_outermost_optional_chain(id) {
            let c = self.condition(FlowFlags::TRUE_CONDITION, self.current, Some(id));
            self.add_antecedent(t, c);
            let c = self.condition(FlowFlags::FALSE_CONDITION, self.current, Some(id));
            self.add_antecedent(f, c);
        }
    }

    fn bind_optional_expression(&mut self, e: &Expression<'a>, t: FlowId, f: FlowId) {
        let inner = ChainNode::of_expression(e).filter(|n| n.is_optional_chain());
        self.with_branches(Some(t), Some(f), |b| match inner {
            Some(n) => b.bind_optional_chain(n, t, f),
            None => b.visit_expression(e),
        });
        let id = expr_id(e);
        if inner.is_none() || self.is_outermost_optional_chain(id) {
            let c = self.condition(FlowFlags::TRUE_CONDITION, self.current, Some(id));
            self.add_antecedent(t, c);
            let c = self.condition(FlowFlags::FALSE_CONDITION, self.current, Some(id));
            self.add_antecedent(f, c);
        }
    }

    fn bind_optional_chain_rest(&mut self, node: ChainNode<'_, 'a>) {
        match node {
            ChainNode::Computed(m) => self.visit_expression(&m.expression),
            ChainNode::Call(c) => {
                if let Some(a) = &c.type_arguments {
                    self.visit_ts_type_parameter_instantiation(a);
                }
                for a in &c.arguments {
                    self.visit_argument(a);
                }
                self.after_call(c);
            }
            ChainNode::Element(e) => match e {
                ChainElement::ComputedMemberExpression(m) => self.visit_expression(&m.expression),
                ChainElement::CallExpression(c) => {
                    if let Some(a) = &c.type_arguments {
                        self.visit_ts_type_parameter_instantiation(a);
                    }
                    for a in &c.arguments {
                        self.visit_argument(a);
                    }
                    self.after_call(c);
                }
                _ => {}
            },
            ChainNode::Static(_) | ChainNode::Private(_) | ChainNode::NonNull(_) => {}
        }
    }

    /// Records the flow at an access expression a narrowing can name.
    fn mark_access(&mut self, id: NodeId) {
        if matches!(self.kind(id), AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_))
            && self.is_narrowable_reference(id)
        {
            self.g.flow_of.insert(id, self.current);
        }
    }

    /// The tail of `bindCallExpressionFlow`: `x.push(...)` and `x.unshift(...)`
    /// may evolve the array `x` holds.
    fn after_call(&mut self, c: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(m) = &c.callee
            && matches!(m.property.name.as_str(), "push" | "unshift")
            && self.is_narrowable_operand(expr_id(&m.object))
        {
            self.current = self.mutation(FlowFlags::ARRAY_MUTATION, self.current, c.node_id());
        }
    }

    /// `maybeBindExpressionFlowIfCall`: a statement-level call through a
    /// dotted name may be an assertion.
    fn maybe_bind_call(&mut self, e: &Expression<'a>) {
        let call = match e {
            Expression::CallExpression(c) => Some(&**c),
            Expression::ChainExpression(ch) => match &ch.expression {
                ChainElement::CallExpression(c) => Some(&**c),
                _ => None,
            },
            _ => None,
        };
        if let Some(c) = call
            && !matches!(c.callee, Expression::Super(_))
            && is_dotted_name(&c.callee)
        {
            self.current = self.flow_call(self.current, c.node_id());
        }
    }

    // -------------------------------------------------------- predicates

    fn is_logical_expression(&self, id: NodeId) -> bool {
        let mut id = id;
        while let AstKind::ParenthesizedExpression(p) = self.kind(id) {
            id = expr_id(&p.expression);
        }
        matches!(self.kind(id), AstKind::LogicalExpression(_))
    }

    fn is_logical_assignment(&self, id: NodeId) -> bool {
        let mut id = id;
        while let AstKind::ParenthesizedExpression(p) = self.kind(id) {
            id = expr_id(&p.expression);
        }
        matches!(self.kind(id), AstKind::AssignmentExpression(a) if a.operator.is_logical())
    }

    fn is_nullish_coalesce(&self, id: NodeId) -> bool {
        matches!(self.kind(id), AstKind::LogicalExpression(l) if l.operator == LogicalOperator::Coalesce)
    }

    /// `isExpressionOfOptionalChainRoot`: the `a` of `a?.b`.
    fn is_expression_of_optional_chain_root(&self, id: NodeId) -> bool {
        let p = self.parent(id);
        match ChainNode::of_kind(self.kind(p)) {
            Some(n) => n.is_root() && expr_id(n.object()) == id && self.is_in_chain(p),
            None => false,
        }
    }

    /// Whether a member, call or non-null node is part of an optional
    /// chain: inside a `ChainExpression` and at or past its first `?.`.
    pub fn is_optional_chain_node(&self, id: NodeId) -> bool {
        self.is_in_chain(id) && ChainNode::of_kind(self.kind(id)).is_some_and(|n| n.is_optional_chain())
    }

    fn is_in_chain(&self, id: NodeId) -> bool {
        let mut id = id;
        loop {
            let p = self.sem.nodes().parent_id(id);
            match self.kind(p) {
                AstKind::ChainExpression(_) => return true,
                k => match ChainNode::of_kind(k) {
                    Some(n) if expr_id(n.object()) == id => id = p,
                    _ => return false,
                },
            }
        }
    }

    /// An optional chain that `isOutermostOptionalChain`: its parent is not
    /// one, is the `?.` that starts one, or does not continue through it.
    fn is_outermost_optional_chain(&self, id: NodeId) -> bool {
        if !self.is_optional_chain_node(id) {
            return false;
        }
        let p = self.sem.nodes().parent_id(id);
        if !self.is_optional_chain_node(p) {
            return true;
        }
        match ChainNode::of_kind(self.kind(p)) {
            Some(n) => n.is_root() || expr_id(n.object()) != id,
            None => true,
        }
    }

    /// `isTopLevelLogicalExpression`.
    fn is_top_level_logical_expression(&self, id: NodeId) -> bool {
        let mut node = id;
        loop {
            let p = self.parent(node);
            match self.kind(p) {
                AstKind::ParenthesizedExpression(_) => node = p,
                AstKind::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => node = p,
                _ => break,
            }
        }
        let p = self.parent(node);
        !self.is_statement_condition(node, p)
            && !matches!(self.kind(p), AstKind::LogicalExpression(_))
            && !matches!(self.kind(p), AstKind::AssignmentExpression(a) if a.operator.is_logical())
            && !(self.is_optional_chain_node(p) && ChainNode::of_kind(self.kind(p)).is_some_and(|n| expr_id(n.object()) == node))
    }

    fn is_statement_condition(&self, node: NodeId, parent: NodeId) -> bool {
        match self.kind(parent) {
            AstKind::IfStatement(s) => expr_id(&s.test) == node,
            AstKind::WhileStatement(s) => expr_id(&s.test) == node,
            AstKind::DoWhileStatement(s) => expr_id(&s.test) == node,
            AstKind::ForStatement(s) => s.test.as_ref().is_some_and(|t| expr_id(t) == node),
            AstKind::ConditionalExpression(c) => expr_id(&c.test) == node,
            _ => false,
        }
    }

    /// `isNarrowingExpression`.
    fn is_narrowing_expression(&self, id: NodeId) -> bool {
        match self.kind(id) {
            AstKind::IdentifierReference(_) | AstKind::ThisExpression(_) => true,
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_) => {
                self.contains_narrowable_reference(id)
            }
            AstKind::CallExpression(c) => self.has_narrowable_argument(c),
            AstKind::ParenthesizedExpression(p) => self.is_narrowing_expression(expr_id(&p.expression)),
            AstKind::TSNonNullExpression(n) => self.is_narrowing_expression(expr_id(&n.expression)),
            AstKind::UnaryExpression(u) => {
                matches!(u.operator, UnaryOperator::Typeof | UnaryOperator::LogicalNot) && self.is_narrowing_expression(expr_id(&u.argument))
            }
            AstKind::BinaryExpression(b) => self.is_narrowing_binary(b),
            AstKind::PrivateInExpression(p) => self.is_narrowing_expression(expr_id(&p.right)),
            AstKind::AssignmentExpression(a) => {
                matches!(
                    a.operator,
                    AssignmentOperator::Assign | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalNullish
                ) && self.contains_narrowable_reference(a.left.node_id())
            }
            AstKind::SequenceExpression(s) => s.expressions.last().is_some_and(|e| self.is_narrowing_expression(expr_id(e))),
            _ => false,
        }
    }

    fn contains_narrowable_reference(&self, id: NodeId) -> bool {
        if self.is_narrowable_reference(id) {
            return true;
        }
        if self.is_optional_chain_node(id)
            && let Some(n) = ChainNode::of_kind(self.kind(id))
        {
            return self.contains_narrowable_reference(expr_id(n.object()));
        }
        false
    }

    /// `isNarrowableReference`.
    pub fn is_narrowable_reference(&self, id: NodeId) -> bool {
        is_narrowable_reference(self.sem, id)
    }

    fn has_narrowable_argument(&self, c: &CallExpression<'a>) -> bool {
        for a in &c.arguments {
            let id = match a {
                Argument::SpreadElement(s) => s.node_id(),
                other => match other.as_expression() {
                    Some(e) => expr_id(e),
                    None => continue,
                },
            };
            if self.contains_narrowable_reference(id) {
                return true;
            }
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            return self.contains_narrowable_reference(expr_id(&m.object));
        }
        if let Expression::ChainExpression(ch) = &c.callee
            && let ChainElement::StaticMemberExpression(m) = &ch.expression
        {
            return self.contains_narrowable_reference(expr_id(&m.object));
        }
        false
    }

    fn is_narrowing_binary(&self, b: &BinaryExpression<'a>) -> bool {
        match b.operator {
            BinaryOperator::Equality | BinaryOperator::Inequality | BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => {
                let l = self.skip_parens(expr_id(&b.left));
                let r = self.skip_parens(expr_id(&b.right));
                self.is_narrowable_operand(l)
                    || self.is_narrowable_operand(r)
                    || self.is_narrowing_typeof_operands(r, l)
                    || self.is_narrowing_typeof_operands(l, r)
                    || (is_boolean_literal(self.kind(r)) && self.is_narrowing_expression(l))
                    || (is_boolean_literal(self.kind(l)) && self.is_narrowing_expression(r))
            }
            BinaryOperator::Instanceof => self.is_narrowable_operand(expr_id(&b.left)),
            BinaryOperator::In => self.is_narrowing_expression(expr_id(&b.right)),
            _ => false,
        }
    }

    fn skip_parens(&self, id: NodeId) -> NodeId {
        let mut id = id;
        while let AstKind::ParenthesizedExpression(p) = self.kind(id) {
            id = expr_id(&p.expression);
        }
        id
    }

    fn is_narrowable_operand(&self, id: NodeId) -> bool {
        match self.kind(id) {
            AstKind::ParenthesizedExpression(p) => self.is_narrowable_operand(expr_id(&p.expression)),
            AstKind::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign => self.is_narrowable_operand(a.left.node_id()),
            AstKind::SequenceExpression(s) => s.expressions.last().is_some_and(|e| self.is_narrowable_operand(expr_id(e))),
            _ => self.contains_narrowable_reference(id),
        }
    }

    fn is_narrowing_typeof_operands(&self, a: NodeId, b: NodeId) -> bool {
        matches!(self.kind(a), AstKind::UnaryExpression(u) if u.operator == UnaryOperator::Typeof && self.is_narrowable_operand(expr_id(&u.argument)))
            && is_string_literal_like(self.kind(b))
    }
}

/// A member, call or non-null node, the shapes a chain is made of.
#[derive(Clone, Copy)]
enum ChainNode<'r, 'a> {
    Element(&'r ChainElement<'a>),
    Static(&'r StaticMemberExpression<'a>),
    Computed(&'r ComputedMemberExpression<'a>),
    Private(&'r PrivateFieldExpression<'a>),
    Call(&'r CallExpression<'a>),
    NonNull(&'r TSNonNullExpression<'a>),
}

impl<'r, 'a> ChainNode<'r, 'a> {
    fn of_kind(k: AstKind<'a>) -> Option<ChainNode<'a, 'a>> {
        match k {
            AstKind::StaticMemberExpression(m) => Some(ChainNode::Static(m)),
            AstKind::ComputedMemberExpression(m) => Some(ChainNode::Computed(m)),
            AstKind::PrivateFieldExpression(m) => Some(ChainNode::Private(m)),
            AstKind::CallExpression(c) => Some(ChainNode::Call(c)),
            AstKind::TSNonNullExpression(n) => Some(ChainNode::NonNull(n)),
            _ => None,
        }
    }

    fn of_expression(e: &'r Expression<'a>) -> Option<Self> {
        match e {
            Expression::StaticMemberExpression(m) => Some(ChainNode::Static(m)),
            Expression::ComputedMemberExpression(m) => Some(ChainNode::Computed(m)),
            Expression::PrivateFieldExpression(m) => Some(ChainNode::Private(m)),
            Expression::CallExpression(c) => Some(ChainNode::Call(c)),
            Expression::TSNonNullExpression(n) => Some(ChainNode::NonNull(n)),
            _ => None,
        }
    }

    fn resolved(self) -> Self {
        match self {
            ChainNode::Element(e) => match e {
                ChainElement::StaticMemberExpression(m) => ChainNode::Static(m),
                ChainElement::ComputedMemberExpression(m) => ChainNode::Computed(m),
                ChainElement::PrivateFieldExpression(m) => ChainNode::Private(m),
                ChainElement::CallExpression(c) => ChainNode::Call(c),
                ChainElement::TSNonNullExpression(n) => ChainNode::NonNull(n),
            },
            other => other,
        }
    }

    fn id(self) -> NodeId {
        match self.resolved() {
            ChainNode::Static(m) => m.node_id(),
            ChainNode::Computed(m) => m.node_id(),
            ChainNode::Private(m) => m.node_id(),
            ChainNode::Call(c) => c.node_id(),
            ChainNode::NonNull(n) => n.node_id(),
            ChainNode::Element(_) => unreachable!("resolved"),
        }
    }

    fn object(self) -> &'r Expression<'a> {
        match self.resolved() {
            ChainNode::Static(m) => &m.object,
            ChainNode::Computed(m) => &m.object,
            ChainNode::Private(m) => &m.object,
            ChainNode::Call(c) => &c.callee,
            ChainNode::NonNull(n) => &n.expression,
            ChainNode::Element(_) => unreachable!("resolved"),
        }
    }

    /// Whether this node carries the `?.`.
    fn is_root(self) -> bool {
        match self.resolved() {
            ChainNode::Static(m) => m.optional,
            ChainNode::Computed(m) => m.optional,
            ChainNode::Private(m) => m.optional,
            ChainNode::Call(c) => c.optional,
            _ => false,
        }
    }

    /// Whether a `?.` is at or before this node in its chain.
    fn is_optional_chain(self) -> bool {
        self.is_root() || ChainNode::of_expression(self.object()).is_some_and(|n| n.is_optional_chain())
    }
}

fn is_function_declaration(s: &Statement<'_>) -> bool {
    match s {
        Statement::FunctionDeclaration(_) => true,
        Statement::ExportDeclaration(e) => matches!(e.declaration, Declaration::FunctionDeclaration(_)),
        Statement::ExportDefaultDeclaration(e) => matches!(e.declaration, ExportDefaultDeclarationKind::FunctionDeclaration(_)),
        _ => false,
    }
}

fn is_boolean_literal(k: AstKind<'_>) -> bool {
    matches!(k, AstKind::BooleanLiteral(_))
}

pub fn is_string_literal_like(k: AstKind<'_>) -> bool {
    match k {
        AstKind::StringLiteral(_) => true,
        AstKind::TemplateLiteral(t) => t.expressions.is_empty(),
        _ => false,
    }
}

/// `isDottedName`.
pub fn is_dotted_name(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(_) | Expression::ThisExpression(_) | Expression::Super(_) | Expression::ImportMeta(_) | Expression::NewTarget(_) => true,
        Expression::StaticMemberExpression(m) => is_dotted_name(&m.object),
        Expression::ParenthesizedExpression(p) => is_dotted_name(&p.expression),
        Expression::ChainExpression(c) => matches!(&c.expression, ChainElement::StaticMemberExpression(m) if is_dotted_name(&m.object)),
        _ => false,
    }
}

/// `isEntityNameExpression`: an identifier or a dotted chain of them.
pub fn is_entity_name_expression(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(_) => true,
        Expression::StaticMemberExpression(m) => is_entity_name_expression(&m.object),
        _ => false,
    }
}

/// `isNarrowableReference`, for the binder and the checker alike.
pub fn is_narrowable_reference(sem: crate::nodes::FileSemantic<'_>, id: NodeId) -> bool {
    match sem.nodes().kind(id) {
        AstKind::IdentifierReference(_) | AstKind::ThisExpression(_) | AstKind::Super(_) | AstKind::ImportMeta(_) | AstKind::NewTarget(_) => true,
        AstKind::StaticMemberExpression(m) => is_narrowable_reference(sem, expr_id(&m.object)),
        AstKind::PrivateFieldExpression(m) => is_narrowable_reference(sem, expr_id(&m.object)),
        AstKind::ParenthesizedExpression(p) => is_narrowable_reference(sem, expr_id(&p.expression)),
        AstKind::TSNonNullExpression(n) => is_narrowable_reference(sem, expr_id(&n.expression)),
        AstKind::ComputedMemberExpression(m) => {
            matches!(m.expression, Expression::StringLiteral(_) | Expression::NumericLiteral(_))
                || matches!(&m.expression, Expression::TemplateLiteral(t) if t.expressions.is_empty())
                || (is_entity_name_expression(&m.expression) && is_narrowable_reference(sem, expr_id(&m.object)))
        }
        AstKind::SequenceExpression(s) => s.expressions.last().is_some_and(|e| is_narrowable_reference(sem, expr_id(e))),
        AstKind::AssignmentExpression(_) => true,
        _ => false,
    }
}

impl<'a> Visit<'a> for FlowBinder<'_, 'a> {
    // ------------------------------------------------------- references

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.g.flow_of.insert(it.node_id(), self.current);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.g.flow_of.insert(it.node_id(), self.current);
    }

    fn visit_this_expression(&mut self, it: &ThisExpression) {
        self.g.flow_of.insert(it.node_id(), self.current);
    }

    fn visit_super(&mut self, it: &Super) {
        self.g.flow_of.insert(it.node_id(), self.current);
    }

    fn visit_import_meta(&mut self, it: &ImportMeta) {
        self.g.flow_of.insert(it.node_id(), self.current);
    }

    fn visit_new_target(&mut self, it: &NewTarget) {
        self.g.flow_of.insert(it.node_id(), self.current);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.mark_access(it.node_id());
        walk::walk_static_member_expression(self, it);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.mark_access(it.node_id());
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.mark_access(it.node_id());
        walk::walk_private_field_expression(self, it);
    }

    fn visit_chain_expression(&mut self, it: &ChainExpression<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_chain_expression(self, it);
            return;
        }
        self.bind_optional_chain_flow(&it.expression);
    }

    // ------------------------------------------------------- statements

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            self.g.unreachable.insert(it.node_id());
        } else {
            self.g.flow_of.insert(it.node_id(), self.current);
        }
        walk::walk_statement(self, it);
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        self.bind_statements_functions_first(&it.body);
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.visit_expression(&it.expression);
        if self.current != UNREACHABLE_FLOW {
            self.maybe_bind_call(&it.expression);
        }
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_if_statement(self, it);
            return;
        }
        let then_label = self.branch_label();
        let else_label = self.branch_label();
        let post = self.branch_label();
        self.bind_condition(Some(&it.test), then_label, else_label);
        self.current = self.finish_label(then_label);
        self.visit_statement(&it.consequent);
        self.add_antecedent(post, self.current);
        self.current = self.finish_label(else_label);
        if let Some(a) = &it.alternate {
            self.visit_statement(a);
        }
        self.add_antecedent(post, self.current);
        self.current = self.finish_label(post);
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_while_statement(self, it);
            return;
        }
        let l = self.loop_label();
        let pre_while = self.set_continue_target(it.node_id(), l);
        let pre_body = self.branch_label();
        let post = self.branch_label();
        self.add_antecedent(pre_while, self.current);
        self.current = pre_while;
        self.bind_condition(Some(&it.test), pre_body, post);
        self.current = self.finish_label(pre_body);
        self.bind_iterative(&it.body, post, pre_while);
        self.add_antecedent(pre_while, self.current);
        self.current = self.finish_label(post);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_do_while_statement(self, it);
            return;
        }
        let pre_do = self.loop_label();
        let l = self.branch_label();
        let pre_condition = self.set_continue_target(it.node_id(), l);
        let post = self.branch_label();
        self.add_antecedent(pre_do, self.current);
        self.current = pre_do;
        self.bind_iterative(&it.body, post, pre_condition);
        self.add_antecedent(pre_condition, self.current);
        self.current = self.finish_label(pre_condition);
        self.bind_condition(Some(&it.test), pre_do, post);
        self.current = self.finish_label(post);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_for_statement(self, it);
            return;
        }
        if let Some(init) = &it.init {
            self.visit_for_statement_init(init);
        }
        if self.current == UNREACHABLE_FLOW {
            if let Some(t) = &it.test {
                self.visit_expression(t);
            }
            self.visit_statement(&it.body);
            if let Some(u) = &it.update {
                self.visit_expression(u);
            }
            return;
        }
        let l = self.loop_label();
        let pre_loop = self.set_continue_target(it.node_id(), l);
        let pre_body = self.branch_label();
        let pre_incrementor = self.branch_label();
        let post = self.branch_label();
        self.add_antecedent(pre_loop, self.current);
        self.current = pre_loop;
        self.bind_condition(it.test.as_ref(), pre_body, post);
        self.current = self.finish_label(pre_body);
        self.bind_iterative(&it.body, post, pre_incrementor);
        self.add_antecedent(pre_incrementor, self.current);
        self.current = self.finish_label(pre_incrementor);
        if let Some(u) = &it.update {
            self.visit_expression(u);
        }
        self.add_antecedent(pre_loop, self.current);
        self.current = self.finish_label(post);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_for_in_statement(self, it);
            return;
        }
        self.bind_for_in_or_of(it.node_id(), &it.left, &it.right, &it.body);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_for_of_statement(self, it);
            return;
        }
        self.bind_for_in_or_of(it.node_id(), &it.left, &it.right, &it.body);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(a) = &it.argument {
            self.visit_expression(a);
        }
        if self.current == UNREACHABLE_FLOW {
            return;
        }
        if let Some(r) = self.return_target {
            self.add_antecedent(r, self.current);
        }
        self.current = UNREACHABLE_FLOW;
        self.has_explicit_return = true;
        self.has_flow_effects = true;
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        self.visit_expression(&it.argument);
        if self.current == UNREACHABLE_FLOW {
            return;
        }
        self.current = UNREACHABLE_FLOW;
        self.has_flow_effects = true;
    }

    fn visit_break_statement(&mut self, it: &BreakStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            return;
        }
        let target = match &it.label {
            Some(l) => self.labels.iter().rev().find(|x| x.name == l.name.as_str()).map(|x| x.break_target),
            None => self.break_target,
        };
        self.bind_break_or_continue(target);
    }

    fn visit_continue_statement(&mut self, it: &ContinueStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            return;
        }
        let target = match &it.label {
            Some(l) => self.labels.iter().rev().find(|x| x.name == l.name.as_str()).and_then(|x| x.continue_target),
            None => self.continue_target,
        };
        self.bind_break_or_continue(target);
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_try_statement(self, it);
            return;
        }
        let save_return = self.return_target;
        let save_exception = self.exception_target;
        let normal_exit = self.branch_label();
        let return_label = self.branch_label();
        let mut exception = self.branch_label();
        if it.finalizer.is_some() {
            self.return_target = Some(return_label);
        }
        self.add_antecedent(exception, self.current);
        self.exception_target = Some(exception);
        self.visit_block_statement(&it.block);
        self.add_antecedent(normal_exit, self.current);
        if let Some(h) = &it.handler {
            self.current = self.finish_label(exception);
            exception = self.branch_label();
            self.add_antecedent(exception, self.current);
            self.exception_target = Some(exception);
            self.visit_catch_clause(h);
            self.add_antecedent(normal_exit, self.current);
        }
        self.return_target = save_return;
        self.exception_target = save_exception;
        if let Some(fin) = &it.finalizer {
            let finally_label = self.branch_label();
            let mut all = self.g.nodes[normal_exit.0 as usize].antecedents.clone();
            all.extend(self.g.nodes[exception.0 as usize].antecedents.iter().copied());
            all.extend(self.g.nodes[return_label.0 as usize].antecedents.iter().copied());
            self.g.nodes[finally_label.0 as usize].antecedents = all;
            self.current = finally_label;
            self.visit_block_statement(fin);
            if self.flags(self.current).intersects(FlowFlags::UNREACHABLE) {
                self.current = UNREACHABLE_FLOW;
            } else {
                let returns = self.g.nodes[return_label.0 as usize].antecedents.clone();
                if let Some(r) = self.return_target
                    && !returns.is_empty()
                {
                    let reduce = self.reduce_label(finally_label, returns, self.current);
                    self.add_antecedent(r, reduce);
                }
                let exceptions = self.g.nodes[exception.0 as usize].antecedents.clone();
                if let Some(e) = self.exception_target
                    && !exceptions.is_empty()
                {
                    let reduce = self.reduce_label(finally_label, exceptions, self.current);
                    self.add_antecedent(e, reduce);
                }
                let normal = self.g.nodes[normal_exit.0 as usize].antecedents.clone();
                self.current = if normal.is_empty() { UNREACHABLE_FLOW } else { self.reduce_label(finally_label, normal, self.current) };
            }
        } else {
            self.current = self.finish_label(normal_exit);
        }
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_switch_statement(self, it);
            return;
        }
        let post = self.branch_label();
        self.visit_expression(&it.discriminant);
        let save_break = self.break_target;
        let save_pre = self.pre_switch_case_flow;
        self.break_target = Some(post);
        self.pre_switch_case_flow = Some(self.current);
        self.bind_case_block(it);
        self.add_antecedent(post, self.current);
        if !it.cases.iter().any(|c| c.test.is_none()) {
            let pre = self.pre_switch_case_flow.unwrap_or(UNREACHABLE_FLOW);
            let c = self.switch_clause(pre, it.node_id(), 0, 0);
            self.add_antecedent(post, c);
        }
        self.break_target = save_break;
        self.pre_switch_case_flow = save_pre;
        self.current = self.finish_label(post);
    }

    fn visit_labeled_statement(&mut self, it: &LabeledStatement<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_labeled_statement(self, it);
            return;
        }
        let post = self.branch_label();
        self.labels.push(ActiveLabel { name: it.label.name.to_string(), break_target: post, continue_target: None });
        self.visit_statement(&it.body);
        self.labels.pop();
        self.add_antecedent(post, self.current);
        self.current = self.finish_label(post);
    }

    // ------------------------------------------------------ expressions

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_logical_expression(self, it);
            return;
        }
        let node = it.node_id();
        let is_and = it.operator == LogicalOperator::And;
        self.bind_logical_flow(node, |b, t, f| {
            b.bind_logical_like(
                node,
                is_and,
                &|b: &mut Self, t, f| b.bind_condition(Some(&it.left), t, f),
                &|b: &mut Self, t, f| b.bind_condition(Some(&it.right), t, f),
                None,
                t,
                f,
            );
        });
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_assignment_expression(self, it);
            return;
        }
        let node = it.node_id();
        if it.operator.is_logical() {
            let is_and = it.operator == AssignmentOperator::LogicalAnd;
            self.bind_logical_flow(node, |b, t, f| {
                b.bind_logical_like(
                    node,
                    is_and,
                    &|b: &mut Self, t, f| {
                        b.with_branches(Some(t), Some(f), |b| b.visit_assignment_target(&it.left));
                        let id = it.left.node_id();
                        let c = b.condition(FlowFlags::TRUE_CONDITION, b.current, Some(id));
                        b.add_antecedent(t, c);
                        let c = b.condition(FlowFlags::FALSE_CONDITION, b.current, Some(id));
                        b.add_antecedent(f, c);
                    },
                    &|b: &mut Self, t, f| b.with_branches(Some(t), Some(f), |b| b.visit_expression(&it.right)),
                    Some(&it.left),
                    t,
                    f,
                );
            });
            return;
        }
        let is_pattern = matches!(it.left, AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_));
        if is_pattern && it.operator == AssignmentOperator::Assign {
            let save = self.in_assignment_pattern;
            if save {
                self.in_assignment_pattern = false;
                self.visit_expression(&it.right);
                self.in_assignment_pattern = true;
                self.visit_assignment_target(&it.left);
            } else {
                self.in_assignment_pattern = true;
                self.visit_assignment_target(&it.left);
                self.in_assignment_pattern = false;
                self.visit_expression(&it.right);
            }
            self.in_assignment_pattern = save;
            self.bind_assignment_target_flow(&it.left);
            return;
        }
        self.visit_assignment_target(&it.left);
        self.visit_expression(&it.right);
        self.bind_assignment_target_flow(&it.left);
        if it.operator == AssignmentOperator::Assign
            && let AssignmentTarget::ComputedMemberExpression(m) = &it.left
            && self.is_narrowable_operand(expr_id(&m.object))
        {
            self.current = self.mutation(FlowFlags::ARRAY_MUTATION, self.current, node);
        }
    }

    fn visit_sequence_expression(&mut self, it: &SequenceExpression<'a>) {
        for e in &it.expressions {
            self.visit_expression(e);
            if self.current != UNREACHABLE_FLOW {
                self.maybe_bind_call(e);
            }
        }
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_unary_expression(self, it);
            return;
        }
        match it.operator {
            UnaryOperator::LogicalNot => {
                let (t, f) = (self.true_target, self.false_target);
                self.true_target = f;
                self.false_target = t;
                self.visit_expression(&it.argument);
                self.true_target = t;
                self.false_target = f;
            }
            UnaryOperator::Delete => {
                self.visit_expression(&it.argument);
                if let Expression::StaticMemberExpression(m) = &it.argument {
                    self.bind_reference_assignment(m.node_id());
                }
            }
            _ => self.visit_expression(&it.argument),
        }
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        walk::walk_update_expression(self, it);
        if self.current != UNREACHABLE_FLOW {
            self.bind_reference_assignment(it.argument.node_id());
        }
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_conditional_expression(self, it);
            return;
        }
        let true_label = self.branch_label();
        let false_label = self.branch_label();
        let post = self.branch_label();
        let save_current = self.current;
        let save_effects = self.has_flow_effects;
        self.has_flow_effects = false;
        self.bind_condition(Some(&it.test), true_label, false_label);
        self.current = self.finish_label(true_label);
        self.visit_expression(&it.consequent);
        self.add_antecedent(post, self.current);
        self.current = self.finish_label(false_label);
        self.visit_expression(&it.alternate);
        self.add_antecedent(post, self.current);
        self.current = if self.has_flow_effects { self.finish_label(post) } else { save_current };
        self.has_flow_effects = self.has_flow_effects || save_effects;
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_call_expression(self, it);
            return;
        }
        let mut callee = &it.callee;
        while let Expression::ParenthesizedExpression(p) = callee {
            callee = &p.expression;
        }
        if matches!(callee, Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)) {
            if let Some(a) = &it.type_arguments {
                self.visit_ts_type_parameter_instantiation(a);
            }
            for a in &it.arguments {
                self.visit_argument(a);
            }
            self.visit_expression(&it.callee);
        } else {
            walk::walk_call_expression(self, it);
            if matches!(it.callee, Expression::Super(_)) {
                self.current = self.flow_call(self.current, it.node_id());
            }
        }
        self.after_call(it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        walk::walk_variable_declarator(self, it);
        if self.current == UNREACHABLE_FLOW {
            return;
        }
        let in_for = {
            let decl = self.sem.nodes().parent_id(it.node_id());
            let stmt = self.sem.nodes().parent_id(decl);
            matches!(self.kind(stmt), AstKind::ForInStatement(_) | AstKind::ForOfStatement(_))
        };
        if it.init.is_some() || in_for {
            self.bind_initialized_variable_flow(&it.id);
        }
    }

    fn visit_assignment_pattern(&mut self, it: &AssignmentPattern<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_assignment_pattern(self, it);
            return;
        }
        self.bind_initializer(&it.right);
        self.g.flow_of.insert(it.node_id(), self.current);
        self.visit_binding_pattern(&it.left);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        self.g.flow_of.insert(it.node_id(), self.current);
        walk::walk_binding_property(self, it);
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if self.current == UNREACHABLE_FLOW {
            walk::walk_formal_parameter(self, it);
            return;
        }
        for d in &it.decorators {
            self.visit_decorator(d);
        }
        if let Some(t) = &it.type_annotation {
            self.visit_ts_type_annotation(t);
        }
        if let Some(i) = &it.initializer {
            self.bind_initializer(i);
        }
        self.visit_binding_pattern(&it.pattern);
    }

    // ------------------------------------------------------- containers

    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        let node = it.node_id();
        let is_expression = !it.is_declaration() || self.is_object_literal_or_class_expression_method(node);
        let is_method = matches!(self.kind(self.sem.nodes().parent_id(node)), AstKind::MethodDefinition(_));
        let start_node = if is_method { self.is_object_literal_or_class_expression_method(node) } else { is_expression };
        if start_node {
            self.g.flow_of.insert(node, self.current);
        }
        let immediately_invoked = it.is_expression() && !it.r#async && !it.generator && self.is_immediately_invoked(node);
        let is_constructor = matches!(self.kind(self.sem.nodes().parent_id(node)), AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor);
        self.bind_function_container(node, start_node, immediately_invoked, is_constructor, |b| {
            if let Some(id) = &it.id {
                b.visit_binding_identifier(id);
            }
            if let Some(tp) = &it.type_parameters {
                b.visit_ts_type_parameter_declaration(tp);
            }
            if let Some(this) = &it.this_param {
                b.visit_ts_this_parameter(this);
            }
            b.visit_formal_parameters(&it.params);
            if let Some(r) = &it.return_type {
                b.visit_ts_type_annotation(r);
            }
            if let Some(body) = &it.body {
                b.bind_statements_functions_first(&body.statements);
            }
        });
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let node = it.node_id();
        self.g.flow_of.insert(node, self.current);
        let immediately_invoked = !it.r#async && self.is_immediately_invoked(node);
        self.bind_function_container(node, true, immediately_invoked, false, |b| {
            if let Some(tp) = &it.type_parameters {
                b.visit_ts_type_parameter_declaration(tp);
            }
            b.visit_formal_parameters(&it.params);
            if let Some(r) = &it.return_type {
                b.visit_ts_type_annotation(r);
            }
            match &it.body {
                ArrowFunctionBody::FunctionBody(body) => b.bind_statements_functions_first(&body.statements),
                other => {
                    if let Some(e) = other.as_expression() {
                        b.visit_expression(e);
                    }
                }
            }
        });
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        let node = it.node_id();
        self.bind_function_container(node, false, true, true, |b| b.bind_statements_functions_first(&it.body));
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        for d in &it.decorators {
            self.visit_decorator(d);
        }
        self.visit_property_key(&it.key);
        if let Some(t) = &it.type_annotation {
            self.visit_ts_type_annotation(t);
        }
        if let Some(v) = &it.value {
            self.bind_isolated_container(|b| b.visit_expression(v));
        }
    }

    fn visit_ts_module_block(&mut self, it: &TSModuleBlock<'a>) {
        self.bind_isolated_container(|b| b.bind_statements_functions_first(&it.body));
    }

    // A signature written in a type is a control flow container of its
    // own whose start leads nowhere, so a `typeof x` in it reads `x`
    // unnarrowed (`getContainerFlags`).

    fn visit_ts_call_signature_declaration(&mut self, it: &TSCallSignatureDeclaration<'a>) {
        self.bind_function_container(it.node_id(), false, false, false, |b| walk::walk_ts_call_signature_declaration(b, it));
    }

    fn visit_ts_construct_signature_declaration(&mut self, it: &TSConstructSignatureDeclaration<'a>) {
        self.bind_function_container(it.node_id(), false, false, false, |b| walk::walk_ts_construct_signature_declaration(b, it));
    }

    fn visit_ts_method_signature(&mut self, it: &TSMethodSignature<'a>) {
        self.bind_function_container(it.node_id(), false, false, false, |b| walk::walk_ts_method_signature(b, it));
    }

    fn visit_ts_function_type(&mut self, it: &TSFunctionType<'a>) {
        self.bind_function_container(it.node_id(), false, false, false, |b| walk::walk_ts_function_type(b, it));
    }

    fn visit_ts_constructor_type(&mut self, it: &TSConstructorType<'a>) {
        self.bind_function_container(it.node_id(), false, false, false, |b| walk::walk_ts_constructor_type(b, it));
    }
}

impl<'a> FlowBinder<'_, 'a> {
    fn bind_break_or_continue(&mut self, target: Option<FlowId>) {
        if let Some(t) = target {
            self.add_antecedent(t, self.current);
            self.current = UNREACHABLE_FLOW;
            self.has_flow_effects = true;
        }
    }

    /// `bindForInOrForOfStatement`.
    fn bind_for_in_or_of(&mut self, node: NodeId, left: &ForStatementLeft<'a>, right: &Expression<'a>, body: &Statement<'a>) {
        let l = self.loop_label();
        let pre_loop = self.set_continue_target(node, l);
        let post = self.branch_label();
        self.visit_expression(right);
        self.add_antecedent(pre_loop, self.current);
        self.current = pre_loop;
        self.add_antecedent(post, self.current);
        self.visit_for_statement_left(left);
        if let Some(t) = left.as_assignment_target() {
            self.bind_assignment_target_flow(t);
        }
        self.bind_iterative(body, post, pre_loop);
        self.add_antecedent(pre_loop, self.current);
        self.current = self.finish_label(post);
    }

    /// `bindCaseBlock` with each clause's `bindCaseOrDefaultClause`.
    fn bind_case_block(&mut self, s: &SwitchStatement<'a>) {
        let clauses = &s.cases;
        let narrowing = matches!(s.discriminant, Expression::BooleanLiteral(ref b) if b.value) || self.is_narrowing_expression(expr_id(&s.discriminant));
        let mut fallthrough = UNREACHABLE_FLOW;
        let mut i = 0;
        while i < clauses.len() {
            let clause_start = i;
            while clauses[i].consequent.is_empty() && i + 1 < clauses.len() {
                if fallthrough == UNREACHABLE_FLOW {
                    self.current = self.pre_switch_case_flow.unwrap_or(UNREACHABLE_FLOW);
                }
                self.bind_case_clause(&clauses[i]);
                i += 1;
            }
            let pre_case = self.branch_label();
            let pre = self.pre_switch_case_flow.unwrap_or(UNREACHABLE_FLOW);
            let pre_case_flow = if narrowing { self.switch_clause(pre, s.node_id(), clause_start as u32, i as u32 + 1) } else { pre };
            self.add_antecedent(pre_case, pre_case_flow);
            self.add_antecedent(pre_case, fallthrough);
            self.current = self.finish_label(pre_case);
            let clause = &clauses[i];
            self.bind_case_clause(clause);
            fallthrough = self.current;
            if !self.flags(self.current).intersects(FlowFlags::UNREACHABLE) && i != clauses.len() - 1 {
                self.g.fallthrough.insert(clause.node_id(), self.current);
            }
            i += 1;
        }
    }

    fn bind_case_clause(&mut self, c: &SwitchCase<'a>) {
        if let Some(t) = &c.test {
            let save = self.current;
            self.current = self.pre_switch_case_flow.unwrap_or(UNREACHABLE_FLOW);
            self.visit_expression(t);
            self.current = save;
        }
        for s in &c.consequent {
            self.visit_statement(s);
        }
    }
}
