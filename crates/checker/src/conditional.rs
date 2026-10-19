//! Conditional types: `getTypeFromConditionalTypeNode`, `getConditionalType`
//! with its `infer` type parameters and tail recursion, and the distributive
//! instantiation that maps a conditional type over a union.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::mapper::{Mapper, MapperId};
use crate::symbol::{Decl, FileId};
use crate::types::*;

/// `ConditionalRoot`: what one `T extends U ? X : Y` was resolved against,
/// shared by every instantiation of it.
pub(crate) struct ConditionalRoot {
    pub decl: Decl,
    pub check: TypeId,
    pub extends: TypeId,
    pub is_distributive: bool,
    pub infer_params: Vec<TypeId>,
    pub outer_params: Vec<TypeId>,
    pub instantiations: FxHashMap<(Vec<TypeId>, Option<Alias>, bool), TypeId>,
    pub alias: Option<Alias>,
}

/// What a deferred conditional type resolves its branches to.
#[derive(Default, Clone)]
pub(crate) struct ConditionalLinks {
    true_type: Option<TypeId>,
    false_type: Option<TypeId>,
    inferred_true_type: Option<TypeId>,
    default_constraint: Option<TypeId>,
    distributive_constraint: Option<Option<TypeId>>,
}

impl<'a> Checker<'a> {
    fn conditional_node(&self, root: u32) -> (FileId, &'a TSConditionalType<'a>) {
        let d = self.generic.roots[root as usize].decl;
        let AstKind::TSConditionalType(n) = self.kind(d) else { unreachable!("a conditional root names its syntax") };
        (d.file, n)
    }

    /// `getTypeFromConditionalTypeNode`.
    pub(crate) fn type_from_conditional_type_node(&mut self, f: FileId, node: &'a TSConditionalType<'a>) -> TypeId {
        let check = self.get_type_from_type_node(f, &node.check_type);
        let decl = Self::decl(f, node.node_id());
        let alias = self.alias_for_type_node(f, node.node_id());
        let all_outer = self.outer_type_parameters(decl);
        let outer: Vec<TypeId> = if alias.as_ref().is_some_and(|a| !a.args.is_empty()) {
            all_outer
        } else {
            all_outer.into_iter().filter(|tp| self.is_type_parameter_possibly_referenced(*tp, f, node.node_id())).collect()
        };
        let extends = self.get_type_from_type_node(f, &node.extends_type);
        let infer_params = self.infer_type_parameters(f, node);
        let root = self.generic.roots.len() as u32;
        let is_distributive = self.flags(check).intersects(TypeFlags::TYPE_PARAMETER);
        self.generic.roots.push(ConditionalRoot {
            decl,
            check,
            extends,
            is_distributive,
            infer_params,
            outer_params: outer.clone(),
            instantiations: FxHashMap::default(),
            alias,
        });
        let result = self.get_conditional_type(root, None, false, None);
        if !outer.is_empty() {
            self.generic.roots[root as usize].instantiations.insert((outer, None, false), result);
        }
        result
    }

    /// The `infer` type parameters a conditional type's extends clause
    /// declares, not those of a conditional nested in it.
    pub(crate) fn infer_type_parameters(&mut self, f: FileId, node: &'a TSConditionalType<'a>) -> Vec<TypeId> {
        let mut found = Vec::new();
        collect_infer_types(&node.extends_type, &mut found);
        let mut out = Vec::new();
        for tp in found {
            if let Some(sym) = self.binding_symbol(f, &tp.name) {
                out.push(self.declared_type_of_type_parameter(sym));
            }
        }
        out
    }

