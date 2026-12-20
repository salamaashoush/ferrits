//! `checkExpression`: the type of an expression where it is written, every
//! form `checkExpressionWorker` dispatches, each answer kept per node as
//! `tsc` keeps it in node links.

use std::rc::Rc;
use std::fmt::Write as _;

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use crate::checker::{Checker, UnionReduction};
use crate::facts::TypeFacts;
use crate::flow::AssignmentKind;
use crate::symbol::{Decl, FileId, SymbolFlags, SymbolId};
use crate::types::*;

/// `CheckMode`: how an expression is being checked, which decides what a
/// context sensitive part of it may assume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct CheckMode(u32);

impl CheckMode {
    pub(crate) const NORMAL: Self = Self(0);
    pub(crate) const CONTEXTUAL: Self = Self(1);
    pub(crate) const INFERENTIAL: Self = Self(2);
    pub(crate) const SKIP_CONTEXT_SENSITIVE: Self = Self(4);
    pub(crate) const SKIP_GENERIC_FUNCTIONS: Self = Self(8);

    /// `mode & bits`.
    pub(crate) fn only(self, bits: Self) -> Self {
        Self(self.0 & bits.0)
    }

    pub(crate) fn has(self, bits: Self) -> bool {
        self.0 & bits.0 != 0
    }

    /// `mode &^ bits`.
    pub(crate) fn without(self, bits: Self) -> Self {
        Self(self.0 & !bits.0)
    }
}

impl std::ops::BitOr for CheckMode {
    type Output = Self;

    fn bitor(self, o: Self) -> Self {
        Self(self.0 | o.0)
    }
}

impl<'a> Checker<'a> {
    /// `checkExpressionCached`: an expression's type, kept per node. The
    /// loop analysis under way is set aside while it is computed, so a type
    /// resting on a loop's incomplete state is never what is kept.
    pub fn check_expression_cached(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        self.check_expression_cached_ex(f, e, CheckMode::NORMAL)
    }

    /// `checkExpressionCachedEx`.
    pub(crate) fn check_expression_cached_ex(&mut self, f: FileId, e: &'a Expression<'a>, mode: CheckMode) -> TypeId {
        if mode != CheckMode::NORMAL
            || self.stores_keep_declared
            || !self.inference_context_infos.is_empty()
            || !self.contextual_binding_patterns.is_empty()
            || !self.in_check_identifier.is_empty()
            || self.contextual_infos.iter().any(|c| !c.is_cache)
        {
            return self.check_expression_ex(f, e, mode);
        }
        let key = Self::decl(f, e.node_id());
        if let Some(t) = self.node_types.get(&key) {
            return *t;
        }
        let save_stack = std::mem::take(&mut self.flow.loop_stack);
        let save_cache = self.flow.type_cache.take();
        let t = self.check_expression_ex(f, e, mode);
        self.flow.type_cache = save_cache;
        self.flow.loop_stack = save_stack;
        if t != self.silent_never {
            self.node_types.insert(key, t);
        }
        t
    }

    pub(crate) fn record(&mut self, f: FileId, node: oxc_syntax::node::NodeId, t: TypeId) {
        if self.flow.loop_stack.is_empty() {
            self.node_types.insert(Self::decl(f, node), t);
        }
    }

    /// `checkExpressionForMutableLocation`: a literal widened unless the
    /// position's contextual type asks for literals.
    pub(crate) fn check_expression_for_mutable_location(&mut self, f: FileId, e: &'a Expression<'a>, mode: CheckMode) -> TypeId {
        let t = self.check_expression_ex(f, e, mode);
        if self.is_const_context(f, e.node_id()) {
            return self.get_regular_type(t);
        }
        if matches!(e.without_parentheses(), Expression::TSAsExpression(_) | Expression::TSTypeAssertion(_)) {
            return t;
        }
        let contextual = self.get_contextual_type(f, e.node_id());
        self.widened_literal_like_for_contextual(t, contextual)
    }

    /// `getWidenedLiteralLikeTypeForContextualType`.
    pub fn widened_literal_like_for_contextual(&mut self, t: TypeId, contextual: Option<TypeId>) -> TypeId {
        if let Some(c) = contextual
            && self.is_literal_of_contextual_type(t, c)
        {
            return self.get_regular_type(t);
        }
        self.get_widened_literal_type(t)
    }

