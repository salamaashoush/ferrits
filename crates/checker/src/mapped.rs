//! Mapped types: `{ [P in K]: T }` from its declaration, its members
//! (`resolveMappedTypeMembers`), its instantiation, homomorphic over a union,
//! an array or a tuple (`instantiateMappedType`), and its keys.

use oxc_ast::AstKind;
use oxc_ast::ast::*;

use crate::checker::Checker;
use crate::mapper::{Mapper, MapperId};
use crate::symbol::{CheckFlags, Decl, FileId, Symbol, SymbolFlags, SymbolId};
use crate::types::*;

const INCLUDE_READONLY: u8 = 1;
const EXCLUDE_READONLY: u8 = 2;
const INCLUDE_OPTIONAL: u8 = 4;
const EXCLUDE_OPTIONAL: u8 = 8;

#[derive(Default, Clone)]
pub(crate) struct MappedLinks {
    type_parameter: Option<TypeId>,
    constraint: Option<TypeId>,
    name_type: Option<Option<TypeId>>,
    template: Option<TypeId>,
    modifiers_type: Option<TypeId>,
    apparent: Option<TypeId>,
}

impl<'a> Checker<'a> {
    fn mapped_parts(&self, t: TypeId) -> (Decl, Option<MapperId>, Option<TypeId>) {
        let TypeData::Object(ObjectKind::Mapped { decl, mapper, target }) = self.ty(t).data else { unreachable!("a mapped type") };
        (decl, mapper, target)
    }

    fn mapped_node(&self, t: TypeId) -> (FileId, &'a TSMappedType<'a>) {
        let (decl, ..) = self.mapped_parts(t);
        let AstKind::TSMappedType(m) = self.kind(decl) else { unreachable!("a mapped type names its syntax") };
        (decl.file, m)
    }

    fn mapped_links(&mut self, t: TypeId) -> &mut MappedLinks {
        self.generic.mapped.entry(t).or_default()
    }