    /// `isTypeParameterPossiblyReferenced`: whether the syntax at `node` may
    /// name the type parameter. It may wherever a block lies between the
    /// two, whose declarations can name it out of sight, wherever an
    /// enclosing conditional type's extends clause does, and wherever `node`
    /// itself does.
    pub(crate) fn is_type_parameter_possibly_referenced(&self, tp: TypeId, f: FileId, node: oxc_syntax::node::NodeId) -> bool {
        let Some(sym) = self.ty(tp).symbol else { return true };
        let &[declaration] = self.symbols.get(sym).declarations.as_slice() else { return true };
        if declaration.file != f {
            return true;
        }
        let nodes = self.sem(f).nodes();
        // What declares a type parameter is one node further up here than
        // in `tsc`, the list it is written in being a node of its own.
        let mut container = nodes.parent_id(declaration.node);
        if matches!(nodes.kind(container), AstKind::TSTypeParameterDeclaration(_)) {
            container = nodes.parent_id(container);
        }
        let mut n = node;
        while n != container {
            let reaches = match nodes.kind(n) {
                AstKind::BlockStatement(_) | AstKind::FunctionBody(_) | AstKind::StaticBlock(_) => true,
                AstKind::TSConditionalType(c) => self.contains_type_parameter_reference(tp, declaration, container, n, oxc_span::GetSpan::span(&c.extends_type)),
                _ => false,
            };
            let parent = nodes.parent_id(n);
            if reaches || parent == n {
                return true;
            }
            n = parent;
        }
        self.contains_type_parameter_reference(tp, declaration, container, node, oxc_span::GetSpan::span(&nodes.kind(node)))
    }

    /// `containsReference` over the syntax within `span`, which is under
    /// `root`. A name is matched by its text, which takes a shadowing one for
    /// the parameter and never misses it.
    fn contains_type_parameter_reference(
        &self,
        tp: TypeId,
        declaration: Decl,
        container: oxc_syntax::node::NodeId,
        root: oxc_syntax::node::NodeId,
        span: oxc_span::Span,
    ) -> bool {
        let Some(sym) = self.ty(tp).symbol else { return true };
        let name = self.symbols.get(sym).name.as_str();
        let f = declaration.file;
        let nodes = self.sem(f).nodes();
        let is_this = matches!(self.ty(tp).data, TypeData::TypeParameter { is_this: true, .. });
        // `tpScope`: everywhere the parameter is in scope.
        let scope = if is_this {
            Some(declaration.node)
        } else if matches!(nodes.kind(declaration.node), AstKind::TSTypeParameter(_)) {
            Some(container)
        } else {
            None
        };
        nodes.subtree(root).any(|n| {
            let s = oxc_span::GetSpan::span(&n.kind());
            s.start >= span.start
                && s.end <= span.end
                && match n.kind() {
                    AstKind::IdentifierReference(r) => r.name == name,
                    AstKind::TSThisType(_) => is_this,
                    // A value declared where the parameter is in scope may
                    // have a type that names it.
                    AstKind::TSTypeQuery(q) => match (&q.expr_name, scope) {
                        (TSTypeQueryExprName::TSImportType(_), _) => false,
                        (read, Some(within)) => first_identifier(read).is_none_or(|id| {
                            self.resolve_reference(f, id).is_some_and(|s| {
                                self.symbols.get(s).declarations.iter().any(|d| d.file == f && (d.node == within || nodes.ancestor_ids(d.node).any(|a| a == within)))
                            })
                        }),
                        (_, None) => true,
                    },
                    _ => false,
                }
        })
    }

