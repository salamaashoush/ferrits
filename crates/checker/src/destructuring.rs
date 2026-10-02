//! Destructuring assignment, `({ a, b = 1 } = o)` and `[x, ...y] = xs`.
//!
//! In tsc the left of such an assignment is an object or array literal
//! that is an assignment target, so it has a type of its own (the literal's
//! in destructuring mode, which is also the contextual type of the right)
//! besides being checked against the type assigned to it. oxc gives the
//! patterns nodes of their own, so both halves are written here over them:
//! `checkDestructuringAssignment` and its object, array and reference
//! parts, and `checkObjectLiteral` and `checkArrayLiteral` as they read a
//! pattern.

use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::expr::CheckMode;
use crate::facts::TypeFacts;
use crate::ops::{AF_ALLOW_MISSING, AF_EXPRESSION_POSITION};
use crate::symbol::{CheckFlags, FileId, Symbol, SymbolFlags, SymbolId};
use crate::types::*;

impl<'a> Checker<'a> {
    /// `checkDestructuringAssignment` for an element that may carry a
    /// default.
    pub(crate) fn check_destructuring_maybe_default(&mut self, f: FileId, target: &'a AssignmentTargetMaybeDefault<'a>, source: TypeId) -> TypeId {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(w) => {
                self.check_target_with_default(f, w);
                let source = self.get_type_with_facts(source, TypeFacts::NE_UNDEFINED);
                self.check_destructuring_assignment(f, &w.binding, source)
            }
            other => match other.as_assignment_target() {
                Some(t) => self.check_destructuring_assignment(f, t, source),
                None => source,
            },
        }
    }

    /// The default in `x = d` checked as the assignment tsc reads it as,
    /// whose type is the default's.
    fn check_target_with_default(&mut self, f: FileId, w: &'a AssignmentTargetWithDefault<'a>) -> TypeId {
        let key = Self::decl(f, w.node_id());
        if let Some(t) = self.node_types.get(&key) {
            return *t;
        }
        let right = self.check_expression(f, &w.init);
        match &w.binding {
            AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_) => {
                self.check_destructuring_assignment(f, &w.binding, right);
            }
            other => {
                self.check_assignment_target(f, other);
            }
        }
        self.record(f, w.node_id(), right);
        right
    }

    /// `checkDestructuringAssignment`.
    pub(crate) fn check_destructuring_assignment(&mut self, f: FileId, target: &'a AssignmentTarget<'a>, source: TypeId) -> TypeId {
        match target {
            AssignmentTarget::ObjectAssignmentTarget(o) => self.check_object_literal_assignment(f, o, source),
            AssignmentTarget::ArrayAssignmentTarget(a) => self.check_array_literal_assignment(f, a, source),
            other => {
                // `checkReferenceAssignment`, its assignability report aside.
                self.check_assignment_target(f, other);
                source
            }
        }
    }

    /// `checkObjectLiteralAssignment`.
    fn check_object_literal_assignment(&mut self, f: FileId, o: &'a ObjectAssignmentTarget<'a>, source: TypeId) -> TypeId {
        self.pattern_literal_type(f, o.node_id());
        if o.properties.is_empty() && o.rest.is_none() {
            return self.check_non_null_type(source);
        }
        let mut names = Vec::new();
        for p in &o.properties {
            let name_type = self.assignment_property_name_type(f, p);
            names.push(name_type);
            let element = |c: &mut Self, has_default: bool| {
                let flags = AF_EXPRESSION_POSITION | if has_default { AF_ALLOW_MISSING } else { 0 };
                c.get_indexed_access_type_or_undefined_ex(source, name_type, flags, None, None).unwrap_or(c.error)
            };
            match p {
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => {
                    let mut t = element(self, id.init.is_some());
                    if let Some(init) = &id.init {
                        let d = self.check_expression(f, init);
                        if !self.get_type_facts(d, TypeFacts::IS_UNDEFINED).intersects(TypeFacts::IS_UNDEFINED) {
                            t = self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED);
                        }
                    }
                    let ty = self.check_identifier(f, &id.binding, CheckMode::NORMAL);
                    self.record(f, id.binding.node_id(), ty);
                    let _ = t;
                }
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => {
                    let has_default = matches!(pp.binding, AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(_));
                    let t = element(self, has_default);
                    self.check_destructuring_maybe_default(f, &pp.binding, t);
                }
            }
        }
        if let Some(rest) = &o.rest {
            let t = self.get_rest_type(source, &names, None);
            self.check_destructuring_assignment(f, &rest.target, t);
        }
        source
    }

    /// `checkArrayLiteralAssignment`.
    fn check_array_literal_assignment(&mut self, f: FileId, a: &'a ArrayAssignmentTarget<'a>, source: TypeId) -> TypeId {
        self.pattern_literal_type(f, a.node_id());
        let element_type = self.destructured_element_type(source);
        for (i, e) in a.elements.iter().enumerate() {
            let Some(e) = e else { continue };
            let has_default = matches!(e, AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(_));
            if self.is_array_like_type(source) {
                let index = self.get_literal_type(Literal::num(i as f64));
                let flags = AF_EXPRESSION_POSITION | if has_default { AF_ALLOW_MISSING } else { 0 };
                let t = self.get_indexed_access_type_or_undefined_ex(source, index, flags, None, None).unwrap_or(self.error);
                let t = if has_default { self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED) } else { t };
                self.check_destructuring_maybe_default(f, e, t);
            } else {
                self.check_destructuring_maybe_default(f, e, element_type);
            }
        }
        if let Some(rest) = &a.rest {
            let index = a.elements.len();
            let t = if self.every_type(source, |c, x| c.is_tuple_type(x)) {
                self.map_type(source, |c, x| c.slice_tuple_type(x, index, 0))
            } else {
                self.create_array_type(element_type, false)
            };
            self.check_destructuring_assignment(f, &rest.target, t);
        }
        source
    }

    /// `checkIteratedTypeOrElementType` for destructuring, as far as the
    /// iteration protocol is built here.
    pub(crate) fn destructured_element_type(&mut self, source: TypeId) -> TypeId {
        // Iteration reads a generic type through its constraint.
        let source = if self.flags(source).intersects(TypeFlags::INSTANTIABLE) || self.is_generic_mapped_type(source) { self.apparent_type(source) } else { source };
        if self.is_array_like_type(source) {
            return self.get_indexed_access_type(source, self.number);
        }
        self.iterated_type(source).unwrap_or(self.error)
    }

    /// The literal type of a property's name (`getLiteralTypeFromPropertyName`).
    fn assignment_property_name_type(&mut self, f: FileId, p: &'a AssignmentTargetProperty<'a>) -> TypeId {
        match p {
            AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => self.get_literal_type(Literal::Str(id.binding.name.to_string())),
            AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => {
                if pp.computed
                    && let Some(e) = pp.name.as_expression()
                {
                    return self.check_computed_property_name(f, e);
                }
                match crate::binder::property_key_name(&pp.name) {
                    Some(n) => self.get_literal_type(Literal::Str(n)),
                    None => self.error,
                }
            }
        }
    }

    /// The type a pattern has as the literal tsc reads it as: an object
    /// literal whose defaulted properties are optional, or a tuple.
    pub(crate) fn pattern_literal_type(&mut self, f: FileId, node: NodeId) -> TypeId {
        let key = Self::decl(f, node);
        if let Some(t) = self.node_types.get(&key) {
            return *t;
        }
        let t = match self.sem(f).nodes().kind(node) {
            oxc_ast::AstKind::ObjectAssignmentTarget(o) => {
                let t = self.object_pattern_literal_type(f, o);
                self.pattern_for_type.insert(t, (f, node));
                t
            }
            oxc_ast::AstKind::ArrayAssignmentTarget(a) => self.array_pattern_literal_type(f, a),
            _ => return self.error,
        };
        self.record(f, node, t);
        t
    }

    /// The type an element of a pattern has as an expression.
    fn pattern_element_type(&mut self, f: FileId, e: &'a AssignmentTargetMaybeDefault<'a>) -> TypeId {
        match e {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(w) => {
                let t = self.check_target_with_default(f, w);
                self.widened_literal_like_for_contextual(t, None)
            }
            other => match other.as_assignment_target() {
                Some(t) => self.pattern_target_type(f, t),
                None => self.error,
            },
        }
    }

    fn pattern_target_type(&mut self, f: FileId, t: &'a AssignmentTarget<'a>) -> TypeId {
        match t {
            AssignmentTarget::ObjectAssignmentTarget(o) => self.pattern_literal_type(f, o.node_id()),
            AssignmentTarget::ArrayAssignmentTarget(a) => self.pattern_literal_type(f, a.node_id()),
            other => {
                let t = self.check_assignment_target(f, other);
                self.widened_literal_like_for_contextual(t, None)
            }
        }
    }

    /// `checkObjectLiteral` over an object pattern.
    fn object_pattern_literal_type(&mut self, f: FileId, o: &'a ObjectAssignmentTarget<'a>) -> TypeId {
        let mut properties: Vec<SymbolId> = Vec::new();
        for p in &o.properties {
            let (name, t, optional, decl_node, name_type) = match p {
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => {
                    let t = self.check_identifier(f, &id.binding, CheckMode::NORMAL);
                    self.record(f, id.binding.node_id(), t);
                    let t = self.widened_literal_like_for_contextual(t, None);
                    (id.binding.name.to_string(), t, id.init.is_some(), id.node_id(), None)
                }
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => {
                    let computed = if pp.computed { pp.name.as_expression().map(|e| self.check_computed_property_name(f, e)) } else { None };
                    let t = self.pattern_element_type(f, &pp.binding);
                    let name_type =
                        computed.filter(|n| self.flags(*n).intersects(TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL));
                    let name = match name_type {
                        Some(n) => self.property_name_of_type(n),
                        None if pp.computed => None,
                        None => crate::binder::property_key_name(&pp.name),
                    };
                    let Some(name) = name else { continue };
                    if let PropertyKey::StaticIdentifier(k) = &pp.name {
                        self.record(f, k.node_id(), t);
                    }
                    let optional = matches!(pp.binding, AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(_));
                    (name, t, optional, pp.node_id(), name_type)
                }
            };
            let mut prop =
                Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT | if optional { SymbolFlags::OPTIONAL } else { SymbolFlags::NONE }, name.clone());
            prop.check_flags = if name_type.is_some() { CheckFlags::LATE } else { CheckFlags::NONE };
            let decl = Self::decl(f, decl_node);
            prop.declarations = vec![decl];
            prop.value_declaration = Some(decl);
            let id = self.symbols.add(prop);
            let links = self.links(id);
            links.ty = Some(t);
            links.name_type = name_type;
            properties.retain(|q| self.symbols.get(*q).name != name);
            properties.push(id);
        }
        let mut result = self.create_anonymous_type(None, None);
        self.types[result.0 as usize].object_flags |= ObjectFlags::OBJECT_LITERAL | ObjectFlags::CONTAINS_OBJECT_OR_ARRAY_LITERAL;
        self.resolved.insert(result, Resolved { properties, ..Resolved::default() });
        if let Some(rest) = &o.rest {
            let t = self.pattern_target_type(f, &rest.target);
            let t = self.get_reduced_type(t);
            result = self.get_spread_type(result, t, None, ObjectFlags::NONE, false);
        }
        result
    }

    /// `checkArrayLiteral` over an array pattern, which is a tuple.
    fn array_pattern_literal_type(&mut self, f: FileId, a: &'a ArrayAssignmentTarget<'a>) -> TypeId {
        let mut types = Vec::new();
        let mut flags = Vec::new();
        for e in &a.elements {
            match e {
                Some(e) => types.push(self.pattern_element_type(f, e)),
                None => types.push(self.undefined),
            }
            flags.push(ElementFlags::REQUIRED);
        }
        if let Some(rest) = &a.rest {
            let spread = self.pattern_target_type(f, &rest.target);
            if self.is_array_like_type(spread) {
                types.push(spread);
                flags.push(ElementFlags::VARIADIC);
            } else {
                let element = self.get_index_info_of_type(spread, self.number).map(|i| i.value).or_else(|| self.iterated_type(spread)).unwrap_or(self.unknown);
                types.push(element);
                flags.push(ElementFlags::REST);
            }
        }
        let labels = vec![None; types.len()];
        self.create_tuple_type(types, flags, false, labels)
    }

    /// `getRestType`: what is left of an object once the named properties
    /// are taken, an `Omit` of them where it is generic.
    pub(crate) fn get_rest_type(&mut self, source: TypeId, names: &[TypeId], symbol: Option<SymbolId>) -> TypeId {
        let source = self.filter_type(source, |c, t| !c.flags(t).intersects(TypeFlags::NULLABLE));
        if self.flags(source).intersects(TypeFlags::NEVER) {
            return self.empty_object;
        }
        if self.flags(source).intersects(TypeFlags::UNION) {
            let names = names.to_vec();
            return self.map_type(source, |c, t| c.get_rest_type(t, &names, symbol));
        }
        let mut omit_key = self.get_union_type(names);
        let mut spreadable = Vec::new();
        let mut unspreadable = Vec::new();
        for p in self.get_properties_of_type(source) {
            let literal = self.literal_type_from_property(p, TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL);
            let hidden = self.declaration_modifier_flags(p) & (crate::properties::modifier::PRIVATE | crate::properties::modifier::PROTECTED) != 0;
            if !self.is_type_assignable_to(literal, omit_key) && !hidden && self.is_spreadable_property(p) {
                spreadable.push(p);
            } else {
                unspreadable.push(literal);
            }
        }
        if self.is_generic_object_type(source) || self.is_generic_index_type(omit_key) {
            if !unspreadable.is_empty() {
                let mut all = vec![omit_key];
                all.extend(unspreadable);
                omit_key = self.get_union_type(&all);
            }
            if self.flags(omit_key).intersects(TypeFlags::NEVER) {
                return source;
            }
            let Some(omit) = self.global_symbol("Omit") else { return self.error };
            return self.get_type_alias_instantiation(omit, vec![source, omit_key]);
        }
        let properties: Vec<SymbolId> = spreadable.into_iter().map(|p| self.get_spread_symbol(p, false)).collect();
        let index_infos = self.index_infos_of_type(source);
        let result = self.create_anonymous_type(symbol, None);
        self.types[result.0 as usize].object_flags |= ObjectFlags::OBJECT_REST_TYPE;
        self.resolved.insert(result, Resolved { properties, index_infos, ..Resolved::default() });
        result
    }

    /// `getTypeFromBindingPattern`: the type a binding pattern implies, an
    /// object of its names, optional where they have a default, or a tuple
    /// of its elements; with the pattern recorded on it where it is to
    /// contextually type an initializer.
    pub(crate) fn get_type_from_binding_pattern(&mut self, f: FileId, pattern: &'a BindingPattern<'a>, include_pattern: bool) -> TypeId {
        if include_pattern {
            self.contextual_binding_patterns.push((f, pattern));
        }
        let t = self.type_from_binding_pattern_worker(f, pattern, include_pattern);
        if include_pattern {
            self.contextual_binding_patterns.pop();
        }
        t
    }

    /// `checkIdentifier`'s guard: a name of a pattern whose implied type is
    /// being computed, read inside that pattern, is `nonInferrableAnyType`
    /// rather than a circularity, as in `const [a, b = a + 1] = [2]`.
    pub(crate) fn is_reference_into_contextual_binding_pattern(&self, f: FileId, node: NodeId, symbol: SymbolId) -> bool {
        self.contextual_binding_patterns.iter().any(|(pf, pattern)| {
            *pf == f
                && self.sem(f).nodes().ancestor_ids(node).any(|a| a == pattern_node_id(pattern))
                && pattern.get_binding_identifiers().iter().any(|id| self.binding_symbol(f, id) == Some(symbol))
        })
    }

    fn type_from_binding_pattern_worker(&mut self, f: FileId, pattern: &'a BindingPattern<'a>, include_pattern: bool) -> TypeId {
        match pattern {
            BindingPattern::ObjectPattern(o) => {
                let mut properties = Vec::new();
                let mut index_infos = Vec::new();
                let mut object_flags = ObjectFlags::OBJECT_LITERAL | ObjectFlags::CONTAINS_OBJECT_OR_ARRAY_LITERAL;
                for p in &o.properties {
                    let name_type = if p.computed
                        && let Some(e) = p.key.as_expression()
                    {
                        self.check_computed_property_name(f, e)
                    } else {
                        match crate::binder::property_key_name(&p.key) {
                            Some(n) => self.get_literal_type(Literal::Str(n)),
                            None => self.error,
                        }
                    };
                    let usable = self.flags(name_type).intersects(TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL);
                    let Some(name) = usable.then(|| self.property_name_of_type(name_type)).flatten() else {
                        object_flags |= ObjectFlags::OBJECT_LITERAL_PATTERN_WITH_COMPUTED_PROPERTIES;
                        continue;
                    };
                    let has_default = matches!(p.value, BindingPattern::AssignmentPattern(_));
                    let t = self.type_from_binding_element(f, &p.value, include_pattern);
                    let mut prop =
                        Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT | if has_default { SymbolFlags::OPTIONAL } else { SymbolFlags::NONE }, name);
                    prop.check_flags = CheckFlags::NONE;
                    let id = self.symbols.add(prop);
                    self.links(id).ty = Some(t);
                    properties.push(id);
                }
                if o.rest.is_some() {
                    index_infos.push(IndexInfo { key: self.string, value: self.any, readonly: false, declaration: None });
                }
                let result = self.create_anonymous_type(None, None);
                self.types[result.0 as usize].object_flags |= object_flags;
                self.resolved.insert(result, Resolved { properties, index_infos, ..Resolved::default() });
                if include_pattern {
                    self.pattern_for_type.insert(result, (f, o.node_id()));
                }
                result
            }
            BindingPattern::ArrayPattern(a) => {
                if a.elements.is_empty() {
                    let iterable = self.global_symbol("Iterable");
                    return match iterable {
                        Some(s) => {
                            let target = self.get_declared_type_of_symbol(s);
                            self.create_type_reference(target, vec![self.any])
                        }
                        None => self.any_array_type,
                    };
                }
                let min_length =
                    a.elements.iter().rposition(|e| e.as_ref().is_some_and(|e| !matches!(e, BindingPattern::AssignmentPattern(_)))).map_or(0, |i| i + 1);
                let mut types = Vec::new();
                let mut flags = Vec::new();
                for (i, e) in a.elements.iter().enumerate() {
                    types.push(match e {
                        Some(e) => self.type_from_binding_element(f, e, include_pattern),
                        None => self.any,
                    });
                    flags.push(if i >= min_length { ElementFlags::OPTIONAL } else { ElementFlags::REQUIRED });
                }
                if let Some(rest) = &a.rest {
                    types.push(self.type_from_binding_element(f, &rest.argument, include_pattern));
                    flags.push(ElementFlags::REST);
                }
                let labels = vec![None; types.len()];
                let tuple = self.create_tuple_type(types, flags, false, labels);
                if include_pattern {
                    // `cloneTypeReference`: a copy the pattern can be recorded on.
                    let mut copy = self.ty(tuple).clone();
                    copy.object_flags |= ObjectFlags::CONTAINS_OBJECT_OR_ARRAY_LITERAL;
                    let id = self.add(copy);
                    self.pattern_for_type.insert(id, (f, a.node_id()));
                    return id;
                }
                tuple
            }
            BindingPattern::AssignmentPattern(ap) => self.get_type_from_binding_pattern(f, &ap.left, include_pattern),
            BindingPattern::BindingIdentifier(_) => self.any,
        }
    }

    /// `getTypeFromBindingElement`.
    fn type_from_binding_element(&mut self, f: FileId, e: &'a BindingPattern<'a>, include_pattern: bool) -> TypeId {
        match e {
            BindingPattern::AssignmentPattern(ap) => {
                let contextual = match &ap.left {
                    BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_) => self.get_type_from_binding_pattern(f, &ap.left, true),
                    _ => self.unknown,
                };
                let t = self.check_expression_with_contextual_type(f, &ap.right, contextual, None, CheckMode::NORMAL);
                let t = self.pad_to_binding_pattern(f, ap.node_id(), &ap.left, t);
                let constant = self
                    .sem(f)
                    .nodes()
                    .ancestor_kinds(ap.node_id())
                    .find_map(|k| match k {
                        oxc_ast::AstKind::VariableDeclaration(v) => Some(v.kind == VariableDeclarationKind::Const),
                        oxc_ast::AstKind::Function(_) | oxc_ast::AstKind::ArrowFunctionExpression(_) => Some(false),
                        _ => None,
                    })
                    .unwrap_or(false);
                let t = if constant { t } else { self.get_widened_literal_type(t) };
                self.add_optionality(t)
            }
            BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_) => self.get_type_from_binding_pattern(f, e, include_pattern),
            BindingPattern::BindingIdentifier(_) => {
                if include_pattern {
                    self.non_inferrable_any
                } else {
                    self.any
                }
            }
        }
    }

    /// `checkDeclarationInitializer`'s padding: in a parameter, an object
    /// literal initializer gains the defaulted names its pattern has and it
    /// lacks, and a tuple the elements.
    pub(crate) fn pad_to_binding_pattern(&mut self, f: FileId, at: NodeId, pattern: &'a BindingPattern<'a>, t: TypeId) -> TypeId {
        let in_parameter = self.sem(f).nodes().ancestor_kinds(at).find_map(|k| match k {
            oxc_ast::AstKind::FormalParameter(_) | oxc_ast::AstKind::FormalParameterRest(_) => Some(true),
            oxc_ast::AstKind::VariableDeclarator(_) | oxc_ast::AstKind::Function(_) | oxc_ast::AstKind::ArrowFunctionExpression(_) => Some(false),
            _ => None,
        });
        if in_parameter != Some(true) {
            return t;
        }
        match pattern {
            BindingPattern::ObjectPattern(o) if self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL) => {
                let mut missing = Vec::new();
                for p in &o.properties {
                    if !matches!(p.value, BindingPattern::AssignmentPattern(_)) {
                        continue;
                    }
                    let Some(name) = crate::binder::property_key_name(&p.key).filter(|_| !p.computed) else { continue };
                    if self.get_property_of_type(t, &name).is_none() {
                        missing.push((name, &p.value));
                    }
                }
                if missing.is_empty() {
                    return t;
                }
                let mut properties = self.resolve_structured_type_members(t).properties;
                for (name, e) in missing {
                    let pt = self.type_from_binding_element(f, e, false);
                    let id = self.symbols.add(Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::OPTIONAL | SymbolFlags::TRANSIENT, name));
                    self.links(id).ty = Some(pt);
                    properties.push(id);
                }
                let index_infos = self.index_infos_of_type(t);
                let symbol = self.ty(t).symbol;
                let object_flags = self.object_flags(t);
                let result = self.create_anonymous_type(symbol, None);
                self.types[result.0 as usize].object_flags = object_flags;
                self.resolved.insert(result, Resolved { properties, index_infos, ..Resolved::default() });
                result
            }
            BindingPattern::ArrayPattern(a) if self.is_tuple_type(t) => {
                let Some(info) = self.tuple_info(t) else { return t };
                let arity = info.element_flags.len();
                let total = a.elements.len() + usize::from(a.rest.is_some());
                if info.combined_flags.intersects(ElementFlags::VARIABLE) || arity >= total {
                    return t;
                }
                let mut types = self.element_types(t);
                let mut flags = info.element_flags.clone();
                for e in a.elements.iter().skip(arity) {
                    let et = match e {
                        Some(e @ BindingPattern::AssignmentPattern(_)) => self.type_from_binding_element(f, e, false),
                        _ => self.any,
                    };
                    types.push(et);
                    flags.push(ElementFlags::OPTIONAL);
                }
                let labels = vec![None; types.len()];
                self.create_tuple_type(types, flags, info.readonly, labels)
            }
            _ => t,
        }
    }
}

fn pattern_node_id(p: &BindingPattern<'_>) -> NodeId {
    match p {
        BindingPattern::BindingIdentifier(x) => x.node_id(),
        BindingPattern::ObjectPattern(x) => x.node_id(),
        BindingPattern::ArrayPattern(x) => x.node_id(),
        BindingPattern::AssignmentPattern(x) => x.node_id(),
    }
}