    /// `isLiteralOfContextualType`: the contextual type holds literals of the
    /// candidate's kind, or a type parameter constrained to them.
    pub(crate) fn is_literal_of_contextual_type(&mut self, candidate: TypeId, contextual: TypeId) -> bool {
        let cf = self.flags(contextual);
        if cf.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let members = self.ty(contextual).types().to_vec();
            return members.into_iter().any(|m| self.is_literal_of_contextual_type(candidate, m));
        }
        if cf.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE) {
            let c = self.base_constraint_of_type(contextual).unwrap_or(self.unknown);
            return (self.maybe_type_of_kind(c, TypeFlags::STRING) && self.maybe_type_of_kind(candidate, TypeFlags::STRING_LITERAL))
                || (self.maybe_type_of_kind(c, TypeFlags::NUMBER) && self.maybe_type_of_kind(candidate, TypeFlags::NUMBER_LITERAL))
                || (self.maybe_type_of_kind(c, TypeFlags::BIG_INT) && self.maybe_type_of_kind(candidate, TypeFlags::BIG_INT_LITERAL))
                || (self.maybe_type_of_kind(c, TypeFlags::ES_SYMBOL) && self.maybe_type_of_kind(candidate, TypeFlags::UNIQUE_ES_SYMBOL))
                || self.is_literal_of_contextual_type(candidate, c);
        }
        (cf.intersects(TypeFlags::STRING_LITERAL | TypeFlags::INDEX | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
            && self.maybe_type_of_kind(candidate, TypeFlags::STRING_LITERAL))
            || (cf.intersects(TypeFlags::NUMBER_LITERAL) && self.maybe_type_of_kind(candidate, TypeFlags::NUMBER_LITERAL))
            || (cf.intersects(TypeFlags::BIG_INT_LITERAL) && self.maybe_type_of_kind(candidate, TypeFlags::BIG_INT_LITERAL))
            || (cf.intersects(TypeFlags::BOOLEAN_LITERAL) && self.maybe_type_of_kind(candidate, TypeFlags::BOOLEAN_LITERAL))
            || (cf.intersects(TypeFlags::UNIQUE_ES_SYMBOL) && self.maybe_type_of_kind(candidate, TypeFlags::UNIQUE_ES_SYMBOL))
    }

    pub fn check_expression(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        self.check_expression_ex(f, e, CheckMode::NORMAL)
    }

    /// `checkExpressionEx`.
    pub(crate) fn check_expression_ex(&mut self, f: FileId, e: &'a Expression<'a>, mode: CheckMode) -> TypeId {
        self.instantiation_count = 0;
        self.expressions.insert(Self::decl(f, e.node_id()), e);
        let uninstantiated = self.check_expression_worker(f, e, mode);
        self.instantiate_type_with_single_generic_call_signature(f, e, uninstantiated, mode)
    }

    /// `checkExpressionWorker`.
    fn check_expression_worker(&mut self, f: FileId, e: &'a Expression<'a>, mode: CheckMode) -> TypeId {
        match e {
            Expression::StringLiteral(s) => self.fresh_literal(Literal::Str(s.value.to_string())),
            Expression::NumericLiteral(n) => self.fresh_literal(Literal::num(n.value)),
            Expression::BigIntLiteral(b) => self.fresh_literal(Literal::BigInt(bigint_text(b.value.as_str()))),
            Expression::BooleanLiteral(b) => if b.value { self.true_fresh } else { self.false_fresh },
            Expression::NullLiteral(_) => self.null,
            Expression::RegExpLiteral(_) => self.global_type("RegExp").unwrap_or(self.error),
            Expression::TemplateLiteral(t) if t.expressions.is_empty() => self.fresh_literal(Literal::Str(template_text(t))),
            Expression::TemplateLiteral(t) => self.check_template_expression(f, e, t),
            // `checkTaggedTemplateExpression`.
            Expression::TaggedTemplateExpression(t) => {
                let signature = self.get_resolved_signature(f, t.node_id(), mode);
                if signature == self.resolving_signature {
                    return self.silent_never;
                }
                self.return_type_of_signature(signature)
            }
            Expression::ParenthesizedExpression(p) => self.check_expression_ex(f, &p.expression, mode),
            Expression::Identifier(id) => self.check_identifier(f, id, mode),
            Expression::ThisExpression(t) => self.check_this_type(f, t.node_id()),
            Expression::Super(s) => self.check_super(f, s.node_id()),
            Expression::UnaryExpression(u) => self.check_unary(f, u),
            Expression::UpdateExpression(u) => {
                let t = self.check_simple_assignment_target(f, &u.argument);
                if t == self.silent_never {
                    return t;
                }
                self.check_non_null_type(t);
                self.get_unary_result_type(t)
            }
            Expression::BinaryExpression(b) => self.check_binary(f, b, mode),
            Expression::LogicalExpression(l) => self.check_logical(f, l, mode),
            Expression::AssignmentExpression(a) => self.check_assignment(f, a, mode),
            Expression::ConditionalExpression(c) => {
                self.check_expression_ex(f, &c.test, mode);
                let t1 = self.check_expression_ex(f, &c.consequent, mode);
                let t2 = self.check_expression_ex(f, &c.alternate, mode);
                self.get_union_type_ex(&[t1, t2], UnionReduction::Subtype, None, None)
            }
            Expression::SequenceExpression(s) => {
                let mut last = self.undefined;
                for x in &s.expressions {
                    last = self.check_expression_ex(f, x, mode);
                }
                last
            }
            Expression::ArrayExpression(a) => self.check_array_literal(f, a, mode),
            Expression::ObjectExpression(o) => self.check_object_literal(f, o, mode),
            Expression::StaticMemberExpression(m) if self.is_optional_chain(f, e.node_id()) => {
                self.check_member_chain(f, &m.object, e.node_id(), crate::chain::ChainAccess::Property(m.property.name.to_string(), m.property.node_id()), mode)
            }
            Expression::PrivateFieldExpression(m) if self.is_optional_chain(f, e.node_id()) => {
                self.check_member_chain(f, &m.object, e.node_id(), crate::chain::ChainAccess::Property(format!("#{}", m.field.name), m.field.node_id()), mode)
            }
            Expression::ComputedMemberExpression(m) if self.is_optional_chain(f, e.node_id()) => {
                self.check_member_chain(f, &m.object, e.node_id(), crate::chain::ChainAccess::Element(&m.expression), mode)
            }
            Expression::TSNonNullExpression(n) if self.is_optional_chain(f, e.node_id()) => self.check_non_null_chain(f, n),
            Expression::StaticMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let t = self.check_property_access(f, object, m.property.name.as_str(), e.node_id(), mode);
                self.record(f, m.property.node_id(), t);
                t
            }
            Expression::PrivateFieldExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let name = format!("#{}", m.field.name);
                let t = self.check_property_access(f, object, &name, e.node_id(), mode);
                self.record(f, m.field.node_id(), t);
                t
            }
            Expression::ComputedMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                self.check_element_access(f, object, &m.expression, e.node_id(), mode)
            }
            Expression::ChainExpression(c) => self.check_chain(f, c, mode),
            Expression::CallExpression(c) => self.check_call_expression(f, c, mode),
            Expression::NewExpression(n) => self.check_new_expression(f, n, mode),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                let d = Self::decl(f, e.node_id());
                self.check_function_expression(d, mode)
            }
            Expression::ClassExpression(c) => {
                self.check_class(f, c);
                let sym = self.symbols.declared.get(&Self::decl(f, c.node_id())).copied();
                self.create_anonymous_type(sym, None)
            }
            Expression::TSAsExpression(a) => self.check_assertion(f, &a.expression, &a.type_annotation, mode),
            Expression::TSTypeAssertion(a) => self.check_assertion(f, &a.expression, &a.type_annotation, mode),
            Expression::TSSatisfiesExpression(s) => {
                let t = self.check_expression(f, &s.expression);
                let target = self.get_type_from_type_node(f, &s.type_annotation);
                if target == self.error { target } else { t }
            }
            Expression::TSNonNullExpression(n) => {
                let t = self.check_expression(f, &n.expression);
                self.get_non_nullable_type(t)
            }
            Expression::TSInstantiationExpression(i) => {
                let t = self.check_expression(f, &i.expression);
                let args: Vec<TypeId> = i.type_arguments.params.iter().map(|x| self.get_type_from_type_node(f, x)).collect();
                self.instantiate_type_with_type_arguments(t, &args)
            }
            Expression::AwaitExpression(a) => {
                let t = self.check_expression(f, &a.argument);
                self.get_awaited_type(t)
            }
            Expression::YieldExpression(y) => self.check_yield_expression(f, y),
            // `checkImportCallExpression`: a promise of the module the
            // specifier names, where it is a literal the host resolved.
            Expression::ImportExpression(i) => {
                self.check_expression(f, &i.source);
                let module = match &i.source {
                    Expression::StringLiteral(s) => self.module_symbol(f, s.value.as_str()).map(|m| self.get_type_of_symbol(m)),
                    _ => None,
                };
                let promise = self.global_symbol("Promise");
                match promise {
                    Some(p) => self.type_reference_to_symbol(p, vec![module.unwrap_or(self.any)]),
                    None => self.any,
                }
            }
            Expression::ImportMeta(_) => self.global_type("ImportMeta").unwrap_or(self.any),
            Expression::NewTarget(_) => self.any,
            _ => self.any,
        }
    }

    /// `checkTemplateExpression`: a placeholder that cannot sit in a
    /// template literal type is `string`; the whole is its value where it
    /// evaluates, a template literal type where a literal is wanted, and
    /// `string` otherwise.
    fn check_template_expression(&mut self, f: FileId, e: &'a Expression<'a>, t: &'a TemplateLiteral<'a>) -> TypeId {
        let constraint = self.template_constraint_type();
        let mut types = Vec::with_capacity(t.expressions.len());
        for x in &t.expressions {
            let xt = self.check_expression(f, x);
            types.push(if self.is_type_assignable_to(xt, constraint) { xt } else { self.string });
        }
        let parent = self.nparent(f, e.node_id());
        if !matches!(self.sem(f).nodes().kind(parent), AstKind::TaggedTemplateExpression(_))
            && let Some(Literal::Str(text)) = self.evaluate(f, e, Some(Self::decl(f, e.node_id())))
        {
            return self.fresh_literal(Literal::Str(text));
        }
        let contextual = self.get_contextual_type(f, e.node_id()).unwrap_or(self.unknown);
        if self.is_const_context(f, e.node_id()) || self.is_template_literal_context(f, e.node_id()) || self.some_type(contextual, |c, t| c.is_template_literal_contextual_type(t)) {
            let texts: Vec<String> = t.quasis.iter().map(|q| q.value.cooked.as_ref().map_or_else(|| q.value.raw.to_string(), ToString::to_string)).collect();
            return self.get_template_literal_type(texts, types);
        }
        self.string
    }

    /// `templateConstraintType`.
    fn template_constraint_type(&mut self) -> TypeId {
        self.get_union_type(&[self.string, self.number, self.boolean, self.bigint, self.null, self.undefined])
    }

    /// `isTemplateLiteralContext`: the key of an element access, through
    /// parentheses.
    fn is_template_literal_context(&self, f: FileId, node: oxc_syntax::node::NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let parent = nodes.parent_id(node);
        match nodes.kind(parent) {
            AstKind::ParenthesizedExpression(_) => self.is_template_literal_context(f, parent),
            AstKind::ComputedMemberExpression(m) => m.expression.node_id() == node,
            _ => false,
        }
    }

    /// `isTemplateLiteralContextualType`.
    fn is_template_literal_contextual_type(&mut self, t: TypeId) -> bool {
        let flags = self.flags(t);
        if flags.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL) {
            return true;
        }
        if flags.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE) {
            let c = self.base_constraint_of_type(t).unwrap_or(self.unknown);
            return self.maybe_type_of_kind(c, TypeFlags::STRING_LIKE);
        }
        false
    }

    /// `checkAssertion`: the asserted type, or under `as const` the
    /// expression's own type made regular.
    fn check_assertion(&mut self, f: FileId, e: &'a Expression<'a>, type_node: &'a TSType<'a>, mode: CheckMode) -> TypeId {
        let t = self.check_expression_ex(f, e, mode);
        if is_const_reference(type_node) {
            return self.get_regular_type(t);
        }
        self.get_type_from_type_node(f, type_node)
    }

    /// `getUnaryResultType`.
    fn get_unary_result_type(&mut self, t: TypeId) -> TypeId {
        if self.maybe_type_of_kind(t, TypeFlags::BIG_INT_LIKE) {
            if self.is_type_assignable_to_kind(t, TypeFlags::ANY_OR_UNKNOWN, false) || self.maybe_type_of_kind(t, TypeFlags::NUMBER_LIKE) {
                return self.get_union_type(&[self.number, self.bigint]);
            }
            return self.bigint;
        }
        self.number
    }

    fn fresh_literal(&mut self, v: Literal) -> TypeId {
        let t = self.get_literal_type(v);
        self.get_fresh_literal(t)
    }

    // ------------------------------------------------------- identifiers

    /// `checkIdentifier`: a variable, parameter or import read through the
    /// flow of the position it is read at.
    pub(crate) fn check_identifier(&mut self, f: FileId, id: &'a IdentifierReference<'a>, mode: CheckMode) -> TypeId {
        let Some(symbol) = self.resolve_reference(f, id) else {
            if id.name == "undefined" {
                return self.undefined;
            }
            return self.error;
        };
        if id.name == "undefined" && self.symbols.globals.get("undefined") == Some(&symbol) {
            return self.undefined;
        }
        let flags = self.symbols.get(symbol).flags;
        let is_alias = flags.intersects(SymbolFlags::ALIAS);
        let node = id.node_id();
        if !self.contextual_binding_patterns.is_empty() && self.is_reference_into_contextual_binding_pattern(f, node, symbol) {
            return self.non_inferrable_any;
        }
        let target = self.resolve_alias(symbol);
        let t = self.get_narrowed_type_of_symbol(f, target, node);
        let assignment_kind = self.assignment_target_kind(f, node);
        // Only a mutable variable may be assigned; anything else is an error
        // whose type is the error type.
        if assignment_kind != AssignmentKind::None && (!flags.intersects(SymbolFlags::VARIABLE) || self.is_readonly_symbol(symbol)) {
            return self.error;
        }
        let immediate = self.symbols.get(symbol).value_declaration;
        let declaration = if flags.intersects(SymbolFlags::VARIABLE) || self.is_parameter(symbol) {
            if assignment_kind == crate::flow::AssignmentKind::Definite {
                return t;
            }
            immediate
        } else if is_alias {
            self.symbols.get(symbol).declarations.first().copied()
        } else {
            return t;
        };
        let Some(declaration) = declaration else { return t };
        let t = self.get_narrowable_type_for_reference(t, f, node, mode);
        let start = self.identifier_flow_start(f, node, symbol, declaration, immediate, t);
        let (initial, flow_container, assume_initialized, automatic, automatic_in_non_null) =
            (start.initial, start.container, start.assume_initialized, start.automatic, start.automatic_in_non_null);
        let mut flow_type = self.get_flow_type_of_reference(f, node, t, Some(initial), flow_container);
        if automatic_in_non_null {
            flow_type = self.get_non_nullable_type(flow_type);
        }
        if automatic && !self.is_evolving_array_operation_target(f, node) {
            if flow_type == self.auto_type || flow_type == self.auto_array_type {
                return self.convert_auto_to_any(flow_type);
            }
        } else if !assume_initialized && !self.contains_undefined_type(t) && self.contains_undefined_type(flow_type) {
            self.error_at(f, id.span, format!("Variable '{}' is used before being assigned.", id.name));
            return t;
        }
        if assignment_kind != crate::flow::AssignmentKind::None {
            return self.base_type_of_literal(flow_type);
        }
        flow_type
    }

    /// Where a reference to a variable starts its flow and what the variable
    /// holds there: the container a closure's read of a variable assigned no
    /// later stretches out to, and the initial type (`checkIdentifier`).
    pub(crate) fn identifier_flow_start(
        &mut self,
        f: FileId,
        node: NodeId,
        symbol: crate::symbol::SymbolId,
        declaration: crate::symbol::Decl,
        immediate: Option<crate::symbol::Decl>,
        t: TypeId,
    ) -> IdentifierFlowStart {
        let is_alias = self.symbols.get(symbol).flags.intersects(SymbolFlags::ALIAS);
        let is_parameter = self.is_parameter(symbol);
        let declaration_container = if declaration.file == f { self.control_flow_container(f, declaration.node) } else { None };
        let mut flow_container = self.control_flow_container(f, node);
        let is_outer = declaration.file != f || flow_container != declaration_container;
        let automatic = t == self.auto_type || t == self.auto_array_type;
        let parent = self.nparent(f, node);
        let in_non_null = matches!(self.sem(f).nodes().kind(parent), AstKind::TSNonNullExpression(_));
        let automatic_in_non_null = automatic && in_non_null;
        while let Some(c) = flow_container {
            if declaration.file == f && Some(c) == declaration_container {
                break;
            }
            if !self.is_function_expression_or_arrow_or_literal_method(f, c) {
                break;
            }
            let extend = (self.is_constant_variable(symbol) && t != self.auto_array_type)
                || (self.is_parameter_or_mutable_local_variable(symbol) && self.is_past_last_assignment(symbol, f, node));
            if !extend {
                break;
            }
            flow_container = self.control_flow_container(f, c);
        }
        let never_initialized = immediate.is_some_and(|d| self.is_never_initialized(d)) && !self.is_symbol_assigned_definitely(symbol);
        let assume_initialized = is_parameter
            || is_alias
            || (is_outer && !never_initialized)
            || (!automatic && (self.flags(t).intersects(TypeFlags::ANY_OR_UNKNOWN | TypeFlags::VOID) || self.is_in_type_query_or_type_node(f, node)))
            || in_non_null
            || self.has_definite_assignment_assertion(declaration)
            || self.is_ambient_declaration(declaration);
        let initial = if automatic_in_non_null {
            self.undefined
        } else if assume_initialized && is_parameter {
            self.remove_optionality_from_declared_type(t, declaration)
        } else if assume_initialized {
            t
        } else if automatic {
            self.undefined
        } else {
            self.get_union_type(&[t, self.undefined])
        };
        IdentifierFlowStart { initial, container: flow_container, assume_initialized, automatic, automatic_in_non_null }
    }

    fn is_parameter(&self, sym: crate::symbol::SymbolId) -> bool {
        self.symbols
            .get(sym)
            .value_declaration
            .is_some_and(|d| matches!(self.kind(d), AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_)))
    }

    /// A `let` with no initializer, no `!` and no loop to assign it.
    fn is_never_initialized(&self, d: Decl) -> bool {
        let AstKind::VariableDeclarator(v) = self.kind(d) else { return false };
        if !matches!(v.id, BindingPattern::BindingIdentifier(_)) || v.init.is_some() || v.definite {
            return false;
        }
        let nodes = self.sem(d.file).nodes();
        let stmt = nodes.parent_id(nodes.parent_id(d.node));
        if matches!(nodes.kind(stmt), AstKind::ForInStatement(_) | AstKind::ForOfStatement(_)) {
            return false;
        }
        self.is_mutable_local_variable_declaration(d)
    }

    fn has_definite_assignment_assertion(&self, d: Decl) -> bool {
        matches!(self.kind(d), AstKind::VariableDeclarator(v) if v.definite)
    }

    /// A declaration in a `.d.ts` file or under `declare`.
    pub(crate) fn is_ambient_declaration(&self, d: Decl) -> bool {
        if self.files[d.file as usize].name.ends_with(".d.ts") {
            return true;
        }
        let nodes = self.sem(d.file).nodes();
        nodes.ancestor_ids(d.node).any(|a| match nodes.kind(a) {
            AstKind::VariableDeclaration(v) => v.declare,
            AstKind::TSNamespaceDeclaration(m) => m.declare,
            AstKind::TSExternalModuleDeclaration(m) => m.declare,
            AstKind::TSGlobalDeclaration(_) => true,
            _ => false,
        })
    }

    /// `IsInTypeQuery` or `isInAmbientOrTypeNode`.
    fn is_in_type_query_or_type_node(&self, f: FileId, node: oxc_syntax::node::NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        nodes.ancestor_ids(node).any(|a| {
            matches!(
                nodes.kind(a),
                AstKind::TSTypeQuery(_) | AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_) | AstKind::TSTypeLiteral(_)
            )
        })
    }

    /// `removeOptionalityFromDeclaredType`: a parameter with an initializer
    /// that cannot be `undefined` is not `undefined` where it is read.
    fn remove_optionality_from_declared_type(&mut self, t: TypeId, d: Decl) -> TypeId {
        let AstKind::FormalParameter(p) = self.kind(d) else { return t };
        // A name bound inside the parameter's pattern is declared by the
        // parameter here, where `tsc` declares it by its binding element:
        // the default stands for the whole argument, and `{ n }` of an
        // optional `n` is still `undefined` where the default omits it.
        if !matches!(p.pattern, BindingPattern::BindingIdentifier(_)) {
            return t;
        }
        let Some(init) = &p.initializer else { return t };
        if !self.has_type_facts(t, TypeFacts::IS_UNDEFINED) {
            return t;
        }
        let contains_undefined = match self.flow.initializer_is_undefined.get(&d) {
            Some(Some(v)) => *v,
            // An initializer that reads its own parameter is circular, which
            // `tsc` answers as containing `undefined`.
            Some(None) => true,
            None => {
                self.flow.initializer_is_undefined.insert(d, None);
                let it = self.check_expression_cached(d.file, init);
                let v = self.has_type_facts(it, TypeFacts::IS_UNDEFINED);
                self.flow.initializer_is_undefined.insert(d, Some(v));
                v
            }
        };
        if contains_undefined {
            return t;
        }
        self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED)
    }

    pub(crate) fn contains_undefined_type(&self, t: TypeId) -> bool {
        let t = if self.flags(t).intersects(TypeFlags::UNION) { self.ty(t).types()[0] } else { t };
        self.flags(t).intersects(TypeFlags::UNDEFINED)
    }

    // -------------------------------------------------------------- this

    /// `checkSuperExpression`, its diagnostics aside: the base type with
    /// the class's `this` in an instance member, the base constructor in a
    /// static one or a `super(...)` call, `any` in an object literal and the
    /// error type where `super` cannot be.
    fn check_super(&mut self, f: FileId, node: NodeId) -> TypeId {
        let nodes = self.sem(f).nodes();
        let parent = nodes.parent_id(node);
        let is_call = matches!(nodes.kind(parent), AstKind::CallExpression(c) if c.callee.node_id() == node);
        let immediate = self.super_container(f, node);
        let mut container = immediate;
        if !is_call {
            while let Some(c) = container
                && matches!(nodes.kind(c), AstKind::ArrowFunctionExpression(_))
            {
                container = self.super_container(f, c);
            }
        }
        let Some(container) = container else { return self.error };
        let kind = nodes.kind(container);
        let is_constructor = matches!(kind, AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor);
        let is_static = match kind {
            AstKind::MethodDefinition(m) => m.r#static,
            AstKind::PropertyDefinition(p) => p.r#static,
            AstKind::AccessorProperty(p) => p.r#static,
            AstKind::StaticBlock(_) => true,
            _ => false,
        };
        let member_of_class = matches!(nodes.parent_kind(container), AstKind::ClassBody(_));
        let member_of_object = matches!(nodes.parent_kind(container), AstKind::ObjectExpression(_));
        let legal = if is_call {
            is_constructor
        } else if member_of_class {
            matches!(kind, AstKind::MethodDefinition(_) | AstKind::PropertyDefinition(_) | AstKind::AccessorProperty(_) | AstKind::StaticBlock(_))
        } else {
            member_of_object
        };
        if !legal {
            return self.error;
        }
        if member_of_object {
            return self.any;
        }
        let class = nodes.parent_id(nodes.parent_id(container));
        let AstKind::Class(c) = nodes.kind(class) else { return self.error };
        let Some(heritage) = &c.heritage else { return self.error };
        if matches!(heritage.expression.without_parentheses(), Expression::NullLiteral(_)) {
            return if is_call { self.error } else { self.null };
        }
        let Some(sym) = self.symbols.declared.get(&Self::decl(f, class)).copied() else { return self.error };
        let class_type = self.get_declared_type_of_symbol(sym);
        let Some(base) = self.get_base_types(class_type).first().copied() else { return self.error };
        if is_constructor && nodes.ancestor_kinds(node).any(|k| matches!(k, AstKind::FormalParameters(_))) {
            return self.error;
        }
        if is_static || is_call {
            return self.get_base_constructor_type_of_class(class_type);
        }
        let this = match &self.ty(class_type).data {
            TypeData::Object(ObjectKind::Interface { this_type, .. }) => *this_type,
            _ => None,
        };
        self.get_type_with_this_argument(base, this)
    }

    /// `getSuperContainer` stopping on functions, with a method's function
    /// answered as the member it is the body of.
    fn super_container(&self, f: FileId, node: NodeId) -> Option<NodeId> {
        let nodes = self.sem(f).nodes();
        let mut child = node;
        let mut skip_to: Option<NodeId> = None;
        for anc in nodes.ancestor_ids(node) {
            if let Some(target) = skip_to {
                child = anc;
                if anc != target {
                    continue;
                }
                skip_to = None;
                continue;
            }
            let kind = nodes.kind(anc);
            if crate::this_type::is_computed_key_of(&kind, child) {
                // A computed name is outside its member and its class.
                skip_to = Some(nodes.parent_id(nodes.parent_id(anc)));
                child = anc;
                continue;
            }
            match kind {
                AstKind::Function(_) => {
                    let member = nodes.parent_id(anc);
                    return Some(match nodes.kind(member) {
                        AstKind::MethodDefinition(_) => member,
                        AstKind::ObjectProperty(p) if p.method || p.kind != PropertyKind::Init => member,
                        _ => anc,
                    });
                }
                AstKind::ArrowFunctionExpression(_)
                | AstKind::PropertyDefinition(_)
                | AstKind::AccessorProperty(_)
                | AstKind::StaticBlock(_)
                | AstKind::TSPropertySignature(_)
                | AstKind::TSMethodSignature(_) => return Some(anc),
                _ => {}
            }
            child = anc;
        }
        None
    }

    // ------------------------------------------------------------ unary

    /// `checkPrefixUnaryExpression`, and `typeof`, `void` and `delete`,
    /// which are their own nodes in `tsc`.
    fn check_unary(&mut self, f: FileId, u: &'a UnaryExpression<'a>) -> TypeId {
        let operand = self.check_expression(f, &u.argument);
        match u.operator {
            UnaryOperator::Typeof => return self.typeof_type(),
            UnaryOperator::Void => return self.undefined,
            UnaryOperator::Delete => return self.boolean,
            _ => {}
        }
        if operand == self.silent_never {
            return operand;
        }
        match (&u.argument, u.operator) {
            (Expression::NumericLiteral(n), UnaryOperator::UnaryNegation) => return self.fresh_literal(Literal::num(-n.value)),
            (Expression::NumericLiteral(n), UnaryOperator::UnaryPlus) => return self.fresh_literal(Literal::num(n.value)),
            (Expression::BigIntLiteral(b), UnaryOperator::UnaryNegation) => {
                let digits = bigint_text(b.value.as_str());
                let text = if digits == "0" { digits } else { format!("-{digits}") };
                return self.fresh_literal(Literal::BigInt(text));
            }
            _ => {}
        }
        match u.operator {
            UnaryOperator::UnaryPlus => {
                self.check_non_null_type(operand);
                self.number
            }
            UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot => {
                self.check_non_null_type(operand);
                self.get_unary_result_type(operand)
            }
            UnaryOperator::LogicalNot => {
                let facts = self.get_type_facts(operand, TypeFacts::TRUTHY | TypeFacts::FALSY);
                if facts == TypeFacts::TRUTHY {
                    self.false_fresh
                } else if facts == TypeFacts::FALSY {
                    self.true_fresh
                } else {
                    self.boolean
                }
            }
            _ => self.error,
        }
    }

    /// `typeofType`: every word `typeof` answers.
    fn typeof_type(&mut self) -> TypeId {
        let words = ["bigint", "boolean", "function", "number", "object", "string", "symbol", "undefined"];
        let types: Vec<TypeId> = words.iter().map(|w| self.get_literal_type(Literal::Str((*w).to_string()))).collect();
        self.get_union_type(&types)
    }

    pub fn maybe_type_of_kind(&self, t: TypeId, kind: TypeFlags) -> bool {
        let f = self.flags(t);
        if f.intersects(kind) {
            return true;
        }
        if f.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return self.ty(t).types().iter().any(|m| self.maybe_type_of_kind(*m, kind));
        }
        false
    }

    /// `isTypeAssignableToKind`.
    pub fn is_type_assignable_to_kind(&mut self, t: TypeId, kind: TypeFlags, strict: bool) -> bool {
        let f = self.flags(t);
        if f.intersects(kind) {
            return true;
        }
        if strict && f.intersects(TypeFlags::ANY_OR_UNKNOWN | TypeFlags::VOID | TypeFlags::UNDEFINED | TypeFlags::NULL) {
            return false;
        }
        (kind.intersects(TypeFlags::NUMBER_LIKE) && self.is_type_assignable_to(t, self.number))
            || (kind.intersects(TypeFlags::BIG_INT_LIKE) && self.is_type_assignable_to(t, self.bigint))
            || (kind.intersects(TypeFlags::STRING_LIKE) && self.is_type_assignable_to(t, self.string))
            || (kind.intersects(TypeFlags::BOOLEAN_LIKE) && self.is_type_assignable_to(t, self.boolean))
            || (kind.intersects(TypeFlags::VOID) && self.is_type_assignable_to(t, self.void))
            || (kind.intersects(TypeFlags::NEVER) && self.is_type_assignable_to(t, self.never))
            || (kind.intersects(TypeFlags::NULL) && self.is_type_assignable_to(t, self.null))
            || (kind.intersects(TypeFlags::UNDEFINED) && self.is_type_assignable_to(t, self.undefined))
            || (kind.intersects(TypeFlags::ES_SYMBOL) && self.is_type_assignable_to(t, self.es_symbol))
            || (kind.intersects(TypeFlags::NON_PRIMITIVE) && self.is_type_assignable_to(t, self.non_primitive))
    }

    // ----------------------------------------------------------- binary

    fn check_binary(&mut self, f: FileId, b: &'a BinaryExpression<'a>, mode: CheckMode) -> TypeId {
        let left = self.check_expression_ex(f, &b.left, mode);
        let right = self.check_expression_ex(f, &b.right, mode);
        if b.operator == BinaryOperator::Instanceof {
            return self.check_instanceof_expression(f, b, left, right, mode);
        }
        self.binary_result(b.operator, left, right)
    }

    /// `checkInstanceOfExpression`: a right side with a
    /// `[Symbol.hasInstance]` method is checked as a call of it.
    fn check_instanceof_expression(&mut self, f: FileId, b: &'a BinaryExpression<'a>, left: TypeId, right: TypeId, mode: CheckMode) -> TypeId {
        if left == self.silent_never || right == self.silent_never {
            return self.silent_never;
        }
        let signature = self.get_resolved_signature(f, b.node_id(), mode);
        if signature == self.resolving_signature {
            return self.silent_never;
        }
        self.boolean
    }

    /// `getSymbolHasInstanceMethodOfObjectType`.
    pub(crate) fn has_instance_method_of_object_type(&mut self, t: TypeId) -> Option<TypeId> {
        let name = self.property_name_for_known_symbol_name("hasInstance");
        if !self.all_types_assignable_to_kind(t, TypeFlags::NON_PRIMITIVE) {
            return None;
        }
        let p = self.get_property_of_type(t, &name)?;
        let pt = self.get_type_of_symbol(p);
        (!self.get_signatures_of_type(pt, false).is_empty()).then_some(pt)
    }

    /// `checkBinaryLikeExpression`'s result for an arithmetic, comparison,
    /// equality or relational operator.
    fn binary_result(&mut self, op: BinaryOperator, left: TypeId, right: TypeId) -> TypeId {
        use BinaryOperator as B;
        match op {
            B::Addition => {
                let (l, r) = if !self.is_type_assignable_to_kind(left, TypeFlags::STRING_LIKE, false)
                    && !self.is_type_assignable_to_kind(right, TypeFlags::STRING_LIKE, false)
                {
                    (self.get_non_nullable_type(left), self.get_non_nullable_type(right))
                } else {
                    (left, right)
                };
                if self.is_type_assignable_to_kind(l, TypeFlags::NUMBER_LIKE, true) && self.is_type_assignable_to_kind(r, TypeFlags::NUMBER_LIKE, true) {
                    self.number
                } else if self.is_type_assignable_to_kind(l, TypeFlags::BIG_INT_LIKE, true)
                    && self.is_type_assignable_to_kind(r, TypeFlags::BIG_INT_LIKE, true)
                {
                    self.bigint
                } else if self.is_type_assignable_to_kind(l, TypeFlags::STRING_LIKE, true)
                    || self.is_type_assignable_to_kind(r, TypeFlags::STRING_LIKE, true)
                {
                    self.string
                } else if self.flags(l).intersects(TypeFlags::ANY) || self.flags(r).intersects(TypeFlags::ANY) {
                    if l == self.error || r == self.error { self.error } else { self.any }
                } else {
                    self.any
                }
            }
            B::Subtraction | B::Multiplication | B::Division | B::Remainder | B::Exponential | B::ShiftLeft
            | B::ShiftRight | B::ShiftRightZeroFill | B::BitwiseOR | B::BitwiseXOR | B::BitwiseAnd => {
                let l = self.get_non_nullable_type(left);
                let r = self.get_non_nullable_type(right);
                let any_like = |c: &mut Self, t: TypeId| c.is_type_assignable_to_kind(t, TypeFlags::ANY_OR_UNKNOWN, false);
                if (any_like(self, l) && any_like(self, r))
                    || (!self.maybe_type_of_kind(l, TypeFlags::BIG_INT_LIKE) && !self.maybe_type_of_kind(r, TypeFlags::BIG_INT_LIKE))
                {
                    self.number
                } else if self.is_type_assignable_to_kind(l, TypeFlags::BIG_INT_LIKE, false) && self.is_type_assignable_to_kind(r, TypeFlags::BIG_INT_LIKE, false) {
                    self.bigint
                } else {
                    self.error
                }
            }
            B::LessThan | B::GreaterThan | B::LessEqualThan | B::GreaterEqualThan | B::Equality | B::Inequality
            | B::StrictEquality | B::StrictInequality | B::Instanceof | B::In => self.boolean,
        }
    }

    fn check_logical(&mut self, f: FileId, l: &'a LogicalExpression<'a>, mode: CheckMode) -> TypeId {
        let left = self.check_expression_ex(f, &l.left, mode);
        let right = self.check_expression_ex(f, &l.right, mode);
        self.logical_result(l.operator, left, right)
    }

    fn logical_result(&mut self, op: LogicalOperator, left: TypeId, right: TypeId) -> TypeId {
        match op {
            LogicalOperator::And => {
                if self.has_type_facts(left, TypeFacts::TRUTHY) {
                    let falsy = self.extract_definitely_falsy_types(left);
                    self.get_union_type(&[falsy, right])
                } else {
                    left
                }
            }
            LogicalOperator::Or => {
                if self.has_type_facts(left, TypeFacts::FALSY) {
                    let truthy = self.remove_definitely_falsy_types(left);
                    let truthy = self.get_non_nullable_type(truthy);
                    self.get_union_type_ex(&[truthy, right], UnionReduction::Subtype, None, None)
                } else {
                    left
                }
            }
            LogicalOperator::Coalesce => {
                if self.has_type_facts(left, TypeFacts::EQ_UNDEFINED_OR_NULL) {
                    let present = self.get_non_nullable_type(left);
                    self.get_union_type_ex(&[present, right], UnionReduction::Subtype, None, None)
                } else {
                    left
                }
            }
        }
    }

    fn check_assignment(&mut self, f: FileId, a: &'a AssignmentExpression<'a>, mode: CheckMode) -> TypeId {
        if a.operator == AssignmentOperator::Assign
            && matches!(a.left, AssignmentTarget::ObjectAssignmentTarget(_) | AssignmentTarget::ArrayAssignmentTarget(_))
        {
            let right = self.check_expression_ex(f, &a.right, mode);
            return self.check_destructuring_assignment(f, &a.left, right);
        }
        let left = self.check_assignment_target(f, &a.left);
        let right = self.check_expression_ex(f, &a.right, mode);
        match a.operator {
            AssignmentOperator::Assign => right,
            AssignmentOperator::LogicalAnd => self.logical_result(LogicalOperator::And, left, right),
            AssignmentOperator::LogicalOr => self.logical_result(LogicalOperator::Or, left, right),
            AssignmentOperator::LogicalNullish => self.logical_result(LogicalOperator::Coalesce, left, right),
            other => match other.to_binary_operator() {
                Some(op) => self.binary_result(op, left, right),
                None => right,
            },
        }
    }

    /// The type an assignment target holds before the store: what a read of
    /// it would give, recorded for its node.
    pub(crate) fn check_assignment_target(&mut self, f: FileId, t: &'a AssignmentTarget<'a>) -> TypeId {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                let ty = self.check_identifier(f, id, CheckMode::NORMAL);
                self.record(f, id.node_id(), ty);
                ty
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let ty = self.check_property_access(f, object, m.property.name.as_str(), m.node_id(), CheckMode::NORMAL);
                self.record(f, m.node_id(), ty);
                self.record(f, m.property.node_id(), ty);
                ty
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let ty = self.check_element_access(f, object, &m.expression, m.node_id(), CheckMode::NORMAL);
                self.record(f, m.node_id(), ty);
                ty
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let name = format!("#{}", m.field.name);
                let ty = self.check_property_access(f, object, &name, m.node_id(), CheckMode::NORMAL);
                self.record(f, m.node_id(), ty);
                ty
            }
            AssignmentTarget::TSNonNullExpression(n) => self.check_assignment_target_expr(f, &n.expression),
            AssignmentTarget::TSAsExpression(a) => self.check_assignment_target_expr(f, &a.expression),
            AssignmentTarget::TSSatisfiesExpression(a) => self.check_assignment_target_expr(f, &a.expression),
            AssignmentTarget::TSTypeAssertion(a) => self.check_assignment_target_expr(f, &a.expression),
            AssignmentTarget::ObjectAssignmentTarget(o) => self.pattern_literal_type(f, o.node_id()),
            AssignmentTarget::ArrayAssignmentTarget(a) => self.pattern_literal_type(f, a.node_id()),
        }
    }

    fn check_assignment_target_expr(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        self.check_expression(f, e)
    }

    fn check_simple_assignment_target(&mut self, f: FileId, t: &'a SimpleAssignmentTarget<'a>) -> TypeId {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                let ty = self.check_identifier(f, id, CheckMode::NORMAL);
                self.record(f, id.node_id(), ty);
                ty
            }
            SimpleAssignmentTarget::TSAsExpression(a) => self.check_expression(f, &a.expression),
            SimpleAssignmentTarget::TSSatisfiesExpression(a) => self.check_expression(f, &a.expression),
            SimpleAssignmentTarget::TSNonNullExpression(a) => self.check_expression(f, &a.expression),
            SimpleAssignmentTarget::TSTypeAssertion(a) => self.check_expression(f, &a.expression),
            other => match other.as_member_expression() {
                Some(MemberExpression::StaticMemberExpression(m)) => {
                    let object = self.check_non_null_expression(f, &m.object);
                    let ty = self.check_property_access(f, object, m.property.name.as_str(), m.node_id(), CheckMode::NORMAL);
                    self.record(f, m.node_id(), ty);
                    self.record(f, m.property.node_id(), ty);
                    ty
                }
                Some(MemberExpression::ComputedMemberExpression(m)) => {
                    let object = self.check_non_null_expression(f, &m.object);
                    let ty = self.check_element_access(f, object, &m.expression, m.node_id(), CheckMode::NORMAL);
                    self.record(f, m.node_id(), ty);
                    ty
                }
                Some(MemberExpression::PrivateFieldExpression(m)) => {
                    let object = self.check_non_null_expression(f, &m.object);
                    let ty = self.check_property_access(f, object, &format!("#{}", m.field.name), m.node_id(), CheckMode::NORMAL);
                    self.record(f, m.node_id(), ty);
                    ty
                }
                None => self.any,
            },
        }
    }

    // ---------------------------------------------------- property access

    /// `checkPropertyAccessExpressionOrQualifiedName`, without diagnostics.
    pub(crate) fn check_property_access(&mut self, f: FileId, left: TypeId, name: &str, node: NodeId, mode: CheckMode) -> TypeId {
        let kind = self.assignment_target_kind(f, node);
        let widened = if kind != AssignmentKind::None || self.is_method_access_for_call(f, node) { self.get_widened_type(left) } else { left };
        let apparent = self.apparent_type(widened);
        if self.is_error_type(apparent) {
            return self.error;
        }
        if self.flags(apparent).intersects(TypeFlags::ANY) || apparent == self.silent_never {
            return apparent;
        }
        let prop = self.get_property_of_type(apparent, name);
        let prop_type = match prop {
            None => {
                let info = if !name.starts_with('#') && (kind == AssignmentKind::None || !self.is_generic_object_type(left) || self.is_this_type_parameter(left)) {
                    self.applicable_index_info_for_name(apparent, name)
                } else {
                    None
                };
                let Some(info) = info else {
                    if self.ty(left).symbol.is_some() && self.ty(left).symbol == self.global_symbol("globalThis") {
                        return self.any;
                    }
                    return self.error;
                };
                if self.options.no_unchecked_indexed_access && kind != AssignmentKind::Definite {
                    self.get_union_type(&[info.value, self.undefined])
                } else {
                    info.value
                }
            }
            Some(p) => {
                self.resolved_symbols.insert(Self::decl(f, node), p);
                if self.is_assignment_to_readonly_entity(f, node, p, kind) {
                    return self.error;
                }
                if kind == AssignmentKind::Definite { self.get_write_type_of_symbol(p) } else { self.get_type_of_symbol(p) }
            }
        };
        self.get_flow_type_of_access_expression(f, node, prop, prop_type, mode)
    }

    /// `isAssignmentToReadonlyEntity`: a readonly property assigned outside
    /// the constructor of the class declaring it, or a member of a
    /// namespace import.
    pub(crate) fn is_assignment_to_readonly_entity(&mut self, f: FileId, expr: NodeId, symbol: SymbolId, kind: AssignmentKind) -> bool {
        if kind == AssignmentKind::None {
            return false;
        }
        let object = self.access_object_expression(f, expr);
        if self.is_readonly_symbol(symbol) {
            let sym = self.symbols.get(symbol);
            if sym.flags.intersects(SymbolFlags::PROPERTY) && matches!(object, Some(Expression::ThisExpression(_))) {
                let value_declaration = sym.value_declaration;
                let nodes = self.sem(f).nodes();
                let ctor = self.control_flow_container(f, expr).filter(|c| {
                    matches!(nodes.parent_kind(*c), AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor)
                });
                let Some(ctor) = ctor else { return true };
                if let Some(d) = value_declaration.filter(|d| d.file == f) {
                    let method = nodes.parent_id(ctor);
                    let local_property = nodes.parent_id(method) == nodes.parent_id(d.node);
                    let local_parameter_property = matches!(nodes.kind(d.node), AstKind::FormalParameter(_))
                        && nodes.ancestor_ids(d.node).any(|a| a == ctor);
                    return !(local_property || local_parameter_property);
                }
            }
            return true;
        }
        if let Some(Expression::Identifier(id)) = object.map(|o| o.without_parentheses())
            && let Some(s) = self.resolve_reference(f, id)
            && self.symbols.get(s).flags.intersects(SymbolFlags::ALIAS)
        {
            return self.symbols.get(s).declarations.iter().any(|d| matches!(self.kind(*d), AstKind::ImportNamespaceSpecifier(_)));
        }
        false
    }

    /// The object an access expression reads from.
    fn access_object_expression(&self, f: FileId, node: NodeId) -> Option<&'a Expression<'a>> {
        match self.sem(f).nodes().kind(node) {
            AstKind::StaticMemberExpression(m) => Some(&m.object),
            AstKind::ComputedMemberExpression(m) => Some(&m.object),
            AstKind::PrivateFieldExpression(m) => Some(&m.object),
            _ => None,
        }
    }

    /// `isMethodAccessForCall`.
    fn is_method_access_for_call(&self, f: FileId, node: NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let mut node = node;
        let mut parent = nodes.parent_id(node);
        while let AstKind::ParenthesizedExpression(_) = nodes.kind(parent) {
            node = parent;
            parent = nodes.parent_id(parent);
        }
        match nodes.kind(parent) {
            AstKind::CallExpression(c) => c.callee.node_id() == node,
            AstKind::NewExpression(n) => n.callee.node_id() == node,
            _ => false,
        }
    }

    /// `getFlowTypeOfAccessExpression`: a property read narrowed by the
    /// flow of the access expression that reads it.
    fn get_flow_type_of_access_expression(&mut self, f: FileId, node: NodeId, prop: Option<SymbolId>, prop_type: TypeId, mode: CheckMode) -> TypeId {
        let kind = self.assignment_target_kind(f, node);
        if kind == AssignmentKind::Definite {
            return prop_type;
        }
        if let Some(p) = prop {
            let flags = self.symbols.get(p).flags;
            if !flags.intersects(SymbolFlags::VARIABLE | SymbolFlags::PROPERTY | SymbolFlags::ACCESSOR)
                && !(flags.intersects(SymbolFlags::METHOD) && self.flags(prop_type).intersects(TypeFlags::UNION))
            {
                return prop_type;
            }
        }
        if !self.is_flow_reference(f, node) {
            return prop_type;
        }
        let prop_type = self.get_narrowable_type_for_reference(prop_type, f, node, mode);
        let assume_uninitialized = prop.is_some_and(|p| self.assumes_uninitialized(f, node, p));
        let initial = if assume_uninitialized { self.add_optionality_ex(prop_type) } else { prop_type };
        let flow = self.get_flow_type_of_reference(f, node, prop_type, Some(initial), None);
        if assume_uninitialized && !self.contains_undefined_type(prop_type) && self.contains_undefined_type(flow) {
            return prop_type;
        }
        if kind != AssignmentKind::None { self.base_type_of_literal(flow) } else { flow }
    }

    /// Whether `this.x` in a constructor starts out `undefined`: `x` is
    /// declared by its class without an initializer, so the constructor's
    /// flow is what assigns it.
    fn assumes_uninitialized(&self, f: FileId, node: NodeId, p: SymbolId) -> bool {
        if !self.options.strict_property_initialization {
            return false;
        }
        let Some(d) = self.symbols.get(p).value_declaration else { return false };
        let nodes = self.sem(f).nodes();
        let object_is_this = match nodes.kind(node) {
            AstKind::StaticMemberExpression(m) => matches!(m.object, Expression::ThisExpression(_)),
            AstKind::ComputedMemberExpression(m) => matches!(m.object, Expression::ThisExpression(_)),
            AstKind::PrivateFieldExpression(m) => matches!(m.object, Expression::ThisExpression(_)),
            _ => false,
        };
        if !object_is_this || d.file != f {
            return false;
        }
        let AstKind::PropertyDefinition(prop) = nodes.kind(d.node) else { return false };
        if prop.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition || prop.definite || prop.value.is_some() || prop.r#static || prop.declare {
            return false;
        }
        let Some(container) = self.control_flow_container(f, node) else { return false };
        let method = nodes.parent_id(container);
        matches!(nodes.kind(method), AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor)
            && nodes.parent_id(method) == nodes.parent_id(d.node)
    }

    /// Whether a node is an access expression flow analysis can follow.
    fn is_flow_reference(&self, f: FileId, node: NodeId) -> bool {
        matches!(
            self.sem(f).nodes().kind(node),
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_)
        )
    }

    /// `checkElementAccessExpression`, without diagnostics.
    pub(crate) fn check_element_access(&mut self, f: FileId, object: TypeId, index_expression: &'a Expression<'a>, node: NodeId, mode: CheckMode) -> TypeId {
        let kind = self.assignment_target_kind(f, node);
        let object = if kind != AssignmentKind::None || self.is_method_access_for_call(f, node) { self.get_widened_type(object) } else { object };
        let index = self.check_expression(f, index_expression);
        if self.is_error_type(object) || object == self.silent_never {
            return object;
        }
        // `isConstEnumObjectType`: a const enum is indexed by name only.
        let const_enum = self.object_flags(object).intersects(ObjectFlags::ANONYMOUS)
            && self.ty(object).symbol.is_some_and(|s| self.symbols.get(s).flags.intersects(SymbolFlags::CONST_ENUM));
        if const_enum && !matches!(index_expression, Expression::StringLiteral(_)) && !matches!(index_expression, Expression::TemplateLiteral(t) if t.expressions.is_empty()) {
            return self.error;
        }
        let index = if self.is_for_in_variable_for_numeric_property_names(f, index_expression) { self.number } else { index };
        let flags = if kind == AssignmentKind::None {
            crate::ops::AF_EXPRESSION_POSITION
        } else {
            let mut flags = crate::ops::AF_WRITING;
            if kind == AssignmentKind::Compound {
                flags |= crate::ops::AF_EXPRESSION_POSITION;
            }
            if self.is_generic_object_type(object) && !self.is_this_type_parameter(object) {
                flags |= crate::ops::AF_NO_INDEX_SIGNATURES;
            }
            flags
        };
        let t = self.get_indexed_access_type_or_undefined_ex(object, index, flags, Some((f, node)), None).unwrap_or(self.error);
        let prop = self.resolved_symbols.get(&Self::decl(f, node)).copied();
        let t = self.get_flow_type_of_access_expression(f, node, prop, t, mode);
        self.check_indexed_access_index_type(t)
    }

    /// `checkIndexedAccessIndexType`: an access left generic must index
    /// with a key of its object, and is an error otherwise.
    pub(crate) fn check_indexed_access_index_type(&mut self, t: TypeId) -> TypeId {
        let TypeData::IndexedAccess { object, index, .. } = self.ty(t).data else { return t };
        let object_index = if self.is_generic_mapped_type(object) && self.mapped_type_name_type_is_remapping(object) {
            self.index_type_for_mapped_type(object, false)
        } else {
            self.get_index_type(object)
        };
        let has_number_index = self.get_index_info_of_type(object, self.number).is_some();
        let every = self.every_type(index, |c, x| c.is_type_assignable_to(x, object_index) || (has_number_index && c.is_applicable_index_type(x, c.number)));
        if every { t } else { self.error }
    }

    /// `isForInVariableForNumericPropertyNames`: `k` in `for (k in xs) xs[k]`
    /// where `xs` has only numeric names reads as a number.
    fn is_for_in_variable_for_numeric_property_names(&mut self, f: FileId, e: &'a Expression<'a>) -> bool {
        let Expression::Identifier(id) = e.without_parentheses() else { return false };
        let Some(symbol) = self.resolve_reference(f, id) else { return false };
        if !self.symbols.get(symbol).flags.intersects(SymbolFlags::VARIABLE) {
            return false;
        }
        let nodes = self.sem(f).nodes();
        let mut child = e.node_id();
        for a in nodes.ancestor_ids(e.node_id()).skip(1) {
            if let AstKind::ForInStatement(s) = nodes.kind(a)
                && s.body.node_id() == child
                && self.for_in_variable_symbol(f, s) == Some(symbol)
            {
                let right = self.get_type_of_expression(f, &s.right);
                if self.has_numeric_property_names(right) {
                    return true;
                }
            }
            child = a;
        }
        false
    }

    /// `getForInVariableSymbol`.
    fn for_in_variable_symbol(&mut self, f: FileId, s: &'a ForInStatement<'a>) -> Option<SymbolId> {
        match &s.left {
            ForStatementLeft::VariableDeclaration(v) => match &v.declarations.first()?.id {
                BindingPattern::BindingIdentifier(id) => self.symbols.declared.get(&Self::decl(f, id.node_id())).copied(),
                _ => None,
            },
            ForStatementLeft::AssignmentTargetIdentifier(id) => self.resolve_reference(f, id),
            _ => None,
        }
    }

    /// `isThisTypeParameter`.
    fn is_this_type_parameter(&self, t: TypeId) -> bool {
        matches!(self.ty(t).data, TypeData::TypeParameter { is_this: true, .. })
    }

    /// `hasNumericPropertyNames`.
    fn has_numeric_property_names(&mut self, t: TypeId) -> bool {
        let infos = self.index_infos_of_type(t);
        infos.len() == 1 && infos[0].key == self.number
    }

    /// A chain's type is its outermost access's, checked as the chain it is.
    fn check_chain(&mut self, f: FileId, c: &'a ChainExpression<'a>, mode: CheckMode) -> TypeId {
        use crate::chain::ChainAccess;
        match &c.expression {
            ChainElement::StaticMemberExpression(m) => {
                self.check_member_chain(f, &m.object, m.node_id(), ChainAccess::Property(m.property.name.to_string(), m.property.node_id()), mode)
            }
            ChainElement::ComputedMemberExpression(m) => self.check_member_chain(f, &m.object, m.node_id(), ChainAccess::Element(&m.expression), mode),
            ChainElement::PrivateFieldExpression(m) => {
                self.check_member_chain(f, &m.object, m.node_id(), ChainAccess::Property(format!("#{}", m.field.name), m.field.node_id()), mode)
            }
            ChainElement::CallExpression(call) => self.check_call_expression(f, call, mode),
            ChainElement::TSNonNullExpression(n) => {
                let t = self.check_expression(f, &n.expression);
                self.get_non_nullable_type(t)
            }
        }
    }

    // ---------------------------------------------------------- literals

    /// `checkArrayLiteral`: a tuple where the position or a `const` context
    /// asks for one, otherwise an array of the elements' union.
    fn check_array_literal(&mut self, f: FileId, a: &'a ArrayExpression<'a>, mode: CheckMode) -> TypeId {
        let node = a.node_id();
        self.push_cached_contextual_type(f, node);
        let in_const = self.is_const_context(f, node);
        let contextual = self.get_apparent_type_of_contextual_type(f, node, crate::contextual::ContextFlags::NONE);
        let in_tuple_context = self.is_spread_into_call_or_new(f, node)
            || contextual.is_some_and(|c| {
                self.some_type(c, |c, t| {
                    c.is_tuple_like_type(t)
                        || (c.is_generic_mapped_type(t) && c.name_type_from_mapped_type(t).is_none() && c.homomorphic_type_variable_of(t).is_some())
                })
            });
        let mut types = Vec::with_capacity(a.elements.len());
        let mut flags = Vec::with_capacity(a.elements.len());
        for el in &a.elements {
            match el {
                ArrayExpressionElement::SpreadElement(s) => {
                    let spread = self.check_expression_ex(f, &s.argument, mode);
                    if self.is_array_like_type(spread) {
                        types.push(spread);
                        flags.push(ElementFlags::VARIADIC);
                    } else {
                        let e = self.check_iterated_type_or_element_type(crate::iteration::usage::SPREAD, spread);
                        types.push(e);
                        flags.push(ElementFlags::REST);
                    }
                }
                ArrayExpressionElement::Elision(_) => {
                    types.push(self.undefined);
                    flags.push(ElementFlags::REQUIRED);
                }
                other => {
                    let Some(x) = other.as_expression() else { continue };
                    let t = self.check_expression_for_mutable_location(f, x, mode);
                    types.push(t);
                    flags.push(ElementFlags::REQUIRED);
                    if in_tuple_context
                        && mode.has(CheckMode::INFERENTIAL)
                        && !mode.has(CheckMode::SKIP_CONTEXT_SENSITIVE)
                        && self.is_context_sensitive(f, x)
                        && let Some(ctx) = self.get_inference_context(f, node)
                    {
                        self.inference_context_mut(ctx).intra_expression_sites.push((Self::decl(f, x.node_id()), t));
                    }
                }
            }
        }
        self.pop_contextual_type();
        if in_const || in_tuple_context {
            let readonly = in_const && !contextual.is_some_and(|c| self.some_type(c, |c, t| c.is_mutable_array_like_type(t)));
            let labels = vec![None; types.len()];
            let t = self.create_tuple_type(types, flags, readonly, labels);
            return self.create_array_literal_type(t);
        }
        let element = if types.is_empty() {
            self.implicit_never
        } else {
            for (i, t) in types.iter_mut().enumerate() {
                if flags[i].intersects(ElementFlags::VARIADIC) {
                    *t = self.get_indexed_access_type_or_undefined(*t, self.number, None).unwrap_or(self.any);
                }
            }
            self.get_union_type_ex(&types, UnionReduction::Subtype, None, None)
        };
        let t = self.create_array_type(element, in_const);
        self.create_array_literal_type(t)
    }

    /// `isSpreadIntoCallOrNew`.
    fn is_spread_into_call_or_new(&self, f: FileId, node: oxc_syntax::node::NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let mut parent = nodes.parent_id(node);
        while matches!(nodes.kind(parent), AstKind::ParenthesizedExpression(_)) {
            parent = nodes.parent_id(parent);
        }
        matches!(nodes.kind(parent), AstKind::SpreadElement(_)) && matches!(nodes.parent_kind(parent), AstKind::CallExpression(_) | AstKind::NewExpression(_))
    }

    /// `isTupleLikeType`.
    fn is_tuple_like_type(&mut self, t: TypeId) -> bool {
        if self.is_tuple_type(t) || self.get_property_of_type(t, "0").is_some() {
            return true;
        }
        if self.is_array_like_type(t)
            && let Some(length) = self.get_type_of_property_of_type(t, "length")
        {
            return self.every_type(length, |c, x| c.flags(x).intersects(TypeFlags::NUMBER_LITERAL));
        }
        false
    }

    // --------------------------------------------------------- functions

    /// `checkFunctionExpressionOrObjectLiteralMethod`. A context sensitive
    /// function met while inference skips them answers `anyFunctionType`,
    /// or a signature carrying only what its body returns where that could
    /// still inform the inference.
    pub(crate) fn check_function_expression(&mut self, d: Decl, mode: CheckMode) -> TypeId {
        self.check_node_deferred(d);
        if mode.has(CheckMode::SKIP_CONTEXT_SENSITIVE) && self.is_context_sensitive_function_like(d) {
            if self.return_type_node(d).is_none()
                && !self.has_context_sensitive_parameters(d)
                && let Some(contextual) = self.contextual_signature(d)
            {
                let ret = self.return_type_of_signature(contextual);
                if self.could_contain_type_variables(ret) {
                    if let Some(t) = self.context_free_types.get(&d) {
                        return *t;
                    }
                    let return_type = self.get_return_type_from_body(d, mode);
                    let sig = self.add_signature(Signature { resolved_return: Some(return_type), non_inferrable: true, ..Signature::default() });
                    let symbol = self.symbols.declared.get(&d).copied();
                    let t = self.create_anonymous_type(symbol, None);
                    self.types[t.0 as usize].object_flags |= ObjectFlags::NON_INFERRABLE_TYPE;
                    self.resolved.insert(t, Rc::new(Resolved { call_signatures: vec![sig], ..Resolved::default() }));
                    self.context_free_types.insert(d, t);
                    return t;
                }
            }
            return self.any_function_type;
        }
        let Some(sig) = self.signature_of_declaration(d) else { return self.error };
        self.contextually_check_function_expression(d, sig, mode);
        self.anonymous_for(d, vec![sig], Vec::new())
    }

    /// A function's own return type annotation.
    fn return_type_node(&self, d: Decl) -> Option<&'a TSType<'a>> {
        match self.kind(d) {
            AstKind::Function(func) => func.return_type.as_ref().map(|r| &r.type_annotation),
            AstKind::ArrowFunctionExpression(a) => a.return_type.as_ref().map(|r| &r.type_annotation),
            AstKind::MethodDefinition(m) => m.value.return_type.as_ref().map(|r| &r.type_annotation),
            _ => None,
        }
    }

    /// `contextuallyCheckFunctionExpressionOrObjectLiteralMethod`: once per
    /// function, its parameters are assigned the types its contextual
    /// signature gives them, inferences are drawn from what it annotates,
    /// and its return type is taken from its body while that contextual
    /// signature is the one in force.
    fn contextually_check_function_expression(&mut self, d: Decl, sig: SignatureId, mode: CheckMode) {
        if self.context_checked.contains(&d) {
            if mode.has(CheckMode::INFERENTIAL)
                && let Some(ctx) = self.get_inference_context(d.file, d.node)
                && let Some(cs) = self.contextual_signature(d)
            {
                let context_sensitive = self.is_context_sensitive_function_like(d);
                if context_sensitive
                    || (self.signature(sig).type_parameters.is_empty()
                        && self.signature(cs).parameters.len() > self.signature(sig).parameters.len())
                {
                    self.infer_from_annotated_parameters_and_return(sig, cs, ctx);
                }
                if context_sensitive
                    && !self
                        .effective_rest_type(cs)
                        .is_some_and(|rest| self.flags(rest).intersects(TypeFlags::TYPE_PARAMETER))
                {
                    let m = self.inference_context(ctx).mapper;
                    let instantiated = self.instantiate_signature(cs, m);
                    let s = self.signature(sig).clone();
                    if self.signature(instantiated).type_parameters.is_empty() || s.type_parameters.is_empty() {
                        let length = s.parameters.len() - usize::from(s.has_rest);
                        for (i, &parameter) in s.parameters.iter().enumerate().take(length) {
                            let Some(pd) = self.symbols.get(parameter).value_declaration else { continue };
                            let AstKind::FormalParameter(p) = self.kind(pd) else { continue };
                            if p.type_annotation.is_none() {
                                let _ = self.try_type_at_position(instantiated, i);
                            }
                        }
                        if s.has_rest
                            && let Some(&parameter) = s.parameters.last()
                            && let Some(pd) = self.symbols.get(parameter).value_declaration
                            && matches!(self.kind(pd), AstKind::FormalParameterRest(r) if r.type_annotation.is_none())
                        {
                            let _ = self.rest_type_at_position(instantiated, length, false);
                        }
                    }
                }
            }
            return;
        }
        let contextual = self.contextual_signature(d);
        if !self.context_checked.insert(d) {
            return;
        }
        let inference = self.get_inference_context(d.file, d.node);
        if self.is_context_sensitive_function_like(d) {
            match contextual {
                Some(cs) => {
                    let mut instantiated = None;
                    if mode.has(CheckMode::INFERENTIAL)
                        && let Some(ctx) = inference
                    {
                        self.infer_from_annotated_parameters_and_return(sig, cs, ctx);
                        if let Some(rest) = self.effective_rest_type(cs)
                            && self.flags(rest).intersects(TypeFlags::TYPE_PARAMETER)
                        {
                            let m = self.inference_context(ctx).non_fixing_mapper;
                            instantiated = Some(self.instantiate_signature(cs, m));
                        }
                    }
                    let instantiated = match (instantiated, inference) {
                        (Some(i), _) => i,
                        (None, Some(ctx)) => {
                            let m = self.inference_context(ctx).mapper;
                            self.instantiate_signature(cs, m)
                        }
                        (None, None) => cs,
                    };
                    self.assign_contextual_parameter_types(sig, instantiated);
                }
                None => self.assign_non_contextual_parameter_types(sig),
            }
        } else if let Some(cs) = contextual
            && self.signature(sig).type_parameters.is_empty()
            && self.signature(cs).parameters.len() > self.signature(sig).parameters.len()
            && mode.has(CheckMode::INFERENTIAL)
            && let Some(ctx) = inference
        {
            self.infer_from_annotated_parameters_and_return(sig, cs, ctx);
        }
        if contextual.is_some() && self.return_type_from_annotation_of(d).is_none() && self.signature(sig).resolved_return.is_none() {
            let r = self.get_return_type_from_body(d, mode);
            self.signatures[sig.0 as usize].resolved_return.get_or_insert(r);
        }
    }

    /// `inferFromAnnotatedParametersAndReturn`.
    fn infer_from_annotated_parameters_and_return(&mut self, sig: SignatureId, context: SignatureId, ctx: crate::inference::InferenceContextId) {
        let s = self.signature(sig).clone();
        let length = s.parameters.len() - usize::from(s.has_rest);
        for (i, &parameter) in s.parameters.iter().enumerate().take(length) {
            let Some(d) = self.symbols.get(parameter).value_declaration else { continue };
            let AstKind::FormalParameter(p) = self.kind(d) else { continue };
            let Some(annotation) = &p.type_annotation else { continue };
            let declared = self.get_type_from_type_node(d.file, &annotation.type_annotation);
            let source = if p.optional { self.get_optional_type(declared) } else { declared };
            let target = self.type_at_position(context, i);
            self.infer_types(ctx, source, target, crate::inference::P_NONE, false);
        }
        if let Some(d) = s.declaration
            && let Some(ret) = self.return_type_node(d)
        {
            let source = self.get_type_from_type_node(d.file, ret);
            let target = self.return_type_of_signature(context);
            self.infer_types(ctx, source, target, crate::inference::P_NONE, false);
        }
    }

    /// `assignContextualParameterTypes`.
    fn assign_contextual_parameter_types(&mut self, sig: SignatureId, context: SignatureId) {
        let context_params = self.signature(context).type_parameters.clone();
        if !context_params.is_empty() {
            if !self.signature(sig).type_parameters.is_empty() {
                return;
            }
            self.signatures[sig.0 as usize].type_parameters = context_params;
        }
        let s = self.signature(sig).clone();
        let length = s.parameters.len() - usize::from(s.has_rest);
        for (i, &parameter) in s.parameters.iter().enumerate().take(length) {
            let Some(d) = self.symbols.get(parameter).value_declaration else { continue };
            let AstKind::FormalParameter(p) = self.kind(d) else { continue };
            if p.type_annotation.is_some() {
                continue;
            }
            let mut t = self.try_type_at_position(context, i);
            if let Some(ct) = t
                && let Some(init) = &p.initializer
            {
                let mut initializer_type = self.check_expression_cached(d.file, init);
                if !self.is_type_assignable_to(initializer_type, ct) {
                    initializer_type = self.get_widened_literal_type(initializer_type);
                    if self.is_type_assignable_to(ct, initializer_type) {
                        t = Some(initializer_type);
                    }
                }
            }
            self.assign_parameter_type(parameter, t);
        }
        if s.has_rest
            && let Some(&parameter) = s.parameters.last()
            && let Some(d) = self.symbols.get(parameter).value_declaration
            && matches!(self.kind(d), AstKind::FormalParameterRest(r) if r.type_annotation.is_none())
        {
            let t = self.rest_type_at_position(context, length, false);
            self.assign_parameter_type(parameter, Some(t));
        }
    }

    /// `assignNonContextualParameterTypes`.
    fn assign_non_contextual_parameter_types(&mut self, sig: SignatureId) {
        for p in self.signature(sig).parameters.clone() {
            self.assign_parameter_type(p, None);
        }
    }

    /// `assignParameterType`.
    fn assign_parameter_type(&mut self, parameter: crate::symbol::SymbolId, contextual: Option<TypeId>) {
        if self.links.get(&parameter).is_some_and(|l| l.ty.is_some()) {
            return;
        }
        let t = match contextual {
            Some(t) => t,
            None => self.get_type_of_symbol(parameter),
        };
        if self.links.get(&parameter).is_some_and(|l| l.ty.is_some()) {
            return;
        }
        let optional = self.symbols.get(parameter).value_declaration.is_some_and(|d| matches!(self.kind(d), AstKind::FormalParameter(p) if p.initializer.is_none() && p.optional));
        let t = if optional { self.get_optional_type(t) } else { t };
        self.links(parameter).ty = Some(t);
    }

    /// A deferred function body, checked once the expression around it is
    /// (`checkFunctionExpressionOrObjectLiteralMethodDeferred`).
    pub(crate) fn check_function_expression_body(&mut self, d: Decl) {
        match self.kind(d) {
            AstKind::ArrowFunctionExpression(a) => {
                if a.return_type.is_none()
                    && let Some(sig) = self.signature_of_declaration(d)
                {
                    self.return_type_of_signature(sig);
                }
                self.check_parameters(d.file, &a.params);
                match &a.body {
                    ArrowFunctionBody::FunctionBody(b) => {
                        for s in &b.statements {
                            self.check_statement_public(d.file, s);
                        }
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            self.check_expression(d.file, e);
                        }
                    }
                }
            }
            AstKind::Function(func) => {
                if func.return_type.is_none()
                    && func.body.is_some()
                    && let Some(sig) = self.signature_of_declaration(d)
                {
                    self.return_type_of_signature(sig);
                }
                self.check_function_body(d.file, func);
            }
            AstKind::CallExpression(_) | AstKind::NewExpression(_) => {
                self.resolve_untyped_call(d.file, d.node);
            }
            _ => {}
        }
    }

    /// The return type of a signature with no annotation: its body's.
    pub(crate) fn inferred_return_type(&mut self, s: SignatureId) -> TypeId {
        match self.signature(s).declaration {
            Some(d) => self.get_return_type_from_body(d, CheckMode::NORMAL),
            None => self.any,
        }
    }

    /// The function a declaration's body belongs to: a method's is its value.
    fn function_of(&self, d: Decl) -> Option<Decl> {
        match self.kind(d) {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => Some(d),
            AstKind::MethodDefinition(m) => Some(Self::decl(d.file, m.value.node_id())),
            _ => None,
        }
    }

    /// The body of a function or an arrow.
    fn function_body(&self, func: Decl) -> Option<FnBody<'a>> {
        match self.kind(func) {
            AstKind::Function(x) => x.body.as_deref().map(FnBody::Block),
            AstKind::ArrowFunctionExpression(x) => match &x.body {
                ArrowFunctionBody::FunctionBody(b) => Some(FnBody::Block(b)),
                other => other.as_expression().map(FnBody::Expression),
            },
            _ => None,
        }
    }

    /// `getTypePredicateFromBody`: `x is T` for a function whose one
    /// `return` is a test that narrows a parameter to `T` when it is true
    /// and leaves nothing of `T` when it is false.
    pub(crate) fn get_type_predicate_from_body(&mut self, d: Decl) -> Option<crate::flow::TypePredicate> {
        let func = self.function_of(d)?;
        if let AstKind::MethodDefinition(m) = self.sem(func.file).nodes().parent_kind(func.node)
            && m.kind != MethodDefinitionKind::Method
        {
            return None;
        }
        if self.function_flags(func) != (false, false) {
            return None;
        }
        let single = match self.function_body(func)? {
            FnBody::Expression(e) => e,
            FnBody::Block(b) => {
                let mut returns = Vec::new();
                collect_returns(&b.statements, &mut returns);
                let [Some(e)] = returns.as_slice() else { return None };
                if self.function_has_implicit_return(func) {
                    return None;
                }
                *e
            }
        };
        self.check_if_expression_refines_any_parameter(func, single)
    }

    /// `checkIfExpressionRefinesAnyParameter`.
    fn check_if_expression_refines_any_parameter(&mut self, func: Decl, expr: &'a Expression<'a>) -> Option<crate::flow::TypePredicate> {
        let expr = expr.without_parentheses();
        let t = self.check_expression_cached(func.file, expr);
        if !self.flags(t).intersects(TypeFlags::BOOLEAN) {
            return None;
        }
        let params: &'a FormalParameters<'a> = match self.kind(func) {
            AstKind::Function(x) => &x.params,
            AstKind::ArrowFunctionExpression(x) => &x.params,
            _ => return None,
        };
        for (i, p) in params.items.iter().enumerate() {
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(sym) = self.node_symbol(func.file, id.node_id()) else { continue };
            let declared = self.get_type_of_symbol(sym);
            // Refining `x: boolean` to `x is true` or `x is false` says
            // nothing worth saying.
            if self.flags(declared).intersects(TypeFlags::BOOLEAN) || self.is_symbol_assigned(sym) {
                continue;
            }
            if let Some(narrowed) = self.check_if_expression_refines_parameter(func, expr.node_id(), id.node_id(), declared) {
                return Some(crate::flow::TypePredicate {
                    kind: crate::flow::PredicateKind::Identifier,
                    parameter_name: Some(id.name.to_string()),
                    parameter_index: Some(i),
                    ty: Some(narrowed),
                });
            }
        }
        None
    }

    /// `getReturnTypeFromBody`.
    pub(crate) fn get_return_type_from_body(&mut self, d: Decl, mode: CheckMode) -> TypeId {
        let Some(func) = self.function_of(d) else { return self.any };
        let (is_async, is_generator) = self.function_flags(func);
        let body = match self.kind(func) {
            AstKind::Function(x) => match x.body.as_deref() {
                Some(b) => FnBody::Block(b),
                None => return self.error,
            },
            AstKind::ArrowFunctionExpression(x) => match &x.body {
                ArrowFunctionBody::FunctionBody(b) => FnBody::Block(b),
                other => match other.as_expression() {
                    Some(e) => FnBody::Expression(e),
                    None => return self.error,
                },
            },
            _ => return self.error,
        };
        let mode = mode.without(CheckMode::SKIP_GENERIC_FUNCTIONS);
        if is_generator {
            let FnBody::Block(b) = body else { return self.error };
            return self.get_generator_return_type_from_body(func, b, is_async, mode);
        }
        let mut return_type = match body {
            FnBody::Expression(e) => {
                let mut t = self.check_expression_cached_ex(func.file, e, mode);
                if self.is_const_context(func.file, e.node_id()) {
                    t = self.get_regular_type(t);
                }
                if is_async {
                    let awaited = self.awaited_type_no_alias_or_error(t);
                    self.unwrap_awaited_type(awaited)
                } else {
                    t
                }
            }
            FnBody::Block(b) => {
                let (types, never_returning) = self.check_and_aggregate_return_expression_types(func, b, is_async, mode);
                if never_returning {
                    return if is_async { self.create_promise_type(self.never) } else { self.never };
                }
                if types.is_empty() {
                    let contextual = self.contextual_return_type(func);
                    let unwrapped = contextual.map(|c| if is_async { self.awaited_type_no_alias_or_error(c) } else { c }).unwrap_or(self.void);
                    let t = if contextual.is_some() && self.some_type(unwrapped, |c, x| c.flags(x).intersects(TypeFlags::UNDEFINED)) { self.undefined } else { self.void };
                    return if is_async { self.create_promise_type(t) } else { t };
                }
                self.get_union_type_ex(&types, UnionReduction::Subtype, None, None)
            }
        };
        if crate::flow::is_unit_type(self, return_type) {
            let contextual_type = match self.contextual_signature_for_function_like(func) {
                None => None,
                Some(cs) if Some(cs) == self.signature_of_declaration(func) => Some(return_type),
                Some(cs) => {
                    let r = self.return_type_of_signature(cs);
                    self.instantiate_contextual_type(Some(r), func.file, func.node, crate::contextual::ContextFlags::NONE)
                }
            };
            let contextual_type = match contextual_type {
                Some(c) if is_async => self.get_promised_type_of_promise(c),
                other => other,
            };
            return_type = self.widened_literal_like_for_contextual(return_type, contextual_type);
        }
        return_type = self.get_widened_type(return_type);
        if is_async { self.create_promise_type(return_type) } else { return_type }
    }

    /// `getReturnTypeFromBody` for a generator: a `Generator` of what it
    /// yields, what it returns and what its `yield`s are sent.
    fn get_generator_return_type_from_body(&mut self, func: Decl, body: &'a FunctionBody<'a>, is_async: bool, mode: CheckMode) -> TypeId {
        use crate::iteration::IterationTypeKind;
        let (returns, never_returning) = self.check_and_aggregate_return_expression_types(func, body, is_async, mode);
        let fallback = if never_returning { self.never } else { self.void };
        let mut return_type = (!returns.is_empty()).then(|| self.get_union_type_ex(&returns, UnionReduction::Subtype, None, None));
        let (yields, nexts) = self.check_and_aggregate_yield_operand_types(func, body, is_async, mode);
        let mut yield_type = (!yields.is_empty()).then(|| self.get_union_type_ex(&yields, UnionReduction::Subtype, None, None));
        let mut next_type = (!nexts.is_empty()).then(|| self.get_intersection_type(&nexts, None));
        let is_unit = |c: &mut Self, t: Option<TypeId>| t.is_some_and(|t| crate::flow::is_unit_type(c, t));
        if is_unit(self, return_type) || is_unit(self, yield_type) || is_unit(self, next_type) {
            let contextual_type = match self.contextual_signature_for_function_like(func) {
                Some(cs) if Some(cs) != self.signature_of_declaration(func) => {
                    let r = self.return_type_of_signature(cs);
                    self.instantiate_contextual_type(Some(r), func.file, func.node, crate::contextual::ContextFlags::NONE)
                }
                _ => None,
            };
            yield_type = self.widened_literal_like_for_contextual_iteration_type(yield_type, contextual_type, IterationTypeKind::Yield, is_async);
            return_type = self.widened_literal_like_for_contextual_iteration_type(return_type, contextual_type, IterationTypeKind::Return, is_async);
            next_type = self.widened_literal_like_for_contextual_iteration_type(next_type, contextual_type, IterationTypeKind::Next, is_async);
        }
        let yield_type = yield_type.map(|t| self.get_widened_type(t)).unwrap_or(self.never);
        let return_type = return_type.map(|t| self.get_widened_type(t)).unwrap_or(fallback);
        let next_type = match next_type {
            Some(t) => self.get_widened_type(t),
            None => self.contextual_iteration_type(IterationTypeKind::Next, func).unwrap_or(self.unknown),
        };
        self.create_generator_type(yield_type, return_type, next_type, is_async)
    }

    /// `getWidenedLiteralLikeTypeForContextualIterationTypeIfNeeded`.
    fn widened_literal_like_for_contextual_iteration_type(
        &mut self,
        t: Option<TypeId>,
        contextual_return: Option<TypeId>,
        kind: crate::iteration::IterationTypeKind,
        is_async: bool,
    ) -> Option<TypeId> {
        let t = t?;
        if !crate::flow::is_unit_type(self, t) {
            return Some(t);
        }
        let contextual = contextual_return.and_then(|r| self.get_iteration_type_of_generator_function_return_type(kind, r, is_async));
        Some(self.widened_literal_like_for_contextual(t, contextual))
    }

    /// `checkAndAggregateYieldOperandTypes`.
    fn check_and_aggregate_yield_operand_types(&mut self, func: Decl, body: &'a FunctionBody<'a>, is_async: bool, mode: CheckMode) -> (Vec<TypeId>, Vec<TypeId>) {
        let mut collector = YieldCollector { out: Vec::new() };
        oxc_ast_visit::Visit::visit_function_body(&mut collector, body);
        let mut yields = Vec::new();
        let mut nexts = Vec::new();
        for id in collector.out {
            let AstKind::YieldExpression(y) = self.sem(func.file).nodes().kind(id) else { continue };
            let mut t = match &y.argument {
                Some(a) => self.check_expression_cached_ex(func.file, a, mode.without(CheckMode::SKIP_GENERIC_FUNCTIONS)),
                None => self.undefined,
            };
            if let Some(a) = &y.argument
                && self.is_const_context(func.file, a.node_id())
            {
                t = self.get_regular_type_of_literal_type(t);
            }
            let yielded = self.yielded_type_of_yield_expression(y.delegate, t, is_async);
            if !yields.contains(&yielded) {
                yields.push(yielded);
            }
            let next = if y.delegate {
                let usage = if is_async { crate::iteration::usage::ASYNC_YIELD_STAR } else { crate::iteration::usage::YIELD_STAR };
                self.get_iteration_types_of_iterable(t, usage).next_type
            } else {
                self.get_contextual_type(func.file, id)
            };
            if let Some(n) = next
                && !nexts.contains(&n)
            {
                nexts.push(n);
            }
        }
        (yields, nexts)
    }

    /// `checkYieldExpression`.
    fn check_yield_expression(&mut self, f: FileId, y: &'a YieldExpression<'a>) -> TypeId {
        use crate::iteration::IterationTypeKind;
        let operand = match &y.argument {
            Some(a) => self.check_expression(f, a),
            None => self.undefined,
        };
        let Some(func) = self.enclosing_function(f, y.node_id()) else { return self.any };
        let (is_async, is_generator) = self.function_flags(func);
        if !is_generator {
            return self.any;
        }
        let mut return_type = self.return_type_from_annotation_of(func);
        if let Some(r) = return_type
            && self.flags(r).intersects(TypeFlags::UNION)
        {
            return_type = Some(self.filter_type(r, |c, t| c.generator_instantiation_assignable_to_return_type(t, is_async)));
        }
        if y.delegate {
            let usage = if is_async { crate::iteration::usage::ASYNC_YIELD_STAR } else { crate::iteration::usage::YIELD_STAR };
            return self.get_iteration_type_of_iterable(usage, IterationTypeKind::Return, operand).unwrap_or(self.any);
        }
        if let Some(r) = return_type {
            return self.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Next, r, is_async).unwrap_or(self.any);
        }
        self.contextual_iteration_type(IterationTypeKind::Next, func).unwrap_or(self.any)
    }

    /// `checkAndAggregateReturnExpressionTypes`: the distinct types the
    /// return statements give, and whether the function never returns.
    fn check_and_aggregate_return_expression_types(&mut self, func: Decl, body: &'a FunctionBody<'a>, is_async: bool, mode: CheckMode) -> (Vec<TypeId>, bool) {
        let mut aggregated: Vec<TypeId> = Vec::new();
        let mut has_return_with_no_expression = self.function_has_implicit_return(func);
        let mut has_return_of_type_never = false;
        let mut returns = Vec::new();
        collect_returns(&body.statements, &mut returns);
        let own_symbol = self.function_symbol(func);
        for r in returns {
            let Some(e) = r else {
                has_return_with_no_expression = true;
                continue;
            };
            let mut expr = e.without_parentheses();
            if is_async && let Expression::AwaitExpression(a) = expr {
                expr = a.argument.without_parentheses();
            }
            if let Expression::CallExpression(c) = expr
                && let Expression::Identifier(id) = &c.callee
                && own_symbol.is_some()
                && self.resolve_reference(func.file, id).map(|s| self.resolve_alias(s)) == own_symbol
                && (!self.is_function_expression_or_arrow_decl(func) || self.is_constant_reference_expr(func.file, &c.callee))
            {
                has_return_of_type_never = true;
                continue;
            }
            let mut t = self.check_expression_cached_ex(func.file, expr, mode);
            if is_async {
                let awaited = self.awaited_type_no_alias_or_error(t);
                t = self.unwrap_awaited_type(awaited);
            }
            if self.flags(t).intersects(TypeFlags::NEVER) {
                has_return_of_type_never = true;
            }
            if self.is_const_context(func.file, expr.node_id()) {
                t = self.get_regular_type(t);
            }
            if !aggregated.contains(&t) {
                aggregated.push(t);
            }
        }
        if aggregated.is_empty() && !has_return_with_no_expression && (has_return_of_type_never || self.may_return_never(func)) {
            return (Vec::new(), true);
        }
        if !aggregated.is_empty() && has_return_with_no_expression && !aggregated.contains(&self.undefined) {
            aggregated.push(self.undefined);
        }
        (aggregated, false)
    }

    /// `functionHasImplicitReturn`: the end of the body is reachable.
    fn function_has_implicit_return(&mut self, func: Decl) -> bool {
        let g = self.flow_graph(func.file);
        match g.end_flow.get(&func.node).copied() {
            Some(end) => self.is_reachable_flow_node(func.file, &g, end),
            None => false,
        }
    }

    /// `mayReturnNever`: a function expression, an arrow or an object
    /// literal method, which no declared signature promises a value for.
    fn may_return_never(&self, func: Decl) -> bool {
        match self.kind(func) {
            AstKind::ArrowFunctionExpression(_) => true,
            AstKind::Function(x) => {
                let parent = self.sem(func.file).nodes().parent_kind(func.node);
                match parent {
                    AstKind::MethodDefinition(_) => false,
                    AstKind::ObjectProperty(_) => true,
                    _ => x.is_expression(),
                }
            }
            _ => false,
        }
    }

    fn is_function_expression_or_arrow_decl(&self, func: Decl) -> bool {
        match self.kind(func) {
            AstKind::ArrowFunctionExpression(_) => true,
            AstKind::Function(x) => x.is_expression() && !matches!(self.sem(func.file).nodes().parent_kind(func.node), AstKind::MethodDefinition(_)),
            _ => false,
        }
    }

    /// The symbol a function is the value of: its own name, or the
    /// variable a function expression initialises.
    fn function_symbol(&self, func: Decl) -> Option<crate::symbol::SymbolId> {
        if let Some(s) = self.symbols.declared.get(&func) {
            return Some(*s);
        }
        let parent = self.sem(func.file).nodes().parent_id(func.node);
        match self.sem(func.file).nodes().kind(parent) {
            AstKind::VariableDeclarator(v) => v.id.get_binding_identifier().and_then(|id| self.binding_symbol(func.file, id)),
            _ => None,
        }
    }

    /// `isConstantReference` for a callee.
    fn is_constant_reference_expr(&mut self, f: FileId, e: &'a Expression<'a>) -> bool {
        match e {
            Expression::Identifier(id) => match self.resolve_reference(f, id) {
                Some(s) => self.is_constant_variable(s) || (self.is_parameter_or_mutable_local_variable(s) && !self.is_symbol_assigned(s)),
                None => false,
            },
            _ => false,
        }
    }

    /// `instantiateTypeWithSingleGenericCallSignature`: a generic function
    /// passed where a non-generic one is expected, instantiated in the
    /// context of the signature expected.
    pub(crate) fn instantiate_type_with_single_generic_call_signature(&mut self, f: FileId, e: &'a Expression<'a>, t: TypeId, mode: CheckMode) -> TypeId {
        if !mode.has(CheckMode::INFERENTIAL) && !mode.has(CheckMode::SKIP_GENERIC_FUNCTIONS) {
            return t;
        }
        let call = self.get_single_signature(t, false, true);
        let construct = self.get_single_signature(t, true, true);
        let Some(signature) = call.or(construct) else { return t };
        if self.signature(signature).type_parameters.is_empty() {
            return t;
        }
        let Some(contextual) = self.get_apparent_type_of_contextual_type(f, e.node_id(), crate::contextual::ContextFlags::NO_CONSTRAINTS) else { return t };
        let present = self.get_non_nullable_type(contextual);
        let Some(contextual_signature) = self.get_single_signature(present, call.is_none(), false) else { return t };
        if !self.signature(contextual_signature).type_parameters.is_empty() {
            return t;
        }
        if mode.has(CheckMode::SKIP_GENERIC_FUNCTIONS) {
            self.skipped_generic_function(f, e.node_id(), mode);
            return self.any_function_type;
        }
        let Some(ctx) = self.get_inference_context(f, e.node_id()) else { return t };
        let return_signature = match self.inference_context(ctx).signature {
            Some(s) => {
                let r = self.return_type_of_signature(s);
                self.get_single_call_or_construct_signature(r)
            }
            None => None,
        };
        let infos = self.inference_context(ctx).inferences.clone();
        if let Some(rs) = return_signature
            && self.signature(rs).type_parameters.is_empty()
            && !infos.iter().all(|i| self.has_inference_candidates(*i))
        {
            let own = self.signature(signature).type_parameters.clone();
            let unique = self.get_unique_type_parameters(ctx, &own);
            let instantiated = self.get_signature_instantiation(signature, unique.clone());
            let params: Vec<TypeId> = infos.iter().map(|i| self.inference_info(*i).type_parameter).collect();
            let fresh = self.new_inference_context(&params, None, crate::inference::IF_NONE, None);
            for (source, target) in self.parameter_type_pairs(instantiated, contextual_signature) {
                self.infer_types(fresh, source, target, crate::inference::P_NONE, true);
            }
            let fresh_infos = self.inference_context(fresh).inferences.clone();
            if fresh_infos.iter().any(|i| self.has_inference_candidates(*i)) {
                for (source, target) in self.return_type_pairs(instantiated, contextual_signature) {
                    self.infer_types(fresh, source, target, crate::inference::P_NONE, false);
                }
                let overlapping = infos.iter().zip(&fresh_infos).any(|(a, b)| self.has_inference_candidates(*a) && self.has_inference_candidates(*b));
                if !overlapping {
                    for (i, info) in infos.iter().enumerate() {
                        if !self.has_inference_candidates(*info) && self.has_inference_candidates(fresh_infos[i]) {
                            let merged = self.inference_info(fresh_infos[i]).clone();
                            *self.inference_info_mut(*info) = merged;
                        }
                    }
                    self.inference_context_mut(ctx).inferred_type_parameters.extend(unique);
                    return self.get_or_create_type_from_signature(instantiated);
                }
            }
        }
        let inst = self.instantiate_signature_in_context_of(signature, contextual_signature, Some(ctx));
        self.get_or_create_type_from_signature(inst)
    }

    /// `instantiateSignatureInContextOf`.
    pub(crate) fn instantiate_signature_in_context_of(&mut self, signature: SignatureId, contextual: SignatureId, outer: Option<crate::inference::InferenceContextId>) -> SignatureId {
        let params = self.signature(signature).type_parameters.clone();
        let ctx = self.new_inference_context(&params, Some(signature), crate::inference::IF_NONE, None);
        let rest = self.effective_rest_type(contextual);
        let mapper = outer.map(|o| {
            if rest.is_some_and(|r| self.flags(r).intersects(TypeFlags::TYPE_PARAMETER)) {
                self.inference_context(o).non_fixing_mapper
            } else {
                self.inference_context(o).mapper
            }
        });
        let source = match mapper {
            Some(m) => self.instantiate_signature(contextual, m),
            None => contextual,
        };
        for (s, t) in self.parameter_type_pairs(source, signature) {
            self.infer_types(ctx, s, t, crate::inference::P_NONE, false);
        }
        if outer.is_none() {
            for (s, t) in self.return_type_pairs(contextual, signature) {
                self.infer_types(ctx, s, t, crate::inference::P_RETURN_TYPE, false);
            }
        }
        let inferred = self.get_inferred_types(ctx);
        let args = self.fill_missing_type_arguments(&params, inferred);
        self.get_signature_instantiation(signature, args)
    }

    /// `getUniqueTypeParameters`: a type parameter whose name the outer
    /// call has already taken on is renamed.
    fn get_unique_type_parameters(&mut self, ctx: crate::inference::InferenceContextId, params: &[TypeId]) -> Vec<TypeId> {
        let taken: Vec<String> = self.inference_context(ctx).inferred_type_parameters.iter().filter_map(|t| self.ty(*t).symbol.map(|s| self.symbols.get(s).name.clone())).collect();
        let mut result: Vec<TypeId> = Vec::with_capacity(params.len());
        let mut old = Vec::new();
        let mut new = Vec::new();
        for &tp in params {
            let Some(symbol) = self.ty(tp).symbol else {
                result.push(tp);
                continue;
            };
            let name = self.symbols.get(symbol).name.clone();
            let in_result = |c: &Self, n: &str| result.iter().any(|r| c.ty(*r).symbol.is_some_and(|s| c.symbols.get(s).name == n));
            if taken.contains(&name) || in_result(self, &name) {
                let mut i = 1;
                let mut candidate = format!("{name}_{i}");
                while taken.contains(&candidate) || in_result(self, &candidate) {
                    i += 1;
                    candidate = format!("{name}_{i}");
                }
                let renamed = self.symbols.add(crate::symbol::Symbol::new(crate::symbol::SymbolFlags::TYPE_PARAMETER, candidate));
                let mut copy = self.ty(tp).clone();
                copy.symbol = Some(renamed);
                copy.data = TypeData::TypeParameter { constraint: None, is_this: false, target: Some(tp), mapper: None };
                let fresh = self.add(copy);
                old.push(tp);
                new.push(fresh);
                result.push(fresh);
            } else {
                result.push(tp);
            }
        }
        if !new.is_empty() {
            let m = self.mapper(crate::mapper::Mapper::Array { sources: old, targets: new.clone() });
            for t in new {
                if let TypeData::TypeParameter { mapper, .. } = &mut self.types[t.0 as usize].data {
                    *mapper = Some(m);
                }
            }
        }
        result
    }

    pub fn create_promise_type(&mut self, t: TypeId) -> TypeId {
        match self.global_symbol("Promise") {
            Some(p) => self.type_reference_to_symbol(p, vec![t]),
            None => self.any,
        }
    }

    /// `checkStatement` for a body met inside an expression.
    pub(crate) fn check_statement_public(&mut self, f: FileId, s: &'a Statement<'a>) {
        let list = std::slice::from_ref(s);
        for st in list {
            self.check_statement_in_body(f, st);
        }
    }

    pub fn remove_nullable(&mut self, t: TypeId) -> TypeId {
        self.get_non_nullable_type(t)
    }
}