    /// `getConditionalType`.
    pub(crate) fn get_conditional_type(&mut self, root: u32, mapper: Option<MapperId>, for_constraint: bool, alias: Option<Alias>) -> TypeId {
        let mut root = root;
        let mut mapper = mapper;
        let mut alias = alias;
        let mut extra: Vec<TypeId> = Vec::new();
        let mut tail_count = 0;
        let result;
        loop {
            if tail_count == 1000 {
                return self.error;
            }
            let (root_check, root_extends) = {
                let r = &self.generic.roots[root as usize];
                (r.check, r.extends)
            };
            let actual = self.actual_type_variable(root_check);
            let check = self.instantiate_type(actual, mapper);
            let extends = self.instantiate_type(root_extends, mapper);
            if check == self.error || extends == self.error {
                return self.error;
            }
            if check == self.wildcard || extends == self.wildcard {
                return self.wildcard;
            }
            let (f, node) = self.conditional_node(root);
            let check_node = skip_type_parens(&node.check_type);
            let extends_node = skip_type_parens(&node.extends_type);
            let check_tuples = match (check_node, extends_node) {
                (TSType::TSTupleType(a), TSType::TSTupleType(b)) => is_simple_tuple(a) && is_simple_tuple(b) && a.element_types.len() == b.element_types.len(),
                _ => false,
            };
            let check_deferred = self.is_deferred_type(check, check_tuples);
            let infer_params = self.generic.roots[root as usize].infer_params.clone();
            let mut combined = None;
            if !infer_params.is_empty() {
                let ctx = self.new_inference_context(&infer_params, None, crate::inference::IF_NONE, None);
                if let Some(m) = mapper {
                    let non_fixing = self.inference_context(ctx).non_fixing_mapper;
                    let c = self.mapper(Mapper::Composite(non_fixing, m));
                    self.inference_context_mut(ctx).non_fixing_mapper = c;
                }
                if !check_deferred {
                    self.infer_types(ctx, check, extends, crate::inference::P_NO_CONSTRAINTS | crate::inference::P_ALWAYS_STRICT, false);
                }
                let ctx_mapper = self.inference_context(ctx).mapper;
                combined = Some(match mapper {
                    Some(m) => self.mapper(Mapper::Composite(ctx_mapper, m)),
                    None => ctx_mapper,
                });
            }
            let inferred_extends = match combined {
                Some(c) => self.instantiate_type(root_extends, Some(c)),
                None => extends,
            };
            if !check_deferred && !self.is_deferred_type(inferred_extends, check_tuples) {
                let ie_any = self.flags(inferred_extends).intersects(TypeFlags::ANY_OR_UNKNOWN);
                let check_any = self.flags(check).intersects(TypeFlags::ANY);
                let definitely_false = !ie_any
                    && (check_any || {
                        let pc = self.permissive_instantiation(check);
                        let pe = self.permissive_instantiation(inferred_extends);
                        !self.is_type_assignable_to(pc, pe)
                    });
                if definitely_false {
                    let include_true = check_any
                        || (for_constraint && !self.flags(inferred_extends).intersects(TypeFlags::NEVER) && {
                            let pe = self.permissive_instantiation(inferred_extends);
                            let pc = self.permissive_instantiation(check);
                            self.some_type(pe, |c, t| c.is_type_assignable_to(t, pc))
                        });
                    if include_true {
                        let tt = self.get_type_from_type_node(f, &node.true_type);
                        extra.push(self.instantiate_type(tt, combined.or(mapper)));
                    }
                    let false_type = self.get_type_from_type_node(f, &node.false_type);
                    if let TypeData::Conditional { root: new_root, .. } = self.ty(false_type).data {
                        let (new_decl, new_distributive, new_check) = {
                            let r = &self.generic.roots[new_root as usize];
                            (r.decl, r.is_distributive, r.check)
                        };
                        let parent = self.sem(new_decl.file).nodes().parent_id(new_decl.node);
                        if new_decl.file == f && parent == node.node_id() && (!new_distributive || new_check == root_check) {
                            root = new_root;
                            continue;
                        }
                        if let Some((nr, nm)) = self.tail_recursion_root(false_type, mapper) {
                            root = nr;
                            mapper = Some(nm);
                            alias = None;
                            if self.generic.roots[nr as usize].alias.is_some() {
                                tail_count += 1;
                            }
                            continue;
                        }
                    }
                    result = self.instantiate_type(false_type, mapper);
                    break;
                }
                let definitely_true = ie_any || {
                    let rc = self.restrictive_instantiation(check);
                    let re = self.restrictive_instantiation(inferred_extends);
                    self.is_type_assignable_to(rc, re)
                };
                if definitely_true {
                    let true_type = self.get_type_from_type_node(f, &node.true_type);
                    let true_mapper = combined.or(mapper);
                    if let Some((nr, nm)) = self.tail_recursion_root(true_type, true_mapper) {
                        root = nr;
                        mapper = Some(nm);
                        alias = None;
                        if self.generic.roots[nr as usize].alias.is_some() {
                            tail_count += 1;
                        }
                        continue;
                    }
                    result = self.instantiate_type(true_type, true_mapper);
                    break;
                }
            }
            let alias = match alias {
                Some(a) => Some(a),
                None => {
                    let root_alias = self.generic.roots[root as usize].alias.clone();
                    match (root_alias, mapper) {
                        (Some(a), Some(m)) => {
                            let args = a.args.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                            Some(Alias { symbol: a.symbol, args })
                        }
                        (a, _) => a,
                    }
                }
            };
            let mut ty = Type::new(TypeFlags::CONDITIONAL, TypeData::Conditional { root, check, extends, mapper, combined });
            ty.alias = alias;
            result = self.add(ty);
            break;
        }
        if extra.is_empty() {
            return result;
        }
        extra.push(result);
        self.get_union_type(&extra)
    }

