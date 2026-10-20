//! Type operators: `keyof` (`getIndexType`), `T[K]`
//! (`getIndexedAccessType`), and the widening of literal types.

use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::symbol::FileId;
use crate::types::*;

/// `AccessFlags`.
pub(crate) const AF_NONE: u32 = 0;
pub(crate) const AF_INCLUDE_UNDEFINED: u32 = 1 << 0;
pub(crate) const AF_NO_INDEX_SIGNATURES: u32 = 1 << 1;
pub(crate) const AF_WRITING: u32 = 1 << 2;
pub(crate) const AF_CACHE_SYMBOL: u32 = 1 << 3;
pub(crate) const AF_ALLOW_MISSING: u32 = 1 << 4;
pub(crate) const AF_EXPRESSION_POSITION: u32 = 1 << 5;
pub(crate) const AF_CONTEXTUAL: u32 = 1 << 8;
pub(crate) const AF_PERSISTENT: u32 = AF_INCLUDE_UNDEFINED;

impl Checker<'_> {
    /// `getIndexType`: `keyof T`.
    pub fn get_index_type(&mut self, t: TypeId) -> TypeId {
        self.get_index_type_ex(t, false, false)
    }

    /// `getIndexTypeEx`, with `IndexFlagsStringsOnly` and
    /// `IndexFlagsNoIndexSignatures`.
    pub(crate) fn get_index_type_ex(&mut self, t: TypeId, strings_only: bool, no_index_signatures: bool) -> TypeId {
        let t = self.get_reduced_type(t);
        if self.should_defer_index_type(t) {
            return self.index_type_for_generic_type(t, strings_only);
        }
        let f = self.flags(t);
        if f.intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            let keys: Vec<TypeId> = members.iter().map(|m| self.get_index_type_ex(*m, strings_only, no_index_signatures)).collect();
            return self.get_intersection_type(&keys, None);
        }
        if f.intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            let keys: Vec<TypeId> = members.iter().map(|m| self.get_index_type_ex(*m, strings_only, no_index_signatures)).collect();
            return self.get_union_type(&keys);
        }
        if self.object_flags(t).intersects(ObjectFlags::MAPPED) {
            return self.index_type_for_mapped_type(t, no_index_signatures);
        }
        if t == self.wildcard {
            return self.wildcard;
        }
        if f.intersects(TypeFlags::UNKNOWN) {
            return self.never;
        }
        if f.intersects(TypeFlags::ANY | TypeFlags::NEVER) {
            return self.string_number_symbol;
        }
        let include = (if no_index_signatures { TypeFlags::STRING_LITERAL } else { TypeFlags::STRING_LIKE })
            | (if strings_only { TypeFlags::NONE } else { TypeFlags::NUMBER_LIKE | TypeFlags::ES_SYMBOL_LIKE });
        self.literal_type_from_properties(t, include, !strings_only && !no_index_signatures)
    }

    /// `shouldDeferIndexType`.
    pub(crate) fn should_defer_index_type(&mut self, t: TypeId) -> bool {
        let f = self.flags(t);
        f.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE)
            || self.is_generic_tuple_type(t)
            || (self.is_generic_mapped_type(t) && self.name_type_from_mapped_type(t).is_some())
            || (f.intersects(TypeFlags::INTERSECTION)
                && self.maybe_type_of_kind(t, TypeFlags::INSTANTIABLE)
                && self.ty(t).types().to_vec().into_iter().any(|m| self.is_empty_anonymous_object_type(m)))
    }

    /// `getIndexTypeForGenericType`: one `keyof T` per `T`.
    pub(crate) fn index_type_for_generic_type(&mut self, t: TypeId, strings_only: bool) -> TypeId {
        if let Some(i) = self.generic.index_types.get(&(t, strings_only)) {
            return *i;
        }
        let i = self.add(Type::new(TypeFlags::INDEX, TypeData::Index { target: t }));
        self.generic.index_types.insert((t, strings_only), i);
        i
    }

    /// `getLiteralTypeFromProperties`.
    fn literal_type_from_properties(&mut self, t: TypeId, include: TypeFlags, include_origin: bool) -> TypeId {
        let key = (t, include, include_origin);
        if let Some(r) = self.generic.properties_types.get(&key) {
            return *r;
        }
        let origin = if (include_origin && self.object_flags(t).intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::REFERENCE)) || self.ty(t).alias.is_some() {
            Some(self.add(Type::new(TypeFlags::INDEX, TypeData::Index { target: t })))
        } else {
            None
        };
        let props = self.get_properties_of_type(t);
        let mut types = Vec::with_capacity(props.len());
        for p in props {
            if self.is_non_public_property(p) {
                types.push(self.never);
                continue;
            }
            types.push(self.literal_type_from_property(p, include));
        }
        if self.flags(t).intersects(TypeFlags::STRUCTURED_TYPE) {
            let apparent = if self.flags(t).intersects(TypeFlags::OBJECT) { t } else { self.apparent_type(t) };
            // An enum object's reverse mapping is no key of it
            // (`enumNumberIndexInfo`, left out by identity).
            let enum_object = matches!(self.ty(apparent).data, TypeData::Object(ObjectKind::Anonymous { .. }))
                && self.ty(apparent).symbol.is_some_and(|s| self.symbols.get(s).flags.intersects(crate::symbol::SymbolFlags::ENUM));
            for info in self.resolve_structured_type_members(apparent).index_infos.clone() {
                if enum_object && info.key == self.number && info.value == self.string && info.readonly && info.declaration.is_none() {
                    continue;
                }
                if self.is_key_type_included(info.key, include) {
                    if info.key == self.string && include.intersects(TypeFlags::NUMBER) {
                        types.push(self.get_union_type(&[self.string, self.number]));
                    } else {
                        types.push(info.key);
                    }
                }
            }
        }
        let r = self.get_union_type_ex(&types, crate::checker::UnionReduction::Literal, None, origin);
        self.generic.properties_types.insert(key, r);
        r
    }

    fn is_key_type_included(&self, key: TypeId, include: TypeFlags) -> bool {
        self.flags(key).intersects(include) || (self.flags(key).intersects(TypeFlags::INTERSECTION) && self.ty(key).types().iter().any(|t| self.is_key_type_included(*t, include)))
    }

    /// A `private` or `protected` member, which `keyof` leaves out.
    fn is_non_public_property(&self, p: crate::symbol::SymbolId) -> bool {
        use oxc_ast::AstKind;
        let Some(d) = self.symbols.get(p).value_declaration else { return false };
        let accessibility = match self.kind(d) {
            AstKind::PropertyDefinition(x) => x.accessibility,
            AstKind::MethodDefinition(x) => x.accessibility,
            AstKind::AccessorProperty(x) => x.accessibility,
            _ => None,
        };
        matches!(accessibility, Some(oxc_ast::ast::TSAccessibility::Private | oxc_ast::ast::TSAccessibility::Protected))
            || matches!(self.kind(d), AstKind::PropertyDefinition(x) if matches!(x.key, oxc_ast::ast::PropertyKey::PrivateIdentifier(_)))
    }

    /// `getIndexedAccessType`, outside any expression: a key the object does
    /// not have reads as `unknown`.
    pub fn get_indexed_access_type(&mut self, object: TypeId, index: TypeId) -> TypeId {
        self.get_indexed_access_type_or_undefined(object, index, None).unwrap_or(self.unknown)
    }

    /// `getIndexedAccessType` for `T[K]` written as a type, where a missing
    /// key is an error.
    pub(crate) fn get_indexed_access_type_for_node(&mut self, object: TypeId, index: TypeId, alias: Option<Alias>) -> TypeId {
        self.get_indexed_access_type_or_undefined(object, index, alias).unwrap_or(self.error)
    }

    /// `getIndexedAccessTypeOrUndefined`, outside any expression.
    pub(crate) fn get_indexed_access_type_or_undefined(&mut self, object: TypeId, index: TypeId, alias: Option<Alias>) -> Option<TypeId> {
        self.get_indexed_access_type_or_undefined_ex(object, index, AF_NONE, None, alias)
    }

    /// `getIndexedAccessTypeOrUndefined`. `access` is the element access
    /// expression the type is read at, which resolves a generic object
    /// eagerly through its constraint and reads the property's flow type.
    pub(crate) fn get_indexed_access_type_or_undefined_ex(
        &mut self,
        object: TypeId,
        index: TypeId,
        flags: u32,
        access: Option<(FileId, NodeId)>,
        alias: Option<Alias>,
    ) -> Option<TypeId> {
        if object == self.wildcard || index == self.wildcard {
            return Some(self.wildcard);
        }
        let object = self.get_reduced_type(object);
        let index = if self.is_string_index_signature_only_type(object)
            && !self.flags(index).intersects(TypeFlags::NULLABLE)
            && self.is_type_assignable_to_kind(index, TypeFlags::STRING | TypeFlags::NUMBER, false)
        {
            self.string
        } else {
            index
        };
        let mut flags = flags;
        if self.options.no_unchecked_indexed_access && flags & AF_EXPRESSION_POSITION != 0 {
            flags |= AF_INCLUDE_UNDEFINED;
        }
        if self.should_defer_indexed_access_type(object, index, access.is_some()) {
            if self.flags(object).intersects(TypeFlags::ANY_OR_UNKNOWN) {
                return Some(object);
            }
            let access_flags = flags & AF_PERSISTENT;
            let key = (object, index, access_flags, alias.clone());
            if let Some(t) = self.generic.indexed_access.get(&key) {
                return Some(*t);
            }
            let mut ty = Type::new(TypeFlags::INDEXED_ACCESS, TypeData::IndexedAccess { object, index, access_flags });
            ty.alias = alias;
            let t = self.add(ty);
            self.generic.indexed_access.insert(key, t);
            return Some(t);
        }
        let apparent = self.reduced_apparent_type(object);
        if self.flags(index).intersects(TypeFlags::UNION) && !self.flags(index).intersects(TypeFlags::BOOLEAN) {
            let members = self.ty(index).types().to_vec();
            let mut types = Vec::with_capacity(members.len());
            for m in members {
                types.push(self.property_type_for_index_type(object, apparent, m, access, flags)?);
            }
            if flags & AF_WRITING != 0 {
                return Some(self.get_intersection_type(&types, alias));
            }
            return Some(self.get_union_type_ex(&types, crate::checker::UnionReduction::Literal, alias, None));
        }
        self.property_type_for_index_type(object, apparent, index, access, flags | AF_CACHE_SYMBOL)
    }

    fn is_string_index_signature_only_type(&mut self, t: TypeId) -> bool {
        let f = self.flags(t);
        if f.intersects(TypeFlags::OBJECT) && !self.is_generic_mapped_type(t) {
            let r = self.resolve_structured_type_members(t);
            return r.properties.is_empty() && r.index_infos.len() == 1 && r.index_infos[0].key == self.string;
        }
        if f.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().all(|m| self.is_string_index_signature_only_type(m));
        }
        false
    }

    /// `shouldDeferIndexedAccessType`: an access in an expression is
    /// resolved through a generic object's constraint unless its index is
    /// generic or it reads past a generic tuple's fixed part.
    fn should_defer_indexed_access_type(&mut self, object: TypeId, index: TypeId, in_expression: bool) -> bool {
        if self.is_generic_index_type(index) {
            return true;
        }
        if in_expression {
            return self.is_generic_tuple_type(object) && !self.index_type_less_than(index, self.total_fixed_element_count(object));
        }
        self.is_generic_object_type(object) && !(self.is_tuple_type(object) && self.index_type_less_than(index, self.total_fixed_element_count(object)))
    }

    fn total_fixed_element_count(&self, t: TypeId) -> usize {
        let TypeData::Object(ObjectKind::Reference { target, .. }) = &self.ty(t).data else { return 0 };
        match &self.ty(*target).data {
            TypeData::Object(ObjectKind::TupleTarget { element_flags, fixed_length, .. }) => {
                let trailing = element_flags.iter().rev().take_while(|f| f.intersects(ElementFlags::FIXED)).count();
                if *fixed_length == element_flags.len() { *fixed_length } else { fixed_length + trailing }
            }
            _ => 0,
        }
    }

    fn index_type_less_than(&self, index: TypeId, limit: usize) -> bool {
        let members = if self.flags(index).intersects(TypeFlags::UNION) { self.ty(index).types().to_vec() } else { vec![index] };
        members.into_iter().all(|t| match &self.ty(t).data {
            TypeData::Literal { value: Literal::Num(bits), .. } => {
                let v = f64::from_bits(*bits);
                v >= 0.0 && v < limit as f64 && v.fract() == 0.0
            }
            TypeData::Literal { value: Literal::Str(s), .. } => s.parse::<usize>().is_ok_and(|v| v.to_string() == *s && v < limit),
            _ => false,
        })
    }

    /// `getPropertyTypeForIndexType`, its diagnostics aside.
    fn property_type_for_index_type(&mut self, original: TypeId, object: TypeId, index: TypeId, access: Option<(FileId, NodeId)>, flags: u32) -> Option<TypeId> {
        let _ = original;
        // `accessExpression`: an access node that is an element access, which
        // alone reads the property's flow type and checks the assignment.
        let access_expression = access.filter(|(f, n)| matches!(self.sem(*f).nodes().kind(*n), oxc_ast::AstKind::ComputedMemberExpression(_)));
        let prop_name = self.property_name_of_type(index);
        if let Some(name) = &prop_name {
            if flags & AF_CONTEXTUAL != 0 {
                return Some(self.get_type_of_property_of_contextual_type_ex(object, name, None).unwrap_or(self.any));
            }
            if let Some(p) = self.get_property_of_type(object, name) {
                if let Some((f, node)) = access_expression {
                    let kind = self.assignment_target_kind(f, node);
                    if self.is_assignment_to_readonly_entity(f, node, p, kind) {
                        return None;
                    }
                    if flags & AF_CACHE_SYMBOL != 0 {
                        self.resolved_symbols.insert(Self::decl(f, node), p);
                    }
                }
                let t = if flags & AF_WRITING != 0 { self.get_write_type_of_symbol(p) } else { self.get_type_of_symbol(p) };
                if let Some((f, node)) = access_expression
                    && self.assignment_target_kind(f, node) != crate::flow::AssignmentKind::Definite
                {
                    return Some(self.get_flow_type_of_reference(f, node, t, None, None));
                }
                return Some(t);
            }
            if self.every_type(object, |c, x| c.is_tuple_type(x)) && crate::properties::is_numeric_literal_name(name) {
                let i = crate::jsnum::string_to_number(name);
                if i < 0.0 {
                    let fixed = self.every_type(object, |c, x| c.tuple_info(x).is_some_and(|t| !t.combined_flags.intersects(ElementFlags::VARIABLE)));
                    if access.is_some() && fixed && flags & AF_ALLOW_MISSING == 0 && self.is_tuple_type(object) {
                        return Some(self.undefined);
                    }
                } else {
                    let missing = (flags & AF_INCLUDE_UNDEFINED != 0).then_some(self.undefined);
                    return Some(self.tuple_element_type_out_of_start_count(object, i, missing));
                }
            }
        }
        if !self.flags(index).intersects(TypeFlags::NULLABLE)
            && self.is_type_assignable_to_kind(index, TypeFlags::STRING_LIKE | TypeFlags::NUMBER_LIKE | TypeFlags::ES_SYMBOL_LIKE, false)
        {
            if self.flags(object).intersects(TypeFlags::ANY | TypeFlags::NEVER) {
                return Some(object);
            }
            let info = self.get_applicable_index_info(object, index).or_else(|| self.get_index_info_of_type(object, self.string));
            if let Some(info) = info {
                if flags & AF_NO_INDEX_SIGNATURES != 0 && info.key != self.number {
                    return None;
                }
                if access.is_some() && info.key == self.string && !self.is_type_assignable_to_kind(index, TypeFlags::STRING | TypeFlags::NUMBER, false) {
                    return Some(if flags & AF_INCLUDE_UNDEFINED != 0 { self.get_union_type(&[info.value, self.undefined]) } else { info.value });
                }
                let own_enum_member = self.ty(object).symbol.is_some_and(|s| {
                    self.symbols.get(s).flags.intersects(crate::symbol::SymbolFlags::REGULAR_ENUM | crate::symbol::SymbolFlags::CONST_ENUM)
                        && self.flags(index).intersects(TypeFlags::ENUM_LITERAL)
                        && self.ty(index).symbol.and_then(|m| self.symbols.get(m).parent) == Some(s)
                });
                if flags & AF_INCLUDE_UNDEFINED != 0 && !own_enum_member {
                    return Some(self.get_union_type(&[info.value, self.undefined]));
                }
                return Some(info.value);
            }
            if self.flags(index).intersects(TypeFlags::NEVER) {
                return Some(self.never);
            }
            if access_expression.is_some() && !self.is_const_enum_object_type(object) {
                if self.is_object_literal_type(object) {
                    if self.options.no_implicit_any && self.flags(index).intersects(TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL) {
                        return Some(self.undefined);
                    }
                    if self.flags(index).intersects(TypeFlags::NUMBER | TypeFlags::STRING) {
                        let props = self.resolve_structured_type_members(object).properties.clone();
                        let mut types: Vec<TypeId> = props.into_iter().map(|p| self.get_type_of_symbol(p)).collect();
                        types.push(self.undefined);
                        return Some(self.get_union_type(&types));
                    }
                }
                return None;
            }
        }
        if flags & AF_ALLOW_MISSING != 0 && self.is_object_literal_type(object) {
            return Some(self.undefined);
        }
        if self.flags(index).intersects(TypeFlags::ANY) {
            return Some(index);
        }
        None
    }

    /// `isConstEnumObjectType`.
    fn is_const_enum_object_type(&self, t: TypeId) -> bool {
        self.object_flags(t).intersects(ObjectFlags::ANONYMOUS)
            && self.ty(t).symbol.is_some_and(|s| self.symbols.get(s).flags.intersects(crate::symbol::SymbolFlags::CONST_ENUM))
    }

    /// `isObjectLiteralType`.
    fn is_object_literal_type(&self, t: TypeId) -> bool {
        self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL)
    }

    /// `getTupleElementTypeOutOfStartCount`: a tuple's rest past its fixed
    /// part, `undefined` where it has none.
    fn tuple_element_type_out_of_start_count(&mut self, t: TypeId, index: f64, missing: Option<TypeId>) -> TypeId {
        self.map_type(t, |c, x| {
            let Some(info) = c.tuple_info(x) else { return c.undefined };
            let Some(rest) = c.element_type_of_slice_of_tuple_type(x, info.fixed_length, 0, false, false) else { return c.undefined };
            match missing {
                Some(m) if index >= c.total_fixed_element_count(x) as f64 => c.get_union_type(&[rest, m]),
                _ => rest,
            }
        })
    }

    /// `getWidenedLiteralType`: a literal as its primitive, where it is fresh
    /// or a union of them.
    pub fn get_widened_literal_type(&mut self, t: TypeId) -> TypeId {
        let f = self.flags(t);
        if f.intersects(TypeFlags::ENUM_LIKE) && self.is_fresh_literal(t) {
            return self.base_type_of_enum_like_type(t);
        }
        if f.intersects(TypeFlags::STRING_LITERAL) && self.is_fresh_literal(t) {
            return self.string;
        }
        if f.intersects(TypeFlags::NUMBER_LITERAL) && self.is_fresh_literal(t) {
            return self.number;
        }
        if f.intersects(TypeFlags::BIG_INT_LITERAL) && self.is_fresh_literal(t) {
            return self.bigint;
        }
        if f.intersects(TypeFlags::BOOLEAN_LITERAL) && self.is_fresh_literal(t) {
            return self.boolean;
        }
        if f.intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            let widened: Vec<TypeId> = members.iter().map(|m| self.get_widened_literal_type(*m)).collect();
            if widened != members {
                return self.get_union_type(&widened);
            }
        }
        t
    }
}