fn is_const_reference(t: &TSType<'_>) -> bool {
    matches!(t, TSType::TSTypeReference(r) if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"))
}

fn template_text(t: &TemplateLiteral<'_>) -> String {
    t.quasis.iter().map(|q| q.value.cooked.as_ref().map_or_else(|| q.value.raw.to_string(), ToString::to_string)).collect()
}

/// A bigint literal's digits as a decimal, which is how `tsc` keeps its
/// value: `0x10n` is `16n`.
fn bigint_text(raw: &str) -> String {
    let s = raw.trim_end_matches('n').replace('_', "");
    let (radix, digits) = if let Some(d) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (16, d)
    } else if let Some(d) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
        (8, d)
    } else if let Some(d) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        (2, d)
    } else {
        return s.trim_start_matches('0').to_string().chars().next().map_or_else(|| "0".to_string(), |_| s.trim_start_matches('0').to_string());
    };
    let mut value: Vec<u32> = vec![0];
    for ch in digits.chars() {
        let Some(d) = ch.to_digit(radix) else { continue };
        let mut carry = d;
        for limb in &mut value {
            let x = u64::from(*limb) * u64::from(radix) + u64::from(carry);
            *limb = (x % 1_000_000_000) as u32;
            carry = (x / 1_000_000_000) as u32;
        }
        while carry > 0 {
            value.push(carry % 1_000_000_000);
            carry /= 1_000_000_000;
        }
    }
    let mut out = value.last().copied().unwrap_or(0).to_string();
    for limb in value.iter().rev().skip(1) {
        let _ = write!(out, "{limb:09}");
    }
    out
}

