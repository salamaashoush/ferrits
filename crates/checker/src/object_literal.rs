//! `checkObjectLiteral` and `getSpreadType`: an object literal's type is
//! built while it is checked, each property a transient symbol carrying the
//! type its value had under the check mode in force. Nothing reads a
//! property's type back from the syntax later, which is what keeps a literal
//! whose contextual type is inferred from itself from meeting itself.

use std::rc::Rc;
use oxc_ast::AstKind;
use oxc_ast::ast::*;

use crate::checker::Checker;
use crate::expr::CheckMode;
use crate::facts::TypeFacts;
use crate::symbol::{CheckFlags, FileId, Symbol, SymbolFlags, SymbolId};
use crate::types::*;

/// `TypeFlagsStringOrNumberLiteralOrUnique`: a computed name that names a
/// property rather than an index signature.
const LITERAL_PROPERTY_NAME: TypeFlags = TypeFlags::STRING_LITERAL.union(TypeFlags::NUMBER_LITERAL).union(TypeFlags::UNIQUE_ES_SYMBOL);

/// What one run of properties between spreads has collected.
#[derive(Default)]
struct Run {
    properties: Vec<SymbolId>,
    /// The properties with a name, the last of each name kept.
    named: Vec<SymbolId>,
    /// Where the properties an index signature collects start.
    offset: usize,
    has_computed_string: bool,
    has_computed_number: bool,
    has_computed_symbol: bool,
}

