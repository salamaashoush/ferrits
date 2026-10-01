//! `checkExpression`: the type of an expression where it is written, every
//! form `checkExpressionWorker` dispatches, each answer kept per node as
//! `tsc` keeps it in node links.

use std::fmt::Write as _;

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use crate::checker::{Checker, UnionReduction};
use crate::facts::TypeFacts;
use crate::symbol::{Decl, FileId, SymbolFlags};
use crate::types::*;

/// `CheckMode`: how an expression is being checked, which decides what a
/// context sensitive part of it may assume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct CheckMode(u32);

impl CheckMode {
    pub(crate) const NORMAL: Self = Self(0);
    pub(crate) const INFERENTIAL: Self = Self(2);

    /// `mode & bits`.
    pub(crate) fn only(self, bits: Self) -> Self {
        Self(self.0 & bits.0)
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
        if mode != CheckMode::NORMAL {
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
        self.node_types.insert(key, t);
        t
    }

    fn record(&mut self, f: FileId, node: oxc_syntax::node::NodeId, t: TypeId) {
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
    fn is_literal_of_contextual_type(&mut self, candidate: TypeId, contextual: TypeId) -> bool {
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
        self.check_expression_worker(f, e, mode)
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
            Expression::TaggedTemplateExpression(t) => {
                for x in &t.quasi.expressions {
                    self.check_expression(f, x);
                }
                let tag = self.check_expression(f, &t.tag);
                self.call_result_of_type(tag, &[])
            }
            Expression::ParenthesizedExpression(p) => self.check_expression_ex(f, &p.expression, mode),
            Expression::Identifier(id) => self.check_identifier(f, id),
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
            Expression::StaticMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let t = self.check_property_access(f, object, m.property.name.as_str(), e.node_id(), false);
                self.record(f, m.property.node_id(), t);
                t
            }
            Expression::PrivateFieldExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let name = format!("#{}", m.field.name);
                let t = self.check_property_access(f, object, &name, e.node_id(), false);
                self.record(f, m.field.node_id(), t);
                t
            }
            Expression::ComputedMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let index = self.check_expression(f, &m.expression);
                self.check_element_access(f, object, index, e.node_id(), false)
            }
            Expression::ChainExpression(c) => self.check_chain(f, c),
            Expression::CallExpression(c) => self.check_call_expression(f, c),
            Expression::NewExpression(n) => self.check_new_expression(f, n),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                let d = Self::decl(f, e.node_id());
                self.check_function_expression(d)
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
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    self.check_expression(f, a);
                }
                self.any
            }
            Expression::ImportExpression(i) => {
                self.check_expression(f, &i.source);
                let promise = self.global_symbol("Promise");
                match promise {
                    Some(p) => self.type_reference_to_symbol(p, vec![self.any]),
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
    fn check_identifier(&mut self, f: FileId, id: &'a IdentifierReference<'a>) -> TypeId {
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
        let target = self.resolve_alias(symbol);
        let t = self.get_type_of_symbol(target);
        let node = id.node_id();
        let assignment_kind = self.assignment_target_kind(f, node);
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
        let t = self.get_narrowable_type_for_reference(t, f, node);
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
    fn is_ambient_declaration(&self, d: Decl) -> bool {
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

    /// `checkThisExpression`: the class's `this` type in an instance member,
    /// its static side in a static one.
    pub(crate) fn check_this_type(&mut self, f: FileId, node: oxc_syntax::node::NodeId) -> TypeId {
        let nodes = self.sem(f).nodes();
        let mut is_static = false;
        for anc in nodes.ancestor_ids(node) {
            match nodes.kind(anc) {
                AstKind::ArrowFunctionExpression(_) => continue,
                AstKind::Function(func) => {
                    let parent = nodes.parent_kind(anc);
                    match parent {
                        AstKind::MethodDefinition(m) => {
                            is_static = m.r#static;
                            continue;
                        }
                        AstKind::ObjectProperty(_) => {
                            let obj = nodes.parent_id(nodes.parent_id(anc));
                            if let AstKind::ObjectExpression(o) = nodes.kind(obj) {
                                let t = match self.get_contextual_type(f, obj) {
                                    Some(c) => self.get_non_nullable_type(c),
                                    None => self.check_expression_cached_by_kind(f, o),
                                };
                                return self.get_widened_type(t);
                            }
                            return self.any;
                        }
                        _ => {
                            let _ = func;
                            return self.any;
                        }
                    }
                }
                AstKind::PropertyDefinition(p) => {
                    is_static = p.r#static;
                }
                AstKind::StaticBlock(_) => is_static = true,
                AstKind::Class(_) => {
                    let Some(sym) = self.symbols.declared.get(&Self::decl(f, anc)).copied() else { return self.any };
                    if is_static {
                        return self.get_type_of_symbol(sym);
                    }
                    let declared = self.get_declared_type_of_symbol(sym);
                    if let TypeData::Object(ObjectKind::Interface { this_type: Some(t), .. }) = &self.ty(declared).data {
                        return *t;
                    }
                    return declared;
                }
                AstKind::Program(_) => return self.undefined,
                _ => {}
            }
        }
        self.any
    }

    fn check_expression_cached_by_kind(&mut self, f: FileId, o: &'a ObjectExpression<'a>) -> TypeId {
        let key = Self::decl(f, o.node_id());
        if let Some(t) = self.node_types.get(&key) {
            return *t;
        }
        let t = self.check_object_literal(f, o, CheckMode::NORMAL);
        self.node_types.insert(key, t);
        t
    }

    fn check_super(&mut self, f: FileId, node: oxc_syntax::node::NodeId) -> TypeId {
        let nodes = self.sem(f).nodes();
        for anc in nodes.ancestor_ids(node) {
            if let AstKind::Class(_) = nodes.kind(anc) {
                let Some(sym) = self.symbols.declared.get(&Self::decl(f, anc)).copied() else { return self.any };
                let declared = self.get_declared_type_of_symbol(sym);
                return self.get_base_types(declared).first().copied().unwrap_or(self.any);
            }
        }
        self.any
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
        self.binary_result(b.operator, left, right)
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
                let ty = self.check_identifier(f, id);
                self.record(f, id.node_id(), ty);
                ty
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let ty = self.check_property_access(f, object, m.property.name.as_str(), m.node_id(), true);
                self.record(f, m.node_id(), ty);
                self.record(f, m.property.node_id(), ty);
                ty
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let index = self.check_expression(f, &m.expression);
                let ty = self.check_element_access(f, object, index, m.node_id(), true);
                self.record(f, m.node_id(), ty);
                ty
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                let object = self.check_non_null_expression(f, &m.object);
                let name = format!("#{}", m.field.name);
                let ty = self.check_property_access(f, object, &name, m.node_id(), true);
                self.record(f, m.node_id(), ty);
                ty
            }
            AssignmentTarget::TSNonNullExpression(n) => self.check_assignment_target_expr(f, &n.expression),
            AssignmentTarget::TSAsExpression(a) => self.check_assignment_target_expr(f, &a.expression),
            AssignmentTarget::TSSatisfiesExpression(a) => self.check_assignment_target_expr(f, &a.expression),
            AssignmentTarget::TSTypeAssertion(a) => self.check_assignment_target_expr(f, &a.expression),
            _ => self.any,
        }
    }

    fn check_assignment_target_expr(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        self.check_expression(f, e)
    }

    fn check_simple_assignment_target(&mut self, f: FileId, t: &'a SimpleAssignmentTarget<'a>) -> TypeId {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                let ty = self.check_identifier(f, id);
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
                    let ty = self.check_property_access(f, object, m.property.name.as_str(), m.node_id(), false);
                    self.record(f, m.node_id(), ty);
                    self.record(f, m.property.node_id(), ty);
                    ty
                }
                Some(MemberExpression::ComputedMemberExpression(m)) => {
                    let object = self.check_non_null_expression(f, &m.object);
                    let index = self.check_expression(f, &m.expression);
                    let ty = self.check_element_access(f, object, index, m.node_id(), false);
                    self.record(f, m.node_id(), ty);
                    ty
                }
                Some(MemberExpression::PrivateFieldExpression(m)) => {
                    let object = self.check_non_null_expression(f, &m.object);
                    let ty = self.check_property_access(f, object, &format!("#{}", m.field.name), m.node_id(), false);
                    self.record(f, m.node_id(), ty);
                    ty
                }
                None => self.any,
            },
        }
    }

    // ---------------------------------------------------- property access

    /// `checkPropertyAccessExpressionOrQualifiedName`, without diagnostics.
    pub fn check_property_access(&mut self, f: FileId, object: TypeId, name: &str, node: oxc_syntax::node::NodeId, write: bool) -> TypeId {
        let apparent = self.apparent_type(object);
        let apparent = self.get_non_nullable_type(apparent);
        if self.flags(apparent).intersects(TypeFlags::ANY) {
            return if apparent == self.error { self.error } else { apparent };
        }
        match self.get_property_of_type(apparent, name) {
            Some(p) => {
                self.resolved_symbols.insert(Self::decl(f, node), p);
                let t = self.get_type_of_symbol(p);
                self.get_flow_type_of_access_expression(f, node, Some(p), t)
            }
            None => {
                let r = self.resolve_structured_type_members(apparent);
                match r.index_infos.iter().find(|i| i.key == self.string).map(|i| i.value) {
                    Some(v) => {
                        let t = if self.options.no_unchecked_indexed_access && !write { self.get_union_type(&[v, self.undefined]) } else { v };
                        self.get_flow_type_of_access_expression(f, node, None, t)
                    }
                    None => self.error,
                }
            }
        }
    }

    /// `getFlowTypeOfAccessExpression`: a property read narrowed by the
    /// flow of the access expression that reads it.
    fn get_flow_type_of_access_expression(&mut self, f: FileId, node: oxc_syntax::node::NodeId, prop: Option<crate::symbol::SymbolId>, prop_type: TypeId) -> TypeId {
        let kind = self.assignment_target_kind(f, node);
        if kind == crate::flow::AssignmentKind::Definite {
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
        let t = self.get_narrowable_type_for_reference(prop_type, f, node);
        let flow = self.get_flow_type_of_reference(f, node, t, None, None);
        if kind != crate::flow::AssignmentKind::None { self.base_type_of_literal(flow) } else { flow }
    }

    /// Whether a node is an access expression flow analysis can follow.
    fn is_flow_reference(&self, f: FileId, node: oxc_syntax::node::NodeId) -> bool {
        matches!(
            self.sem(f).nodes().kind(node),
            AstKind::StaticMemberExpression(_) | AstKind::ComputedMemberExpression(_) | AstKind::PrivateFieldExpression(_)
        )
    }

    fn check_element_access(&mut self, f: FileId, object: TypeId, index: TypeId, node: oxc_syntax::node::NodeId, write: bool) -> TypeId {
        let object = self.get_non_nullable_type(object);
        if self.flags(object).intersects(TypeFlags::ANY) {
            return object;
        }
        // A literal key reads the property it names.
        if let TypeData::Literal { value, .. } = self.ty(self.get_regular_type(index)).data.clone() {
            let name = match value {
                Literal::Str(s) => Some(s),
                Literal::Num(bits) => Some(crate::binder::number_name(f64::from_bits(bits))),
                _ => None,
            };
            if let Some(name) = name {
                let apparent = self.apparent_type(object);
                if self.get_property_of_type(apparent, &name).is_some() {
                    return self.check_property_access(f, object, &name, node, write);
                }
            }
        }
        let apparent = self.apparent_type(object);
        let r = self.resolve_structured_type_members(apparent);
        let index_is_number = self.flags(index).intersects(TypeFlags::NUMBER_LIKE | TypeFlags::ANY);
        let info = r
            .index_infos
            .iter()
            .find(|i| i.key == self.number && index_is_number)
            .or_else(|| r.index_infos.iter().find(|i| i.key == self.string))
            .map(|i| i.value);
        match info {
            Some(v) => {
                let t = if self.options.no_unchecked_indexed_access && !write { self.get_union_type(&[v, self.undefined]) } else { v };
                self.get_flow_type_of_access_expression(f, node, None, t)
            }
            None => self.any,
        }
    }

    fn check_chain(&mut self, f: FileId, c: &'a ChainExpression<'a>) -> TypeId {
        match &c.expression {
            ChainElement::StaticMemberExpression(m) => {
                let object = self.check_expression(f, &m.object);
                let t = self.check_property_access(f, object, m.property.name.as_str(), m.node_id(), false);
                self.record(f, m.property.node_id(), t);
                self.optional_result(object, t, m.optional)
            }
            ChainElement::ComputedMemberExpression(m) => {
                let object = self.check_expression(f, &m.object);
                let index = self.check_expression(f, &m.expression);
                let t = self.check_element_access(f, object, index, m.node_id(), false);
                self.optional_result(object, t, m.optional)
            }
            ChainElement::PrivateFieldExpression(m) => {
                let object = self.check_expression(f, &m.object);
                let t = self.check_property_access(f, object, &format!("#{}", m.field.name), m.node_id(), false);
                self.optional_result(object, t, m.optional)
            }
            ChainElement::CallExpression(call) => {
                let callee = self.check_expression(f, &call.callee);
                let t = self.check_call_expression(f, call);
                self.optional_result(callee, t, call.optional)
            }
            ChainElement::TSNonNullExpression(n) => {
                let t = self.check_expression(f, &n.expression);
                self.get_non_nullable_type(t)
            }
        }
    }

    /// `a?.b`: the property's type, or `undefined` where `a` may be absent.
    fn optional_result(&mut self, object: TypeId, t: TypeId, optional: bool) -> TypeId {
        if optional && self.has_type_facts(object, TypeFacts::EQ_UNDEFINED_OR_NULL) {
            self.get_union_type(&[t, self.undefined])
        } else {
            t
        }
    }

    // ---------------------------------------------------------- literals

    /// `checkArrayLiteral`: the union of the elements, widened where the
    /// position is mutable, as an array; a tuple where the contextual type or
    /// a `const` context asks for one.
    fn check_array_literal(&mut self, f: FileId, a: &'a ArrayExpression<'a>, mode: CheckMode) -> TypeId {
        let in_const = self.is_const_context(f, a.node_id());
        let contextual = self.get_contextual_type(f, a.node_id());
        let tuple_like = in_const || contextual.is_some_and(|c| self.is_tuple_like(c));
        let mut elements = Vec::new();
        let mut flags = Vec::new();
        for el in &a.elements {
            match el {
                ArrayExpressionElement::SpreadElement(s) => {
                    let t = self.check_expression_ex(f, &s.argument, mode);
                    match self.array_element_type(t).or_else(|| self.iterated_type(t)) {
                        Some(e) => {
                            elements.push(e);
                            flags.push(ElementFlags::REST);
                        }
                        None => {
                            elements.push(t);
                            flags.push(ElementFlags::VARIADIC);
                        }
                    }
                }
                ArrayExpressionElement::Elision(_) => {
                    elements.push(self.undefined);
                    flags.push(ElementFlags::OPTIONAL);
                }
                other => {
                    let Some(x) = other.as_expression() else { continue };
                    let t = self.check_expression_for_mutable_location(f, x, mode);
                    elements.push(t);
                    flags.push(ElementFlags::REQUIRED);
                }
            }
        }
        if tuple_like && flags.iter().all(|f| f.intersects(ElementFlags::REQUIRED | ElementFlags::OPTIONAL)) {
            let labels = vec![None; elements.len()];
            let t = self.create_tuple_type(elements, flags, in_const, labels);
            return self.create_array_literal_type(t);
        }
        let element = if elements.is_empty() {
            self.implicit_never
        } else {
            self.get_union_type_ex(&elements, UnionReduction::Subtype, None, None)
        };
        let t = self.create_array_type(element, in_const);
        self.create_array_literal_type(t)
    }

    fn is_tuple_like(&mut self, t: TypeId) -> bool {
        if let TypeData::Object(ObjectKind::Reference { target, .. }) = &self.ty(t).data
            && matches!(self.ty(*target).data, TypeData::Object(ObjectKind::TupleTarget { .. }))
        {
            return true;
        }
        if self.flags(t).intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().any(|m| self.is_tuple_like(m));
        }
        false
    }

    /// The element type a `for..of` or a spread reads off an iterable that
    /// is not an array: its `[Symbol.iterator]()`'s answer, approximated by
    /// the first type argument of an iterable reference.
    pub(crate) fn iterated_type(&mut self, t: TypeId) -> Option<TypeId> {
        if self.flags(t).intersects(TypeFlags::STRING_LIKE) {
            return Some(self.string);
        }
        if let TypeData::Object(ObjectKind::Reference { args, .. }) = &self.ty(t).data {
            return args.first().copied();
        }
        None
    }

    // --------------------------------------------------------- functions

    /// A function expression or an arrow: an anonymous type with its one
    /// signature, the body checked.
    pub(crate) fn check_function_expression(&mut self, d: Decl) -> TypeId {
        self.check_node_deferred(d);
        let Some(sig) = self.signature_of_declaration(d) else { return self.error };
        self.contextually_check_function_expression(d, sig);
        self.anonymous_for(d, vec![sig], Vec::new())
    }

    /// `contextuallyCheckFunctionExpressionOrObjectLiteralMethod`: the
    /// parameters typed and the return type taken from the body while the
    /// contextual signature in force is the one the check was started
    /// under, once per function. Read later, the contextual type may be an
    /// instantiation inferred from this very function.
    fn contextually_check_function_expression(&mut self, d: Decl, sig: SignatureId) {
        if self.context_checked.contains(&d) {
            return;
        }
        let contextual = self.contextual_signature(d);
        if !self.context_checked.insert(d) {
            return;
        }
        for p in self.signature(sig).parameters.clone() {
            self.get_type_of_symbol(p);
        }
        let annotated = match self.kind(d) {
            AstKind::Function(func) => func.return_type.is_some(),
            AstKind::ArrowFunctionExpression(a) => a.return_type.is_some(),
            _ => true,
        };
        if contextual.is_some() && !annotated && self.signature(sig).resolved_return.is_none() {
            let r = self.inferred_return_type(sig);
            self.signatures[sig.0 as usize].resolved_return.get_or_insert(r);
        }
    }

    /// A deferred function body, checked once the expression around it is.
    pub(crate) fn check_function_expression_body(&mut self, d: Decl) {
        match self.kind(d) {
            AstKind::ArrowFunctionExpression(a) => {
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
            AstKind::Function(func) => self.check_function_body(d.file, func),
            _ => {}
        }
    }

    /// A signature with no annotated return: the union of what its return
    /// statements give, widened, `void` where there is none (the inferred
    /// return type of `getReturnTypeFromBody`).
    pub(crate) fn inferred_return_type(&mut self, s: SignatureId) -> TypeId {
        let Some(d) = self.signature(s).declaration else { return self.any };
        let (body, is_async, is_generator): (Option<&'a FunctionBody<'a>>, bool, bool) = match self.kind(d) {
            AstKind::Function(func) => (func.body.as_deref(), func.r#async, func.generator),
            AstKind::MethodDefinition(m) => (m.value.body.as_deref(), m.value.r#async, m.value.generator),
            AstKind::ArrowFunctionExpression(a) => match &a.body {
                ArrowFunctionBody::FunctionBody(b) => (Some(&**b), a.r#async, false),
                other => {
                    let Some(e) = other.as_expression() else { return self.any };
                    let t = self.check_expression_cached(d.file, e);
                    let contextual = self.contextual_return_type(d);
                    let t = self.widened_literal_like_for_contextual(t, contextual);
                    let t = self.widen_for_return(t);
                    return if a.r#async { self.create_promise_type(t) } else { t };
                }
            },
            _ => (None, false, false),
        };
        let Some(body) = body else { return self.any };
        if is_generator {
            return self.any;
        }
        let mut returns = Vec::new();
        collect_returns(&body.statements, &mut returns);
        let t = if returns.is_empty() {
            self.void
        } else {
            let contextual = self.contextual_return_type(d);
            let mut types = Vec::new();
            for r in returns {
                match r {
                    Some(e) => {
                        let t = self.check_expression_cached(d.file, e);
                        let t = if is_async { self.get_awaited_type(t) } else { t };
                        types.push(self.widened_literal_like_for_contextual(t, contextual));
                    }
                    None => types.push(self.undefined),
                }
            }
            let t = self.get_union_type_ex(&types, UnionReduction::Subtype, None, None);
            self.widen_for_return(t)
        };
        if is_async { self.create_promise_type(t) } else { t }
    }

    /// `getWidenedType` over a return type: an object literal's fresh
    /// literal properties widened.
    fn widen_for_return(&mut self, t: TypeId) -> TypeId {
        self.get_widened_type(t)
    }

    pub fn create_promise_type(&mut self, t: TypeId) -> TypeId {
        match self.global_symbol("Promise") {
            Some(p) => self.type_reference_to_symbol(p, vec![t]),
            None => self.any,
        }
    }

    /// `getAwaitedType`: what `await` gives, the promise's value followed
    /// through nested promises.
    pub fn get_awaited_type(&mut self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::UNION) {
            return self.map_type(t, |c, m| c.get_awaited_type(m));
        }
        if let TypeData::Object(ObjectKind::Reference { target, args }) = self.ty(t).data.clone()
            && let Some(s) = self.ty(target).symbol
        {
            let name = self.symbols.get(s).name.clone();
            if (name == "Promise" || name == "PromiseLike") && self.global_symbol(&name) == Some(s) && args.len() == 1 {
                return self.get_awaited_type(args[0]);
            }
        }
        t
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