    /// `getTypeFromMappedTypeNode`.
    pub(crate) fn type_from_mapped_type_node(&mut self, f: FileId, node: &'a TSMappedType<'a>) -> TypeId {
        let decl = Self::decl(f, node.node_id());
        if let Some(t) = self.generic.mapped_by_decl.get(&decl) {
            return *t;
        }
        let mut ty = Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Mapped { decl, mapper: None, target: None }));
        ty.object_flags = ObjectFlags::MAPPED;
        ty.alias = self.alias_for_type_node(f, node.node_id());
        let t = self.add(ty);
        self.generic.mapped_by_decl.insert(decl, t);
        self.constraint_type_from_mapped_type(t);
        t
    }

    /// `getTypeParameterFromMappedType`.
    pub(crate) fn type_parameter_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        if let Some(tp) = self.mapped_links(t).type_parameter {
            return tp;
        }
        let (f, node) = self.mapped_node(t);
        let tp = match self.binding_symbol(f, &node.key) {
            Some(sym) => self.declared_type_of_type_parameter(sym),
            None => self.error,
        };
        if let TypeData::TypeParameter { constraint, .. } = &self.ty(tp).data
            && constraint.is_none()
        {
            let c = self.get_type_from_type_node(f, &node.constraint);
            let c = if self.flags(c).intersects(TypeFlags::ANY) && c != self.error { self.string_number_symbol } else { c };
            if let TypeData::TypeParameter { constraint, .. } = &mut self.types[tp.0 as usize].data {
                *constraint = Some(c);
            }
        }
        self.mapped_links(t).type_parameter = Some(tp);
        tp
    }

    /// `getConstraintTypeFromMappedType`.
    pub(crate) fn constraint_type_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        if let Some(c) = self.mapped_links(t).constraint {
            return c;
        }
        let tp = self.type_parameter_from_mapped_type(t);
        let c = self.constraint_of_type_parameter(tp).unwrap_or(self.error);
        self.mapped_links(t).constraint = Some(c);
        c
    }

    /// `getNameTypeFromMappedType`.
    pub(crate) fn name_type_from_mapped_type(&mut self, t: TypeId) -> Option<TypeId> {
        if let Some(n) = self.mapped_links(t).name_type {
            return n;
        }
        let (f, node) = self.mapped_node(t);
        let (_, mapper, _) = self.mapped_parts(t);
        let n = node.name_type.as_ref().map(|n| {
            let x = self.get_type_from_type_node(f, n);
            self.instantiate_type(x, mapper)
        });
        self.mapped_links(t).name_type = Some(n);
        n
    }

    /// `getTemplateTypeFromMappedType`.
    pub(crate) fn template_type_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        if let Some(x) = self.mapped_links(t).template {
            return x;
        }
        let (f, node) = self.mapped_node(t);
        let (_, mapper, _) = self.mapped_parts(t);
        let x = match &node.type_annotation {
            Some(a) => {
                let base = self.get_type_from_type_node(f, a);
                let optional = self.mapped_type_modifiers(t) & INCLUDE_OPTIONAL != 0;
                let base = if optional { self.add_optionality_ex(base) } else { base };
                self.instantiate_type(base, mapper)
            }
            None => self.error,
        };
        self.mapped_links(t).template = Some(x);
        x
    }

    /// `getMappedTypeModifiers`.
    fn mapped_type_modifiers(&self, t: TypeId) -> u8 {
        let (_, node) = self.mapped_node(t);
        let mut m = 0;
        if let Some(r) = node.readonly {
            m |= if r == TSMappedTypeModifierOperator::Minus { EXCLUDE_READONLY } else { INCLUDE_READONLY };
        }
        if let Some(o) = node.optional {
            m |= if o == TSMappedTypeModifierOperator::Minus { EXCLUDE_OPTIONAL } else { INCLUDE_OPTIONAL };
        }
        m
    }

    /// `getMappedTypeOptionality`.
    fn mapped_type_optionality(&self, t: TypeId) -> i32 {
        let m = self.mapped_type_modifiers(t);
        if m & EXCLUDE_OPTIONAL != 0 {
            -1
        } else if m & INCLUDE_OPTIONAL != 0 {
            1
        } else {
            0
        }
    }

    /// `getCombinedMappedTypeOptionality`.
    fn combined_mapped_type_optionality(&mut self, t: TypeId) -> i32 {
        if self.object_flags(t).intersects(ObjectFlags::MAPPED) {
            let o = self.mapped_type_optionality(t);
            if o != 0 {
                return o;
            }
            let m = self.modifiers_type_from_mapped_type(t);
            return self.combined_mapped_type_optionality(m);
        }
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            let first = self.combined_mapped_type_optionality(members[0]);
            for m in &members[1..] {
                if self.combined_mapped_type_optionality(*m) != first {
                    return 0;
                }
            }
            return first;
        }
        0
    }

    /// `isMappedTypeWithKeyofConstraintDeclaration`.
    pub(crate) fn is_mapped_type_with_keyof_constraint_declaration(&self, t: TypeId) -> bool {
        let (_, node) = self.mapped_node(t);
        matches!(&node.constraint, TSType::TSTypeOperatorType(o) if o.operator == TSTypeOperatorOperator::Keyof)
    }

    /// `getModifiersTypeFromMappedType`: the `T` of a `keyof T` the keys
    /// come from, whose properties' modifiers the mapped type keeps.
    pub(crate) fn modifiers_type_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        if let Some(m) = self.mapped_links(t).modifiers_type {
            return m;
        }
        let (f, node) = self.mapped_node(t);
        let (decl, mapper, _) = self.mapped_parts(t);
        let m = if let TSType::TSTypeOperatorType(o) = &node.constraint
            && o.operator == TSTypeOperatorOperator::Keyof
        {
            let x = self.get_type_from_type_node(f, &o.type_annotation);
            self.instantiate_type(x, mapper)
        } else {
            let declared = self.generic.mapped_by_decl.get(&decl).copied().unwrap_or(t);
            let constraint = self.constraint_type_from_mapped_type(declared);
            let extended =
                if self.flags(constraint).intersects(TypeFlags::TYPE_PARAMETER) { self.constraint_of_type_parameter(constraint) } else { Some(constraint) };
            match extended.map(|e| self.ty(e).data.clone()) {
                Some(TypeData::Index { target }) => self.instantiate_type(target, mapper),
                _ => self.unknown,
            }
        };
        self.mapped_links(t).modifiers_type = Some(m);
        m
    }

    /// `getHomomorphicTypeVariable`: the `T` of `{ [P in keyof T]: X }`.
    fn homomorphic_type_variable(&mut self, t: TypeId) -> Option<TypeId> {
        let c = self.constraint_type_from_mapped_type(t);
        if let TypeData::Index { target } = self.ty(c).data {
            let v = self.actual_type_variable(target);
            if self.flags(v).intersects(TypeFlags::TYPE_PARAMETER) {
                return Some(v);
            }
        }
        None
    }

    /// `isGenericMappedType`.
    pub(crate) fn is_generic_mapped_type(&mut self, t: TypeId) -> bool {
        if !self.object_flags(t).intersects(ObjectFlags::MAPPED) {
            return false;
        }
        let constraint = self.constraint_type_from_mapped_type(t);
        if self.is_generic_index_type(constraint) {
            return true;
        }
        if let Some(name) = self.name_type_from_mapped_type(t) {
            let tp = self.type_parameter_from_mapped_type(t);
            let m = self.mapper(Mapper::Array { sources: vec![tp], targets: vec![constraint] });
            let n = self.instantiate_type(name, Some(m));
            return self.is_generic_index_type(n);
        }
        false
    }

    /// `getMappedTypeNameTypeKind` is remapping: an `as` clause that is not
    /// a filter of the keys.
    pub(crate) fn mapped_type_name_type_is_remapping(&mut self, t: TypeId) -> bool {
        let Some(name) = self.name_type_from_mapped_type(t) else { return false };
        let tp = self.type_parameter_from_mapped_type(t);
        !self.is_type_assignable_to(name, tp)
    }

    /// `resolveMappedTypeMembers`.
    pub(crate) fn resolve_mapped_type_members(&mut self, t: TypeId) -> Resolved {
        self.resolved.insert(t, Resolved::default());
        let tp = self.type_parameter_from_mapped_type(t);
        let constraint = self.constraint_type_from_mapped_type(t);
        let (_, mapper, target) = self.mapped_parts(t);
        let mapped_type = target.unwrap_or(t);
        let name_type = self.name_type_from_mapped_type(mapped_type);
        let link_declarations = !self.mapped_type_name_type_is_remapping(mapped_type);
        let template = self.template_type_from_mapped_type(mapped_type);
        let modifiers_type = {
            let m = self.modifiers_type_from_mapped_type(t);
            self.apparent_type(m)
        };
        let modifiers = self.mapped_type_modifiers(t);
        let mut r = Resolved::default();
        let mut by_name: rustc_hash::FxHashMap<String, SymbolId> = rustc_hash::FxHashMap::default();
        let mut add_member = |c: &mut Self, r: &mut Resolved, key_type: TypeId, prop_name_type: TypeId| {
            if let Some(name) = c.property_name_of_type(prop_name_type) {
                if let Some(existing) = by_name.get(&name).copied() {
                    let (nt, kt) = {
                        let l = c.links(existing);
                        (l.name_type, l.key_type)
                    };
                    let nt = c.get_union_type(&[nt.unwrap_or(prop_name_type), prop_name_type]);
                    let kt = c.get_union_type(&[kt.unwrap_or(key_type), key_type]);
                    let l = c.links(existing);
                    l.name_type = Some(nt);
                    l.key_type = Some(kt);
                    return;
                }
                let modifiers_prop = c.property_name_of_type(key_type).and_then(|n| c.get_property_of_type(modifiers_type, &n));
                let prop_optional = modifiers_prop.is_some_and(|p| c.symbols.get(p).flags.intersects(SymbolFlags::OPTIONAL));
                let is_optional = modifiers & INCLUDE_OPTIONAL != 0 || (modifiers & EXCLUDE_OPTIONAL == 0 && prop_optional);
                let is_readonly = modifiers & INCLUDE_READONLY != 0
                    || (modifiers & EXCLUDE_READONLY == 0 && modifiers_prop.is_some_and(|p| c.is_readonly_symbol_for_mapping(p)));
                let strip_optional = !is_optional && prop_optional;
                let mut sym = Symbol::new(SymbolFlags::PROPERTY | if is_optional { SymbolFlags::OPTIONAL } else { SymbolFlags::NONE }, name.clone());
                sym.check_flags = CheckFlags::MAPPED
                    | if is_readonly { CheckFlags::READONLY } else { CheckFlags::NONE }
                    | if strip_optional { CheckFlags::STRIP_OPTIONAL } else { CheckFlags::NONE };
                if let Some(p) = modifiers_prop
                    && link_declarations
                {
                    sym.declarations = c.symbols.get(p).declarations.clone();
                    sym.value_declaration = c.symbols.get(p).value_declaration;
                }
                let id = c.symbols.add(sym);
                let l = c.links(id);
                l.containing_type = Some(t);
                l.name_type = Some(prop_name_type);
                l.key_type = Some(key_type);
                l.synthetic_origin = modifiers_prop;
                by_name.insert(name, id);
                r.properties.push(id);
            } else if c.is_valid_index_key_type(prop_name_type) || c.flags(prop_name_type).intersects(TypeFlags::ANY | TypeFlags::ENUM) {
                let pf = c.flags(prop_name_type);
                let index_key = if pf.intersects(TypeFlags::ANY | TypeFlags::STRING) {
                    c.string
                } else if pf.intersects(TypeFlags::NUMBER | TypeFlags::ENUM) {
                    c.number
                } else {
                    prop_name_type
                };
                let m = c.append_type_mapping(mapper, tp, key_type);
                let prop_type = c.instantiate_type(template, Some(m));
                let readonly = modifiers & INCLUDE_READONLY != 0
                    || (modifiers & EXCLUDE_READONLY == 0 && c.applicable_index_info_for_key(modifiers_type, prop_name_type).is_some_and(|i| i.readonly));
                match r.index_infos.iter_mut().find(|i| i.key == index_key) {
                    Some(existing) => {
                        existing.value = c.get_union_type(&[existing.value, prop_type]);
                        existing.readonly = existing.readonly && readonly;
                    }
                    None => r.index_infos.push(IndexInfo { key: index_key, value: prop_type, readonly, declaration: None }),
                }
            }
        };
        let mut add_key = |c: &mut Self, r: &mut Resolved, key_type: TypeId| {
            let prop_name_type = match name_type {
                Some(n) => {
                    let m = c.append_type_mapping(mapper, tp, key_type);
                    c.instantiate_type(n, Some(m))
                }
                None => key_type,
            };
            let members = if c.flags(prop_name_type).intersects(TypeFlags::UNION) { c.ty(prop_name_type).types().to_vec() } else { vec![prop_name_type] };
            for m in members {
                add_member(c, r, key_type, m);
            }
        };
        if self.is_mapped_type_with_keyof_constraint_declaration(t) {
            let keys = self.mapped_type_property_key_types(modifiers_type, false);
            for k in keys {
                add_key(self, &mut r, k);
            }
        } else {
            let lower = self.lower_bound_of_key_type(constraint);
            let members = if self.flags(lower).intersects(TypeFlags::UNION) { self.ty(lower).types().to_vec() } else { vec![lower] };
            for k in members {
                add_key(self, &mut r, k);
            }
        }
        r
    }

    fn is_readonly_symbol_for_mapping(&self, p: SymbolId) -> bool {
        let s = self.symbols.get(p);
        if s.check_flags.intersects(CheckFlags::READONLY) {
            return true;
        }
        s.value_declaration.is_some_and(|d| match self.kind(d) {
            AstKind::TSPropertySignature(x) => x.readonly,
            AstKind::PropertyDefinition(x) => x.readonly,
            _ => false,
        })
    }

    /// `isValidIndexKeyType`.
    pub(crate) fn is_valid_index_key_type(&mut self, t: TypeId) -> bool {
        let f = self.flags(t);
        f.intersects(TypeFlags::STRING | TypeFlags::NUMBER | TypeFlags::ES_SYMBOL)
            || self.is_pattern_literal_type(t)
            || (f.intersects(TypeFlags::INTERSECTION)
                && !self.is_generic_type(t)
                && self.ty(t).types().to_vec().into_iter().any(|m| self.is_valid_index_key_type(m)))
    }

    /// The index signature of a type a key type reads, for modifiers.
    fn applicable_index_info_for_key(&mut self, t: TypeId, key: TypeId) -> Option<IndexInfo> {
        if !self.flags(t).intersects(TypeFlags::STRUCTURED_TYPE) {
            return None;
        }
        let r = self.resolve_structured_type_members(t);
        let kf = self.flags(key);
        if kf.intersects(TypeFlags::NUMBER_LIKE)
            && let Some(i) = r.index_infos.iter().find(|i| i.key == self.number)
        {
            return Some(i.clone());
        }
        r.index_infos.iter().find(|i| i.key == self.string).cloned()
    }

    /// `forEachMappedTypePropertyKeyTypeAndIndexSignatureKeyType`, collected.
    fn mapped_type_property_key_types(&mut self, t: TypeId, strings_only: bool) -> Vec<TypeId> {
        let mut out = Vec::new();
        for p in self.get_properties_of_type(t) {
            let lt = self.literal_type_from_property(p, TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL);
            out.push(lt);
        }
        if self.flags(t).intersects(TypeFlags::ANY) {
            out.push(self.string);
        } else if self.flags(t).intersects(TypeFlags::STRUCTURED_TYPE) {
            for info in self.resolve_structured_type_members(t).index_infos {
                if !strings_only || self.flags(info.key).intersects(TypeFlags::STRING | TypeFlags::TEMPLATE_LITERAL) {
                    out.push(info.key);
                }
            }
        }
        out
    }

    /// `getLiteralTypeFromProperty`.
    pub(crate) fn literal_type_from_property(&mut self, p: SymbolId, include: TypeFlags) -> TypeId {
        let t = match self.links.get(&p).and_then(|l| l.name_type) {
            Some(t) => t,
            None => {
                let name = self.symbols.get(p).name.clone();
                let numeric_declaration = self.symbols.get(p).value_declaration.is_some_and(|d| self.declared_with_numeric_name(d));
                if numeric_declaration && let Ok(v) = name.parse::<f64>() {
                    self.get_literal_type(Literal::num(v))
                } else {
                    self.get_literal_type(Literal::Str(name))
                }
            }
        };
        if self.flags(t).intersects(include) { t } else { self.never }
    }

    fn declared_with_numeric_name(&self, d: Decl) -> bool {
        match self.kind(d) {
            AstKind::TSPropertySignature(p) => matches!(p.key, PropertyKey::NumericLiteral(_)),
            AstKind::PropertyDefinition(p) => matches!(p.key, PropertyKey::NumericLiteral(_)),
            AstKind::ObjectProperty(p) => matches!(p.key, PropertyKey::NumericLiteral(_)),
            AstKind::MethodDefinition(m) => matches!(m.key, PropertyKey::NumericLiteral(_)),
            AstKind::TSMethodSignature(m) => matches!(m.key, PropertyKey::NumericLiteral(_)),
            _ => false,
        }
    }

    /// `getTypeOfMappedSymbol`.
    pub(crate) fn type_of_mapped_symbol(&mut self, s: SymbolId) -> TypeId {
        let (containing, key) = {
            let l = self.links(s);
            (l.containing_type, l.key_type)
        };
        let (Some(mapped), Some(key)) = (containing, key) else { return self.error };
        let (_, mapper, target) = self.mapped_parts(mapped);
        let template = self.template_type_from_mapped_type(target.unwrap_or(mapped));
        let tp = self.type_parameter_from_mapped_type(mapped);
        let m = self.append_type_mapping(mapper, tp, key);
        let prop_type = self.instantiate_type(template, Some(m));
        let sym = self.symbols.get(s).clone();
        if sym.flags.intersects(SymbolFlags::OPTIONAL) && !self.maybe_type_of_kind(prop_type, TypeFlags::UNDEFINED | TypeFlags::VOID) {
            self.add_optionality_ex(prop_type)
        } else if sym.check_flags.intersects(CheckFlags::STRIP_OPTIONAL) {
            self.get_type_with_facts(prop_type, crate::facts::TypeFacts::NE_UNDEFINED)
        } else {
            prop_type
        }
    }

    /// `getLowerBoundOfKeyType`.
    pub(crate) fn lower_bound_of_key_type(&mut self, t: TypeId) -> TypeId {
        match self.ty(t).data.clone() {
            TypeData::Index { target } => {
                let a = self.apparent_type(target);
                self.get_index_type(a)
            }
            TypeData::Conditional { root, check, mapper, .. } => {
                if self.generic.roots[root as usize].is_distributive {
                    let constraint = self.lower_bound_of_key_type(check);
                    if constraint != check {
                        let root_check = self.generic.roots[root as usize].check;
                        let unary = self.mapper(Mapper::Array { sources: vec![root_check], targets: vec![constraint] });
                        let m = match mapper {
                            Some(m) => self.mapper(Mapper::Merged(unary, m)),
                            None => unary,
                        };
                        return self.conditional_type_instantiation(t, m, false, None);
                    }
                }
                t
            }
            TypeData::Union { types, .. } => {
                let mapped: Vec<TypeId> = types.iter().map(|x| self.lower_bound_of_key_type(*x)).collect();
                self.get_union_type_ex(&mapped, crate::checker::UnionReduction::None, None, None)
            }
            TypeData::Intersection { types } => {
                if types.len() == 2
                    && self.flags(types[0]).intersects(TypeFlags::STRING | TypeFlags::NUMBER | TypeFlags::BIG_INT)
                    && self.is_empty_anonymous_object_type(types[1])
                {
                    return t;
                }
                let mapped: Vec<TypeId> = types.iter().map(|x| self.lower_bound_of_key_type(*x)).collect();
                self.get_intersection_type(&mapped, None)
            }
            _ => t,
        }
    }

    /// `instantiateMappedType`.
    pub(crate) fn instantiate_mapped_type(&mut self, t: TypeId, m: MapperId, alias: Option<Alias>) -> TypeId {
        let variable = self.homomorphic_type_variable(t);
        if let Some(v) = variable {
            let mapped_variable = self.instantiate_type(v, Some(m));
            if v != mapped_variable {
                let reduced = self.get_reduced_type(mapped_variable);
                let members = if self.flags(reduced).intersects(TypeFlags::UNION) { self.ty(reduced).types().to_vec() } else { vec![reduced] };
                let mut parts = Vec::with_capacity(members.len());
                for s in members {
                    parts.push(self.instantiate_mapped_constituent(t, v, s, m));
                }
                return if self.flags(reduced).intersects(TypeFlags::UNION) {
                    match alias {
                        Some(a) => self.get_union_type_ex(&parts, crate::checker::UnionReduction::Literal, Some(a), None),
                        None => self.get_union_type(&parts),
                    }
                } else {
                    parts[0]
                };
            }
        }
        let c = self.constraint_type_from_mapped_type(t);
        if self.instantiate_type(c, Some(m)) == self.wildcard {
            return self.wildcard;
        }
        self.instantiate_anonymous_mapped(t, m, alias)
    }

    fn instantiate_mapped_constituent(&mut self, t: TypeId, v: TypeId, s: TypeId, m: MapperId) -> TypeId {
        let sf = self.flags(s);
        if !sf.intersects(TypeFlags::ANY_OR_UNKNOWN | TypeFlags::INSTANTIABLE_NON_PRIMITIVE | TypeFlags::OBJECT | TypeFlags::INTERSECTION)
            || s == self.wildcard
            || s == self.error
        {
            return s;
        }
        let (_, node) = self.mapped_node(t);
        if node.name_type.is_none() {
            let has_array_constraint = sf.intersects(TypeFlags::ANY)
                && self.constraint_of_type_parameter(v).is_some_and(|c| self.every_type(c, |c, x| c.array_element_type(x).is_some() || c.is_tuple_type(x)));
            if self.array_element_type(s).is_some() || has_array_constraint {
                let pm = self.prepend_type_mapping(v, s, Some(m));
                return self.instantiate_mapped_array_type(s, t, pm);
            }
            if self.is_tuple_type(s) {
                return self.instantiate_mapped_tuple_type(s, t, v, m);
            }
            if sf.intersects(TypeFlags::INTERSECTION) && self.ty(s).types().iter().all(|x| self.array_element_type(*x).is_some() || self.is_tuple_type(*x)) {
                let members = self.ty(s).types().to_vec();
                let parts: Vec<TypeId> = members.into_iter().map(|x| self.instantiate_mapped_constituent(t, v, x, m)).collect();
                return self.get_intersection_type(&parts, None);
            }
        }
        let pm = self.prepend_type_mapping(v, s, Some(m));
        self.instantiate_anonymous_mapped(t, pm, None)
    }

    fn instantiate_mapped_array_type(&mut self, array: TypeId, mapped: TypeId, m: MapperId) -> TypeId {
        let element = self.instantiate_mapped_type_template(mapped, self.number, true, m);
        if element == self.error {
            return self.error;
        }
        let readonly = self.modified_readonly_state(self.is_readonly_array_type(array), self.mapped_type_modifiers(mapped));
        self.create_array_type(element, readonly)
    }

    fn instantiate_mapped_tuple_type(&mut self, tuple: TypeId, mapped: TypeId, v: TypeId, m: MapperId) -> TypeId {
        let TypeData::Object(ObjectKind::Reference { target, args }) = self.ty(tuple).data.clone() else { return tuple };
        let TypeData::Object(ObjectKind::TupleTarget { element_flags, fixed_length, readonly, labels, .. }) = self.ty(target).data.clone() else {
            return tuple;
        };
        let fixed_mapper = if fixed_length != 0 { self.prepend_type_mapping(v, tuple, Some(m)) } else { m };
        let modifiers = self.mapped_type_modifiers(mapped);
        let mut new_flags = element_flags.clone();
        let mut new_types = Vec::with_capacity(args.len());
        for (i, e) in args.iter().enumerate() {
            let flags = element_flags[i];
            let x = if i < fixed_length {
                let key = self.get_literal_type(Literal::Str(i.to_string()));
                self.instantiate_mapped_type_template(mapped, key, flags.intersects(ElementFlags::OPTIONAL), fixed_mapper)
            } else if flags.intersects(ElementFlags::VARIADIC) {
                let pm = self.prepend_type_mapping(v, *e, Some(m));
                self.instantiate_type(mapped, Some(pm))
            } else {
                let arr = self.create_array_type(*e, false);
                let pm = self.prepend_type_mapping(v, arr, Some(m));
                let x = self.instantiate_type(mapped, Some(pm));
                self.array_element_type(x).unwrap_or(self.unknown)
            };
            if modifiers & INCLUDE_OPTIONAL != 0 {
                if flags.intersects(ElementFlags::REQUIRED) {
                    new_flags[i] = ElementFlags::OPTIONAL;
                }
            } else if modifiers & EXCLUDE_OPTIONAL != 0 && flags.intersects(ElementFlags::OPTIONAL) {
                new_flags[i] = ElementFlags::REQUIRED;
            }
            new_types.push(x);
        }
        if new_types.contains(&self.error) {
            return self.error;
        }
        let readonly = self.modified_readonly_state(readonly, modifiers);
        self.create_tuple_type(new_types, new_flags, readonly, labels)
    }

    fn instantiate_mapped_type_template(&mut self, t: TypeId, key: TypeId, is_optional: bool, m: MapperId) -> TypeId {
        let tp = self.type_parameter_from_mapped_type(t);
        let template_mapper = self.append_type_mapping(Some(m), tp, key);
        let (_, _, target) = self.mapped_parts(t);
        let template = self.template_type_from_mapped_type(target.unwrap_or(t));
        let prop = self.instantiate_type(template, Some(template_mapper));
        let modifiers = self.mapped_type_modifiers(t);
        if modifiers & INCLUDE_OPTIONAL != 0 && !self.maybe_type_of_kind(prop, TypeFlags::UNDEFINED | TypeFlags::VOID) {
            self.add_optionality_ex(prop)
        } else if modifiers & EXCLUDE_OPTIONAL != 0 && is_optional {
            self.get_type_with_facts(prop, crate::facts::TypeFacts::NE_UNDEFINED)
        } else {
            prop
        }
    }

    fn modified_readonly_state(&self, state: bool, modifiers: u8) -> bool {
        if modifiers & INCLUDE_READONLY != 0 {
            true
        } else if modifiers & EXCLUDE_READONLY != 0 {
            false
        } else {
            state
        }
    }

    fn is_readonly_array_type(&self, t: TypeId) -> bool {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => self.ty(*target).symbol.is_some_and(|s| self.symbols.get(s).name == "ReadonlyArray"),
            _ => false,
        }
    }

    /// `instantiateAnonymousType` for a mapped type: a fresh copy of its type
    /// parameter whose constraint sees the mapper.
    fn instantiate_anonymous_mapped(&mut self, t: TypeId, m: MapperId, alias: Option<Alias>) -> TypeId {
        let (decl, _, target) = self.mapped_parts(t);
        let target = target.unwrap_or(t);
        let original_tp = self.type_parameter_from_mapped_type(t);
        let mut fresh = self.ty(original_tp).clone();
        fresh.data = TypeData::TypeParameter { constraint: None, is_this: false, target: Some(original_tp), mapper: None };
        let fresh = self.add(fresh);
        let own = self.mapper(Mapper::Array { sources: vec![original_tp], targets: vec![fresh] });
        let combined = self.mapper(Mapper::Composite(own, m));
        if let TypeData::TypeParameter { mapper, .. } = &mut self.types[fresh.0 as usize].data {
            *mapper = Some(combined);
        }
        let mut ty = self.ty(t).clone();
        ty.data = TypeData::Object(ObjectKind::Mapped { decl, mapper: Some(combined), target: Some(target) });
        ty.object_flags |= ObjectFlags::INSTANTIATED;
        ty.alias = alias.or_else(|| {
            let a = self.ty(t).alias.clone()?;
            Some(Alias { symbol: a.symbol, args: a.args.iter().map(|x| self.instantiate_type(*x, Some(m))).collect() })
        });
        let id = self.add(ty);
        self.mapped_links(id).type_parameter = Some(fresh);
        id
    }

    /// `getIndexTypeForMappedType`.
    pub(crate) fn index_type_for_mapped_type(&mut self, t: TypeId, no_index_signatures: bool) -> TypeId {
        let tp = self.type_parameter_from_mapped_type(t);
        let constraint = self.constraint_type_from_mapped_type(t);
        let (_, mapper, target) = self.mapped_parts(t);
        let name_type = self.name_type_from_mapped_type(target.unwrap_or(t));
        if name_type.is_none() && !no_index_signatures {
            return constraint;
        }
        let mut keys = Vec::new();
        let mut add = |c: &mut Self, key: TypeId| {
            let n = match name_type {
                Some(n) => {
                    let m = c.append_type_mapping(mapper, tp, key);
                    c.instantiate_type(n, Some(m))
                }
                None => key,
            };
            keys.push(if n == c.string { c.get_union_type(&[c.string, c.number]) } else { n });
        };
        if self.is_generic_index_type(constraint) {
            if self.is_mapped_type_with_keyof_constraint_declaration(t) {
                return self.index_type_for_generic_type(t, false);
            }
            let members = if self.flags(constraint).intersects(TypeFlags::UNION) { self.ty(constraint).types().to_vec() } else { vec![constraint] };
            for k in members {
                add(self, k);
            }
        } else if self.is_mapped_type_with_keyof_constraint_declaration(t) {
            let m = self.modifiers_type_from_mapped_type(t);
            let modifiers_type = self.apparent_type(m);
            for k in self.mapped_type_property_key_types(modifiers_type, false) {
                add(self, k);
            }
        } else {
            let lower = self.lower_bound_of_key_type(constraint);
            let members = if self.flags(lower).intersects(TypeFlags::UNION) { self.ty(lower).types().to_vec() } else { vec![lower] };
            for k in members {
                add(self, k);
            }
        }
        let u = self.get_union_type(&keys);
        let result = if no_index_signatures { self.filter_type(u, |c, x| !c.flags(x).intersects(TypeFlags::ANY | TypeFlags::STRING)) } else { u };
        if self.flags(result).intersects(TypeFlags::UNION)
            && self.flags(constraint).intersects(TypeFlags::UNION)
            && self.ty(result).types() == self.ty(constraint).types()
        {
            return constraint;
        }
        result
    }

    /// `isMappedTypeGenericIndexedAccess`.
    pub(crate) fn is_mapped_type_generic_indexed_access(&mut self, t: TypeId) -> bool {
        let TypeData::IndexedAccess { object, index } = self.ty(t).data else { return false };
        if !self.object_flags(object).intersects(ObjectFlags::MAPPED) {
            return false;
        }
        let (_, node) = self.mapped_node(object);
        !self.is_generic_mapped_type(object)
            && self.is_generic_index_type(index)
            && self.mapped_type_modifiers(object) & EXCLUDE_OPTIONAL == 0
            && node.name_type.is_none()
    }

    /// `substituteIndexedMappedType`: `{ [P in K]: E }[X]` as `E` with `P`
    /// replaced by `X`.
    pub(crate) fn substitute_indexed_mapped_type(&mut self, object: TypeId, index: TypeId) -> TypeId {
        let tp = self.type_parameter_from_mapped_type(object);
        let unary = self.mapper(Mapper::Array { sources: vec![tp], targets: vec![index] });
        let (_, mapper, target) = self.mapped_parts(object);
        let template_mapper = self.combine_mappers(mapper, unary);
        let template = self.template_type_from_mapped_type(target.unwrap_or(object));
        let instantiated = self.instantiate_type(template, Some(template_mapper));
        let mut is_optional = self.mapped_type_optionality(object) > 0;
        if !is_optional {
            if self.is_generic_type(object) {
                let m = self.modifiers_type_from_mapped_type(object);
                is_optional = self.combined_mapped_type_optionality(m) > 0;
            } else {
                is_optional = self.could_access_optional_property(object, index);
            }
        }
        if is_optional { self.add_optionality_ex(instantiated) } else { instantiated }
    }

    fn could_access_optional_property(&mut self, object: TypeId, index: TypeId) -> bool {
        let Some(ic) = self.base_constraint_of_type(index) else { return false };
        let props = self.get_properties_of_type(object);
        props.into_iter().any(|p| {
            self.symbols.get(p).flags.intersects(SymbolFlags::OPTIONAL) && {
                let lt = self.literal_type_from_property(p, TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL);
                self.is_type_assignable_to(lt, ic)
            }
        })
    }

    /// `getApparentTypeOfMappedType`.
    pub(crate) fn apparent_type_of_mapped_type(&mut self, t: TypeId) -> TypeId {
        if let Some(a) = self.mapped_links(t).apparent {
            return a;
        }
        self.mapped_links(t).apparent = Some(t);
        let (_, mapper, target) = self.mapped_parts(t);
        let target = target.unwrap_or(t);
        let mut result = t;
        let variable = self.homomorphic_type_variable(target);
        let (_, node) = self.mapped_node(target);
        if let Some(v) = variable
            && node.name_type.is_none()
        {
            let modifiers_type = self.modifiers_type_from_mapped_type(t);
            let base = if self.is_generic_mapped_type(modifiers_type) {
                Some(self.apparent_type_of_mapped_type(modifiers_type))
            } else {
                self.base_constraint_of_type(modifiers_type)
            };
            if let Some(b) = base
                && self.every_type(b, |c, x| c.array_element_type(x).is_some() || c.is_tuple_type(x))
            {
                let pm = self.prepend_type_mapping(v, b, mapper);
                result = self.instantiate_type(target, Some(pm));
            }
        }
        self.mapped_links(t).apparent = Some(result);
        result
    }

    /// A generic mapped type as `tsc` prints it, `{ [P in K]: T; }`.
    pub(crate) fn print_mapped(&mut self, t: TypeId, seen: &mut Vec<TypeId>) -> String {
        let (_, node) = self.mapped_node(t);
        let tp = self.type_parameter_from_mapped_type(t);
        let name = self.ty(tp).symbol.map(|s| self.symbols.get(s).name.clone()).unwrap_or_default();
        let declared_constraint = self.constraint_type_from_mapped_type(t);
        let constraint = if self.is_mapped_type_with_keyof_constraint_declaration(t) && self.is_generic_index_type(declared_constraint) {
            let m = self.modifiers_type_from_mapped_type(t);
            format!("keyof {}", self.print_type_in(m, seen))
        } else {
            let c = self.constraint_type_from_mapped_type(t);
            self.print_type_in(c, seen)
        };
        let readonly = match node.readonly {
            Some(TSMappedTypeModifierOperator::Plus) => "+readonly ",
            Some(TSMappedTypeModifierOperator::Minus) => "-readonly ",
            Some(TSMappedTypeModifierOperator::True) => "readonly ",
            None => "",
        };
        let optional = match node.optional {
            Some(TSMappedTypeModifierOperator::Plus) => "+?",
            Some(TSMappedTypeModifierOperator::Minus) => "-?",
            Some(TSMappedTypeModifierOperator::True) => "?",
            None => "",
        };
        let name_type = self.name_type_from_mapped_type(t).map(|n| format!(" as {}", self.print_type_in(n, seen))).unwrap_or_default();
        let mut template = self.template_type_from_mapped_type(t);
        if self.mapped_type_modifiers(t) & INCLUDE_OPTIONAL != 0 {
            template = self.remove_undefined(template);
        }
        let template = self.print_type_in(template, seen);
        format!("{{ {readonly}[{name} in {constraint}{name_type}]{optional}: {template}; }}")
    }

    // ----------------------------------------------------------- mappers

    /// `prependTypeMapping`.
    pub(crate) fn prepend_type_mapping(&mut self, source: TypeId, target: TypeId, m: Option<MapperId>) -> MapperId {
        let unary = self.mapper(Mapper::Array { sources: vec![source], targets: vec![target] });
        match m {
            Some(m) => self.mapper(Mapper::Merged(unary, m)),
            None => unary,
        }
    }

    /// `appendTypeMapping`.
    pub(crate) fn append_type_mapping(&mut self, m: Option<MapperId>, source: TypeId, target: TypeId) -> MapperId {
        let unary = self.mapper(Mapper::Array { sources: vec![source], targets: vec![target] });
        match m {
            Some(m) => self.mapper(Mapper::Merged(m, unary)),
            None => unary,
        }
    }

    /// `addOptionality` for a property: `T | undefined`.
    pub(crate) fn add_optionality_ex(&mut self, t: TypeId) -> TypeId {
        if t == self.undefined || self.maybe_type_of_kind(t, TypeFlags::UNDEFINED) {
            return t;
        }
        self.get_union_type(&[t, self.undefined])
    }
}