impl<'a> Checker<'a> {
    /// `checkObjectLiteral`.
    pub(crate) fn check_object_literal(&mut self, f: FileId, o: &'a ObjectExpression<'a>, mode: CheckMode) -> TypeId {
        let node = o.node_id();
        self.check_node_deferred(Self::decl(f, node));
        self.push_cached_contextual_type(f, node);
        let contextual = self.get_apparent_type_of_contextual_type(f, node, crate::contextual::ContextFlags::NONE);
        // `contextualTypeHasPattern`: typed by what an object pattern
        // implies, a property takes the pattern's optionality.
        let pattern_contextual = contextual.filter(|c| {
            self.pattern_for_type.get(c).is_some_and(|(pf, pn)| {
                matches!(self.sem(*pf).nodes().kind(*pn), AstKind::ObjectPattern(_) | AstKind::ObjectAssignmentTarget(_))
            }) && !self.object_flags(*c).intersects(ObjectFlags::OBJECT_LITERAL_PATTERN_WITH_COMPUTED_PROPERTIES)
        });
        let literal = self.symbols.declared.get(&Self::decl(f, node)).copied();
        let in_const = self.is_const_context(f, node);
        let check_flags = if in_const { CheckFlags::READONLY } else { CheckFlags::NONE };
        let mut object_flags = ObjectFlags::FRESH_LITERAL;
        for p in &o.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = p
                && p.computed
                && let Some(k) = p.key.as_expression()
            {
                self.check_computed_property_name(f, k);
            }
        }
        let mut run = Run::default();
        let mut spread = self.empty_object;
        for p in &o.properties {
            let p = match p {
                ObjectPropertyKind::ObjectProperty(p) => p,
                ObjectPropertyKind::SpreadProperty(s) => {
                    if !run.properties.is_empty() {
                        let t = self.create_object_literal_type(literal, in_const, &run, object_flags);
                        spread = self.get_spread_type(spread, t, literal, object_flags, in_const);
                        run = Run::default();
                    }
                    let inner = self.check_expression_ex(f, &s.argument, mode.only(CheckMode::INFERENTIAL));
                    let t = self.get_reduced_type(inner);
                    if self.is_valid_spread_type(t) {
                        let merged = self.try_merge_union_of_object_type_and_empty_object(t, in_const);
                        run.offset = run.properties.len();
                        if spread == self.error {
                            continue;
                        }
                        spread = self.get_spread_type(spread, merged, literal, object_flags, in_const);
                    } else {
                        spread = self.error;
                    }
                    continue;
                }
            };
            let decl = Self::decl(f, p.node_id());
            let original = self.symbols.declared.get(&decl).copied();
            let computed_name_type = match (p.computed, p.key.as_expression()) {
                (true, Some(k)) => Some(self.check_computed_property_name(f, k)),
                _ => None,
            };
            let member = match p.kind {
                PropertyKind::Init => {
                    let t = if p.method { self.check_expression_ex(f, &p.value, mode) } else { self.check_expression_for_mutable_location(f, &p.value, mode) };
                    object_flags |= self.object_flags(t) & ObjectFlags::PROPAGATING_FLAGS;
                    if contextual.is_some()
                        && mode.has(CheckMode::INFERENTIAL)
                        && !mode.has(CheckMode::SKIP_CONTEXT_SENSITIVE)
                        && !p.shorthand
                        && self.is_context_sensitive(f, &p.value)
                        && let Some(ctx) = self.get_inference_context(f, node)
                    {
                        self.inference_context_mut(ctx).intra_expression_sites.push((Self::decl(f, p.value.node_id()), t));
                    }
                    let name_type = computed_name_type.filter(|n| self.flags(*n).intersects(LITERAL_PROPERTY_NAME));
                    let (name, base_flags) = match original {
                        Some(o) => (self.symbols.get(o).name.clone(), self.symbols.get(o).flags),
                        None => (
                            "__computed".to_string(),
                            if p.method { SymbolFlags::METHOD } else { SymbolFlags::NONE },
                        ),
                    };
                    let name = match name_type {
                        Some(n) => self.property_name_of_type(n).unwrap_or(name),
                        None => name,
                    };
                    let mut prop = Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT | base_flags, name);
                    prop.check_flags = check_flags | if name_type.is_some() { CheckFlags::LATE } else { CheckFlags::NONE };
                    match original {
                        Some(o) => {
                            let o = self.symbols.get(o);
                            prop.declarations = o.declarations.clone();
                            prop.parent = o.parent;
                            prop.value_declaration = o.value_declaration;
                        }
                        None => {
                            prop.declarations = vec![decl];
                            prop.parent = literal;
                            prop.value_declaration = Some(decl);
                        }
                    }
                    if let Some(c) = pattern_contextual
                        && let Some(implied) = self.get_property_of_type(c, &prop.name)
                    {
                        prop.flags |= self.symbols.get(implied).flags & SymbolFlags::OPTIONAL;
                    }
                    let id = self.symbols.add(prop);
                    let links = self.links(id);
                    links.ty = Some(t);
                    links.target = original;
                    links.name_type = name_type;
                    id
                }
                PropertyKind::Get | PropertyKind::Set => {
                    self.check_node_deferred(Self::decl(f, p.value.node_id()));
                    match original {
                        Some(o) => o,
                        None => continue,
                    }
                }
            };
            match computed_name_type {
                Some(n) if !self.flags(n).intersects(LITERAL_PROPERTY_NAME) => {
                    if self.is_type_assignable_to(n, self.string_number_symbol) {
                        if self.is_type_assignable_to(n, self.number) {
                            run.has_computed_number = true;
                        } else if self.is_type_assignable_to(n, self.es_symbol) {
                            run.has_computed_symbol = true;
                        } else {
                            run.has_computed_string = true;
                        }
                    }
                }
                _ => {
                    let name = self.symbols.get(member).name.clone();
                    run.named.retain(|x| self.symbols.get(*x).name != name);
                    run.named.push(member);
                }
            }
            run.properties.push(member);
        }
        self.pop_contextual_type();
        if spread == self.error {
            return self.error;
        }
        if spread != self.empty_object {
            if !run.properties.is_empty() {
                let t = self.create_object_literal_type(literal, in_const, &run, object_flags);
                spread = self.get_spread_type(spread, t, literal, object_flags, in_const);
            }
            let empty = self.empty_object;
            return self.map_type(spread, |c, t| if t == empty { c.create_object_literal_type(literal, in_const, &Run::default(), object_flags) } else { t });
        }
        self.create_object_literal_type(literal, in_const, &run, object_flags)
    }

    /// `createObjectLiteralType`, the closure inside `checkObjectLiteral`.
    fn create_object_literal_type(&mut self, literal: Option<SymbolId>, readonly: bool, run: &Run, object_flags: ObjectFlags) -> TypeId {
        let tail = &run.properties[run.offset.min(run.properties.len())..];
        let mut index_infos = Vec::new();
        if run.has_computed_string {
            index_infos.push(self.object_literal_index_info(readonly, tail, self.string));
        }
        if run.has_computed_number {
            index_infos.push(self.object_literal_index_info(readonly, tail, self.number));
        }
        if run.has_computed_symbol {
            index_infos.push(self.object_literal_index_info(readonly, tail, self.es_symbol));
        }
        let mut properties = run.named.clone();
        properties.sort_by(|a, b| self.compare_symbols(Some(*a), Some(*b)));
        let t = self.create_anonymous_type(literal, None);
        self.types[t.0 as usize].object_flags |= object_flags | ObjectFlags::OBJECT_LITERAL | ObjectFlags::CONTAINS_OBJECT_OR_ARRAY_LITERAL;
        self.resolved.insert(t, Rc::new(Resolved::from_properties(properties, Vec::new(), Vec::new(), index_infos, &self.symbols)));
        t
    }

    /// `getObjectLiteralIndexInfo`.
    fn object_literal_index_info(&mut self, readonly: bool, properties: &[SymbolId], key: TypeId) -> IndexInfo {
        let mut types = Vec::new();
        for &p in properties {
            let symbol_named = self.links.get(&p).and_then(|l| l.name_type).is_some_and(|n| self.flags(n).intersects(TypeFlags::UNIQUE_ES_SYMBOL));
            let numeric = crate::properties::is_numeric_literal_name(&self.symbols.get(p).name);
            if (key == self.string && !symbol_named) || (key == self.number && numeric) || (key == self.es_symbol && symbol_named) {
                types.push(self.get_type_of_symbol(p));
            }
        }
        let value = if types.is_empty() { self.undefined } else { self.get_union_type_ex(&types, crate::checker::UnionReduction::Subtype, None, None) };
        IndexInfo { key, value, readonly, declaration: None }
    }

    /// `checkComputedPropertyName`, kept per node.
    pub(crate) fn check_computed_property_name(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        let key = Self::decl(f, e.node_id());
        if let Some(t) = self.computed_names.get(&key) {
            return *t;
        }
        self.computed_names.insert(key, self.circular_constraint);
        let t = self.check_expression(f, e);
        self.computed_names.insert(key, t);
        t
    }

    /// `getSpreadType`.
    pub(crate) fn get_spread_type(&mut self, left: TypeId, right: TypeId, symbol: Option<SymbolId>, object_flags: ObjectFlags, readonly: bool) -> TypeId {
        let (lf, rf) = (self.flags(left), self.flags(right));
        if lf.intersects(TypeFlags::ANY) || rf.intersects(TypeFlags::ANY) {
            return self.any;
        }
        if lf.intersects(TypeFlags::UNKNOWN) || rf.intersects(TypeFlags::UNKNOWN) {
            return self.unknown;
        }
        if lf.intersects(TypeFlags::NEVER) {
            return right;
        }
        if rf.intersects(TypeFlags::NEVER) {
            return left;
        }
        let left = self.try_merge_union_of_object_type_and_empty_object(left, readonly);
        if self.flags(left).intersects(TypeFlags::UNION) {
            if self.check_cross_product_union(&[left, right]) {
                return self.map_type(left, |c, t| c.get_spread_type(t, right, symbol, object_flags, readonly));
            }
            return self.error;
        }
        let right = self.try_merge_union_of_object_type_and_empty_object(right, readonly);
        if self.flags(right).intersects(TypeFlags::UNION) {
            if self.check_cross_product_union(&[left, right]) {
                return self.map_type(right, |c, t| c.get_spread_type(left, t, symbol, object_flags, readonly));
            }
            return self.error;
        }
        if self.flags(right).intersects(
            TypeFlags::BOOLEAN_LIKE
                | TypeFlags::NUMBER_LIKE
                | TypeFlags::BIG_INT_LIKE
                | TypeFlags::STRING_LIKE
                | TypeFlags::ENUM_LIKE
                | TypeFlags::NON_PRIMITIVE
                | TypeFlags::INDEX,
        ) {
            return left;
        }
        if self.is_generic_object_type(left) || self.is_generic_object_type(right) {
            if self.is_empty_object_type(left) {
                return right;
            }
            if self.flags(left).intersects(TypeFlags::INTERSECTION) {
                let types = self.ty(left).types().to_vec();
                let last = types[types.len() - 1];
                if self.is_non_generic_object_type(last) && self.is_non_generic_object_type(right) {
                    let mut new_types = types;
                    let n = new_types.len();
                    new_types[n - 1] = self.get_spread_type(last, right, symbol, object_flags, readonly);
                    return self.get_intersection_type(&new_types, None);
                }
            }
            return self.get_intersection_type(&[left, right], None);
        }
        let index_infos = if left == self.empty_object { self.index_infos_of_type(right) } else { self.get_union_index_infos(&[left, right]) };
        let mut members: Vec<SymbolId> = Vec::new();
        let mut skipped_private: Vec<String> = Vec::new();
        for rp in self.get_properties_of_type(right) {
            if self.declaration_modifier_flags(rp) & (crate::properties::modifier::PRIVATE | crate::properties::modifier::PROTECTED) != 0 {
                skipped_private.push(self.symbols.get(rp).name.clone());
            } else if self.is_spreadable_property(rp) {
                let s = self.get_spread_symbol(rp, readonly);
                members.push(s);
            }
        }
        for lp in self.get_properties_of_type(left) {
            let name = self.symbols.get(lp).name.clone();
            if skipped_private.contains(&name) || !self.is_spreadable_property(lp) {
                continue;
            }
            match members.iter().position(|m| self.symbols.get(*m).name == name) {
                Some(i) => {
                    let rp = members[i];
                    if !self.symbols.get(rp).flags.intersects(SymbolFlags::OPTIONAL) {
                        continue;
                    }
                    let right_type = self.get_type_of_symbol(rp);
                    let mut declarations = self.symbols.get(lp).declarations.clone();
                    declarations.extend(self.symbols.get(rp).declarations.iter().copied());
                    let flags = SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT | (self.symbols.get(lp).flags & SymbolFlags::OPTIONAL);
                    let left_type = self.get_type_of_symbol(lp);
                    let left_without = self.get_type_with_facts(left_type, TypeFacts::NE_UNDEFINED);
                    let right_without = self.get_type_with_facts(right_type, TypeFacts::NE_UNDEFINED);
                    let t = if left_without == right_without {
                        left_type
                    } else {
                        self.get_union_type_ex(&[left_type, right_without], crate::checker::UnionReduction::Subtype, None, None)
                    };
                    let mut result = Symbol::new(flags, name);
                    result.declarations = declarations;
                    let id = self.symbols.add(result);
                    let name_type = self.links.get(&lp).and_then(|l| l.name_type);
                    let links = self.links(id);
                    links.ty = Some(t);
                    links.name_type = name_type;
                    members[i] = id;
                }
                None => {
                    let s = self.get_spread_symbol(lp, readonly);
                    members.push(s);
                }
            }
        }
        members.sort_by(|a, b| self.compare_symbols(Some(*a), Some(*b)));
        let index_infos = index_infos.into_iter().map(|i| IndexInfo { readonly, ..i }).collect();
        let spread = self.create_anonymous_type(symbol, None);
        self.types[spread.0 as usize].object_flags |=
            ObjectFlags::OBJECT_LITERAL | ObjectFlags::CONTAINS_OBJECT_OR_ARRAY_LITERAL | ObjectFlags::CONTAINS_SPREAD | object_flags;
        self.resolved.insert(spread, Rc::new(Resolved::from_properties(members, Vec::new(), Vec::new(), index_infos, &self.symbols)));
        spread
    }

    /// `getSpreadSymbol`.
    pub(crate) fn get_spread_symbol(&mut self, prop: SymbolId, readonly: bool) -> SymbolId {
        let flags = self.symbols.get(prop).flags;
        let setonly = flags.intersects(SymbolFlags::SET_ACCESSOR) && !flags.intersects(SymbolFlags::GET_ACCESSOR);
        if !setonly && readonly == self.is_readonly_symbol(prop) {
            return prop;
        }
        let t = if setonly { self.undefined } else { self.get_type_of_symbol(prop) };
        self.synthetic_spread_symbol(prop, SymbolFlags::PROPERTY | (flags & SymbolFlags::OPTIONAL), readonly, t)
    }

    /// A property made for a spread, read off `prop`, its origin.
    fn synthetic_spread_symbol(&mut self, prop: SymbolId, flags: SymbolFlags, readonly: bool, t: TypeId) -> SymbolId {
        let source = self.symbols.get(prop);
        let mut result = Symbol::new(flags | SymbolFlags::TRANSIENT, source.name.clone());
        result.check_flags = (source.check_flags & CheckFlags::LATE) | if readonly { CheckFlags::READONLY } else { CheckFlags::NONE };
        result.declarations = source.declarations.clone();
        let id = self.symbols.add(result);
        let name_type = self.links.get(&prop).and_then(|l| l.name_type);
        let links = self.links(id);
        links.ty = Some(t);
        links.name_type = name_type;
        links.synthetic_origin = Some(prop);
        id
    }

    /// `isSpreadableProperty`: not a class's method, accessor or private
    /// field.
    pub(crate) fn is_spreadable_property(&self, prop: SymbolId) -> bool {
        let s = self.symbols.get(prop);
        let private_class_element = s.declarations.iter().any(|d| match self.kind(*d) {
            AstKind::PropertyDefinition(p) => matches!(p.key, PropertyKey::PrivateIdentifier(_)),
            AstKind::MethodDefinition(m) => matches!(m.key, PropertyKey::PrivateIdentifier(_)),
            AstKind::AccessorProperty(a) => matches!(a.key, PropertyKey::PrivateIdentifier(_)),
            _ => false,
        });
        let class_member = s
            .declarations
            .iter()
            .any(|d| matches!(self.kind(*d), AstKind::PropertyDefinition(_) | AstKind::MethodDefinition(_) | AstKind::AccessorProperty(_)));
        (!private_class_element && !s.flags.intersects(SymbolFlags::METHOD | SymbolFlags::GET_ACCESSOR | SymbolFlags::SET_ACCESSOR)) || !class_member
    }

    /// `getUnionIndexInfos`.
    pub(crate) fn get_union_index_infos(&mut self, types: &[TypeId]) -> Vec<IndexInfo> {
        let mut result = Vec::new();
        for info in self.index_infos_of_type(types[0]) {
            let key = info.key;
            let mut values = Vec::with_capacity(types.len());
            let mut readonly = false;
            let mut every = true;
            for &t in types {
                match self.get_index_info_of_type(t, key) {
                    Some(i) => {
                        values.push(i.value);
                        readonly |= i.readonly;
                    }
                    None => {
                        every = false;
                        break;
                    }
                }
            }
            if every {
                let value = self.get_union_type(&values);
                result.push(IndexInfo { key, value, readonly, declaration: None });
            }
        }
        result
    }

    /// `isEmptyObjectTypeOrSpreadsIntoEmptyObject`.
    fn is_empty_object_type_or_spreads_into_empty_object(&mut self, t: TypeId) -> bool {
        self.is_empty_object_type(t)
            || self.flags(t).intersects(
                TypeFlags::NULL
                    | TypeFlags::UNDEFINED
                    | TypeFlags::BOOLEAN_LIKE
                    | TypeFlags::NUMBER_LIKE
                    | TypeFlags::BIG_INT_LIKE
                    | TypeFlags::STRING_LIKE
                    | TypeFlags::ENUM_LIKE
                    | TypeFlags::NON_PRIMITIVE
                    | TypeFlags::INDEX,
            )
    }

    /// `tryMergeUnionOfObjectTypeAndEmptyObject`: `T | {}` and its kin
    /// spread as `T` with every property optional.
    fn try_merge_union_of_object_type_and_empty_object(&mut self, t: TypeId, readonly: bool) -> TypeId {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return t;
        }
        let types = self.ty(t).types().to_vec();
        if types.iter().all(|m| self.is_empty_object_type_or_spreads_into_empty_object(*m)) {
            return types.iter().copied().find(|m| self.is_empty_object_type(*m)).unwrap_or(self.empty_object);
        }
        let Some(first) = types.iter().copied().find(|m| !self.is_empty_object_type_or_spreads_into_empty_object(*m)) else { return t };
        if types.iter().any(|m| *m != first && !self.is_empty_object_type_or_spreads_into_empty_object(*m)) {
            return t;
        }
        let mut members = Vec::new();
        for prop in self.get_properties_of_type(first) {
            if self.declaration_modifier_flags(prop) & (crate::properties::modifier::PRIVATE | crate::properties::modifier::PROTECTED) != 0 {
                continue;
            }
            if self.is_spreadable_property(prop) {
                let flags = self.symbols.get(prop).flags;
                let setonly = flags.intersects(SymbolFlags::SET_ACCESSOR) && !flags.intersects(SymbolFlags::GET_ACCESSOR);
                let pt = if setonly {
                    self.undefined
                } else {
                    let base = self.get_type_of_symbol(prop);
                    self.add_optionality_ex(base)
                };
                members.push(self.synthetic_spread_symbol(prop, SymbolFlags::PROPERTY | SymbolFlags::OPTIONAL, readonly, pt));
            }
        }
        let index_infos = self.index_infos_of_type(first);
        let symbol = self.ty(first).symbol;
        let spread = self.create_anonymous_type(symbol, None);
        self.types[spread.0 as usize].object_flags |= ObjectFlags::OBJECT_LITERAL | ObjectFlags::CONTAINS_OBJECT_OR_ARRAY_LITERAL;
        self.resolved.insert(spread, Rc::new(Resolved::from_properties(members, Vec::new(), Vec::new(), index_infos, &self.symbols)));
        spread
    }

    /// `isValidSpreadType`.
    fn is_valid_spread_type(&mut self, t: TypeId) -> bool {
        let base = self.map_type(t, |c, m| c.base_constraint_or_type(m));
        let s = self.remove_definitely_falsy_types(base);
        let flags = self.flags(s);
        if flags.intersects(TypeFlags::ANY | TypeFlags::NON_PRIMITIVE | TypeFlags::OBJECT | TypeFlags::INSTANTIABLE_NON_PRIMITIVE) {
            return true;
        }
        flags.intersects(TypeFlags::UNION_OR_INTERSECTION) && self.ty(s).types().to_vec().into_iter().all(|m| self.is_valid_spread_type(m))
    }
}