/// A function's body: a block, or an arrow's expression.
enum FnBody<'a> {
    Block(&'a FunctionBody<'a>),
    Expression(&'a Expression<'a>),
}

pub(crate) fn collect_returns<'a>(stmts: &'a [Statement<'a>], out: &mut Vec<Option<&'a Expression<'a>>>) {
    for s in stmts {
        collect_returns_stmt(s, out);
    }
}

fn collect_returns_stmt<'a>(s: &'a Statement<'a>, out: &mut Vec<Option<&'a Expression<'a>>>) {
    match s {
        Statement::ReturnStatement(r) => out.push(r.argument.as_ref()),
        Statement::BlockStatement(b) => collect_returns(&b.body, out),
        Statement::IfStatement(i) => {
            collect_returns_stmt(&i.consequent, out);
            if let Some(a) = &i.alternate {
                collect_returns_stmt(a, out);
            }
        }
        Statement::ForStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::ForInStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::ForOfStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::WhileStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::DoWhileStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::LabeledStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::TryStatement(t) => {
            collect_returns(&t.block.body, out);
            if let Some(h) = &t.handler {
                collect_returns(&h.body.body, out);
            }
            if let Some(fin) = &t.finalizer {
                collect_returns(&fin.body, out);
            }
        }
        Statement::SwitchStatement(sw) => {
            for c in &sw.cases {
                collect_returns(&c.consequent, out);
            }
        }
        _ => {}
    }
}

/// `forEachYieldExpression`: the `yield`s of a body, not those of the
/// functions in it.
struct YieldCollector {
    out: Vec<NodeId>,
}

impl<'a> oxc_ast_visit::Visit<'a> for YieldCollector {
    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        self.out.push(it.node_id());
        if let Some(a) = &it.argument {
            self.visit_expression(a);
        }
    }

    fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_ts_type(&mut self, _: &TSType<'a>) {}

    fn visit_ts_enum_declaration(&mut self, _: &TSEnumDeclaration<'a>) {}

    fn visit_ts_interface_declaration(&mut self, _: &TSInterfaceDeclaration<'a>) {}

    fn visit_ts_namespace_declaration(&mut self, _: &TSNamespaceDeclaration<'a>) {}

    fn visit_ts_type_alias_declaration(&mut self, _: &TSTypeAliasDeclaration<'a>) {}
}

/// `identifier_flow_start`'s answer.
pub(crate) struct IdentifierFlowStart {
    pub(crate) initial: TypeId,
    pub(crate) container: Option<NodeId>,
    pub(crate) assume_initialized: bool,
    pub(crate) automatic: bool,
    pub(crate) automatic_in_non_null: bool,
}