    /// `getTailRecursionRoot`.
    fn tail_recursion_root(&mut self, new_type: TypeId, new_mapper: Option<MapperId>) -> Option<(u32, MapperId)> {
        let TypeData::Conditional { root, mapper, .. } = self.ty(new_type).data else { return None };
        let new_mapper = new_mapper?;
        let (outer, distributive, check) = {
            let r = &self.generic.roots[root as usize];
            (r.outer_params.clone(), r.is_distributive, r.check)
        };
        if outer.is_empty() {
            return None;
        }
        let combined = self.combine_mappers(mapper, new_mapper);
        let args: Vec<TypeId> = outer.iter().map(|t| self.map_through(combined, *t)).collect();
        let root_mapper = self.mapper(Mapper::Array { sources: outer, targets: args });
        let new_check = if distributive { Some(self.map_through(root_mapper, check)) } else { None };
        match new_check {
            None => Some((root, root_mapper)),
            Some(c) if c == check || !self.flags(c).intersects(TypeFlags::UNION | TypeFlags::NEVER) => Some((root, root_mapper)),
            _ => None,
        }
    }

    fn is_deferred_type(&mut self, t: TypeId, check_tuples: bool) -> bool {
        if self.is_generic_type(t) {
            return true;
        }
        if check_tuples && self.is_tuple_type(t) {
            let elements = self.type_arguments(t);
            return elements.into_iter().any(|e| self.is_generic_type(e));
        }
        false
    }

    /// `getConditionalTypeInstantiation`.
    pub(crate) fn conditional_type_instantiation(&mut self, t: TypeId, mapper: MapperId, for_constraint: bool, alias: Option<Alias>) -> TypeId {
        let TypeData::Conditional { root, .. } = self.ty(t).data else { return t };
        let outer = self.generic.roots[root as usize].outer_params.clone();
        if outer.is_empty() {
            return t;
        }
        let args: Vec<TypeId> = outer.iter().map(|p| self.map_through(mapper, *p)).collect();
        let key = (args.clone(), alias.clone(), for_constraint);
        if let Some(r) = self.generic.roots[root as usize].instantiations.get(&key) {
            return *r;
        }
        let new_mapper = self.mapper(Mapper::Array { sources: outer, targets: args });
        let (check, distributive) = {
            let r = &self.generic.roots[root as usize];
            (r.check, r.is_distributive)
        };
        let distribution = if distributive {
            let x = self.map_through(new_mapper, check);
            Some(self.get_reduced_type(x))
        } else {
            None
        };
        let result = match distribution {
            Some(d) if d != check && self.flags(d).intersects(TypeFlags::UNION | TypeFlags::NEVER) => {
                let members = if self.flags(d).intersects(TypeFlags::UNION) { self.ty(d).types().to_vec() } else { Vec::new() };
                let mut parts = Vec::with_capacity(members.len());
                for m in members {
                    let unary = self.mapper(Mapper::Array { sources: vec![check], targets: vec![m] });
                    let prepended = self.mapper(Mapper::Merged(unary, new_mapper));
                    parts.push(self.get_conditional_type(root, Some(prepended), for_constraint, None));
                }
                match alias {
                    Some(a) => self.get_union_type_ex(&parts, crate::checker::UnionReduction::Literal, Some(a), None),
                    None => self.get_union_type(&parts),
                }
            }
            _ => self.get_conditional_type(root, Some(new_mapper), for_constraint, alias),
        };
        self.generic.roots[root as usize].instantiations.insert(key, result);
        result
    }

    fn conditional_links(&mut self, t: TypeId) -> &mut ConditionalLinks {
        self.generic.conditional.entry(t).or_default()
    }

    /// `getTrueTypeFromConditionalType`.
    pub(crate) fn true_type_from_conditional_type(&mut self, t: TypeId) -> TypeId {
        if let Some(x) = self.conditional_links(t).true_type {
            return x;
        }
        let TypeData::Conditional { root, mapper, .. } = self.ty(t).data else { return t };
        let (f, node) = self.conditional_node(root);
        let tt = self.get_type_from_type_node(f, &node.true_type);
        let r = self.instantiate_type(tt, mapper);
        self.conditional_links(t).true_type = Some(r);
        r
    }

    /// `getFalseTypeFromConditionalType`.
    pub(crate) fn false_type_from_conditional_type(&mut self, t: TypeId) -> TypeId {
        if let Some(x) = self.conditional_links(t).false_type {
            return x;
        }
        let TypeData::Conditional { root, mapper, .. } = self.ty(t).data else { return t };
        let (f, node) = self.conditional_node(root);
        let ft = self.get_type_from_type_node(f, &node.false_type);
        let r = self.instantiate_type(ft, mapper);
        self.conditional_links(t).false_type = Some(r);
        r
    }

    /// `getInferredTrueTypeFromConditionalType`.
    fn inferred_true_type_from_conditional_type(&mut self, t: TypeId) -> TypeId {
        if let Some(x) = self.conditional_links(t).inferred_true_type {
            return x;
        }
        let TypeData::Conditional { root, combined, .. } = self.ty(t).data else { return t };
        let r = match combined {
            Some(c) => {
                let (f, node) = self.conditional_node(root);
                let tt = self.get_type_from_type_node(f, &node.true_type);
                self.instantiate_type(tt, Some(c))
            }
            None => self.true_type_from_conditional_type(t),
        };
        self.conditional_links(t).inferred_true_type = Some(r);
        r
    }

    /// `getConstraintFromConditionalType`.
    pub(crate) fn constraint_from_conditional_type(&mut self, t: TypeId) -> TypeId {
        match self.constraint_of_distributive_conditional_type(t) {
            Some(c) => c,
            None => self.default_constraint_of_conditional_type(t),
        }
    }

    /// `getDefaultConstraintOfConditionalType`: the union of the branches,
    /// an `any` branch left out.
    pub(crate) fn default_constraint_of_conditional_type(&mut self, t: TypeId) -> TypeId {
        if let Some(x) = self.conditional_links(t).default_constraint {
            return x;
        }
        let tc = self.inferred_true_type_from_conditional_type(t);
        let fc = self.false_type_from_conditional_type(t);
        let r = if self.flags(tc).intersects(TypeFlags::ANY) {
            fc
        } else if self.flags(fc).intersects(TypeFlags::ANY) {
            tc
        } else {
            self.get_union_type(&[tc, fc])
        };
        self.conditional_links(t).default_constraint = Some(r);
        r
    }

    /// `getConstraintOfDistributiveConditionalType`: the conditional type
    /// over its check type's constraint, which a union constraint distributes.
    pub(crate) fn constraint_of_distributive_conditional_type(&mut self, t: TypeId) -> Option<TypeId> {
        if let Some(x) = self.conditional_links(t).distributive_constraint {
            return x;
        }
        let TypeData::Conditional { root, check, mapper, .. } = self.ty(t).data else { return None };
        let mut out = None;
        let restrictive = self.generic.restrictive_instantiations.get(&t) == Some(&t);
        if self.generic.roots[root as usize].is_distributive && !restrictive {
            let mut constraint = self.get_simplified_type(check, false);
            if constraint == check {
                constraint = self.constraint_of_type(constraint).unwrap_or(check);
            }
            if constraint != check {
                let root_check = self.generic.roots[root as usize].check;
                let unary = self.mapper(Mapper::Array { sources: vec![root_check], targets: vec![constraint] });
                let prepended = match mapper {
                    Some(m) => self.mapper(Mapper::Merged(unary, m)),
                    None => unary,
                };
                let inst = self.conditional_type_instantiation(t, prepended, true, None);
                if !self.flags(inst).intersects(TypeFlags::NEVER) {
                    out = Some(inst);
                }
            }
        }
        self.conditional_links(t).distributive_constraint = Some(out);
        out
    }

    /// `isDistributionDependent`: a distributive conditional whose branches
    /// name its check type.
    pub(crate) fn is_distribution_dependent(&self, root: u32) -> bool {
        let r = &self.generic.roots[root as usize];
        if !r.is_distributive {
            return false;
        }
        let check = r.check;
        let (f, node) = self.conditional_node(root);
        self.is_type_parameter_possibly_referenced(check, f, node.true_type.node_id())
            || self.is_type_parameter_possibly_referenced(check, f, node.false_type.node_id())
    }

    /// The `infer` type parameters of a conditional's root.
    pub(crate) fn conditional_infer_params(&self, root: u32) -> Vec<TypeId> {
        self.generic.roots[root as usize].infer_params.clone()
    }

    /// Whether a type parameter is one of a conditional's `infer`s, which
    /// is how its extends clause prints it.
    pub(crate) fn is_infer_type_parameter_of(&self, t: TypeId, root: u32) -> bool {
        self.generic.roots[root as usize].infer_params.contains(&t)
    }

    /// `getAliasForTypeNode`: the alias a type node is the whole of.
    pub(crate) fn alias_for_type_node(&mut self, f: FileId, node: oxc_syntax::node::NodeId) -> Option<Alias> {
        let nodes = self.sem(f).nodes();
        let mut p = nodes.parent_id(node);
        while match nodes.kind(p) {
            AstKind::TSParenthesizedType(_) => true,
            AstKind::TSTypeOperator(op) => op.operator == TSTypeOperatorOperator::Readonly,
            _ => false,
        } {
            p = nodes.parent_id(p);
        }
        let AstKind::TSTypeAliasDeclaration(a) = nodes.kind(p) else { return None };
        let symbol = self.symbols.declared.get(&Self::decl(f, p)).copied()?;
        let args = self.type_parameters_of(f, a.type_parameters.as_deref());
        Some(Alias { symbol, args })
    }
}

/// `getFirstIdentifier` of what a `typeof` reads, which is nothing where it
/// starts at `this`.
fn first_identifier<'b, 'a>(name: &'b TSTypeQueryExprName<'a>) -> Option<&'b IdentifierReference<'a>> {
    let mut left = match name {
        TSTypeQueryExprName::IdentifierReference(id) => return Some(id),
        TSTypeQueryExprName::QualifiedName(q) => &q.left,
        _ => return None,
    };
    loop {
        match left {
            TSTypeName::IdentifierReference(id) => return Some(id),
            TSTypeName::QualifiedName(q) => left = &q.left,
            TSTypeName::ThisExpression(_) => return None,
        }
    }
}

fn skip_type_parens<'b, 'a>(t: &'b TSType<'a>) -> &'b TSType<'a> {
    match t {
        TSType::TSParenthesizedType(p) => skip_type_parens(&p.type_annotation),
        other => other,
    }
}

fn is_simple_tuple(t: &TSTupleType<'_>) -> bool {
    !t.element_types.is_empty()
        && !t.element_types.iter().any(|e| {
            matches!(e, TSTupleElement::TSOptionalType(_) | TSTupleElement::TSRestType(_))
                || matches!(e, TSTupleElement::TSNamedTupleMember(m) if m.optional || matches!(m.element_type, TSTupleElement::TSRestType(_)))
        })
}

/// The `infer` declarations in a conditional's extends clause that belong
/// to it: those not in a nested conditional's own extends clause.
pub(crate) fn collect_infer_types<'b, 'a>(t: &'b TSType<'a>, out: &mut Vec<&'b TSTypeParameter<'a>>) {
    struct Collector<'b, 'a> {
        out: Vec<&'b TSTypeParameter<'a>>,
        depth: u32,
    }
    impl<'b, 'a> Collector<'b, 'a> {
        fn walk(&mut self, t: &'b TSType<'a>) {
            match t {
                TSType::TSInferType(i) => {
                    if self.depth == 0 {
                        self.out.push(&i.type_parameter);
                    }
                    if let Some(c) = &i.type_parameter.constraint {
                        self.walk(c);
                    }
                }
                TSType::TSConditionalType(c) => {
                    self.walk(&c.check_type);
                    self.depth += 1;
                    self.walk(&c.extends_type);
                    self.depth -= 1;
                    self.walk(&c.true_type);
                    self.walk(&c.false_type);
                }
                TSType::TSUnionType(u) => u.types.iter().for_each(|x| self.walk(x)),
                TSType::TSIntersectionType(u) => u.types.iter().for_each(|x| self.walk(x)),
                TSType::TSParenthesizedType(p) => self.walk(&p.type_annotation),
                TSType::TSArrayType(a) => self.walk(&a.element_type),
                TSType::TSTypeOperatorType(o) => self.walk(&o.type_annotation),
                TSType::TSIndexedAccessType(i) => {
                    self.walk(&i.object_type);
                    self.walk(&i.index_type);
                }
                TSType::TSTupleType(t) => {
                    for e in &t.element_types {
                        self.walk_element(e);
                    }
                }
                TSType::TSTypeReference(r) => {
                    if let Some(args) = &r.type_arguments {
                        args.params.iter().for_each(|x| self.walk(x));
                    }
                }
                TSType::TSTemplateLiteralType(t) => t.types.iter().for_each(|x| self.walk(x)),
                TSType::TSFunctionType(ft) => {
                    self.walk_params(&ft.params);
                    self.walk(&ft.return_type.type_annotation);
                }
                TSType::TSConstructorType(ct) => {
                    self.walk_params(&ct.params);
                    self.walk(&ct.return_type.type_annotation);
                }
                TSType::TSTypeLiteral(l) => {
                    for m in &l.members {
                        match m {
                            TSSignature::TSPropertySignature(p) => {
                                if let Some(a) = &p.type_annotation {
                                    self.walk(&a.type_annotation);
                                }
                            }
                            TSSignature::TSMethodSignature(ms) => {
                                self.walk_params(&ms.params);
                                if let Some(r) = &ms.return_type {
                                    self.walk(&r.type_annotation);
                                }
                            }
                            TSSignature::TSIndexSignature(i) => self.walk(&i.type_annotation.type_annotation),
                            TSSignature::TSCallSignatureDeclaration(cs) => {
                                self.walk_params(&cs.params);
                                if let Some(r) = &cs.return_type {
                                    self.walk(&r.type_annotation);
                                }
                            }
                            TSSignature::TSConstructSignatureDeclaration(cs) => {
                                self.walk_params(&cs.params);
                                if let Some(r) = &cs.return_type {
                                    self.walk(&r.type_annotation);
                                }
                            }
                        }
                    }
                }
                TSType::TSMappedType(m) => {
                    self.walk(&m.constraint);
                    if let Some(n) = &m.name_type {
                        self.walk(n);
                    }
                    if let Some(t) = &m.type_annotation {
                        self.walk(t);
                    }
                }
                TSType::TSNamedTupleMember(m) => self.walk_element(&m.element_type),
                _ => {}
            }
        }

        fn walk_params(&mut self, params: &'b FormalParameters<'a>) {
            for p in &params.items {
                if let Some(a) = &p.type_annotation {
                    self.walk(&a.type_annotation);
                }
            }
            if let Some(r) = &params.rest
                && let Some(a) = &r.type_annotation
            {
                self.walk(&a.type_annotation);
            }
        }

        fn walk_element(&mut self, e: &'b TSTupleElement<'a>) {
            match e {
                TSTupleElement::TSOptionalType(o) => self.walk(&o.type_annotation),
                TSTupleElement::TSRestType(r) => self.walk(&r.type_annotation),
                other => {
                    if let Some(t) = other.as_ts_type() {
                        self.walk(t);
                    }
                }
            }
        }
    }
    let mut c = Collector { out: Vec::new(), depth: 0 };
    c.walk(t);
    out.extend(c.out);
}
