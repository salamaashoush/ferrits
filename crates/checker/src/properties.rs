//! Properties of a type: `getPropertiesOfType`, `getPropertyOfType` and,
//! for unions and intersections, `createUnionOrIntersectionProperty`, whose
//! synthetic symbols carry the check flags discriminants and partial
//! properties are read from, cached per type and name.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::symbol::{CheckFlags, Symbol, SymbolFlags, SymbolId};
use crate::types::*;

/// `ModifierFlags`, the part a property's relations read.
pub(crate) mod modifier {
    pub const PRIVATE: u8 = 1 << 0;
    pub const PROTECTED: u8 = 1 << 1;
    pub const STATIC: u8 = 1 << 2;
    pub const READONLY: u8 = 1 << 3;
    pub const ABSTRACT: u8 = 1 << 4;
    pub const NON_PUBLIC: u8 = PRIVATE | PROTECTED;
}

#[derive(Default)]
pub(crate) struct PropertyCaches {
    /// Per union or intersection and name, with the `Object`/`Function`
    /// augment and without it (`propertyCache`,
    /// `propertyCacheWithoutFunctionPropertyAugment`).
    union_properties: FxHashMap<(TypeId, String, bool), Option<SymbolId>>,
    active_union_properties: FxHashSet<(TypeId, String, bool)>,
    resolved_properties: FxHashMap<TypeId, Vec<SymbolId>>,
}

impl Checker<'_> {
    /// `getPropertiesOfType`.
    pub fn get_properties_of_type(&mut self, t: TypeId) -> Vec<SymbolId> {
        let t = self.reduced_apparent_type(t);
        if self.flags(t).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return self.get_properties_of_union_or_intersection_type(t);
        }
        self.get_properties_of_object_type(t)
    }

    pub(crate) fn get_properties_of_object_type(&mut self, t: TypeId) -> Vec<SymbolId> {
        if self.flags(t).intersects(TypeFlags::OBJECT) { self.resolve_structured_type_members(t).properties.clone() } else { Vec::new() }
    }

    /// `getPropertiesOfUnionOrIntersectionType`.
    pub(crate) fn get_properties_of_union_or_intersection_type(&mut self, t: TypeId) -> Vec<SymbolId> {
        if let Some(p) = self.properties.resolved_properties.get(&t) {
            return p.clone();
        }
        let is_union = self.flags(t).intersects(TypeFlags::UNION);
        let mut checked = rustc_hash::FxHashSet::default();
        let mut props = Vec::new();
        for current in self.ty(t).types().to_vec() {
            for prop in self.get_properties_of_type(current) {
                let name = self.symbols.get(prop).name.clone();
                if checked.insert(name.clone())
                    && let Some(combined) = self.get_property_of_union_or_intersection_type(t, &name, !is_union)
                {
                    props.push(combined);
                }
            }
            if is_union && self.index_infos_of_type(current).is_empty() {
                break;
            }
        }
        self.properties.resolved_properties.insert(t, props.clone());
        props
    }

    pub fn get_property_of_type(&mut self, t: TypeId, name: &str) -> Option<SymbolId> {
        self.get_property_of_type_ex(t, name, false)
    }

    /// `getPropertyOfTypeEx`: unions get synthetic properties, primitives
    /// and type parameters their apparent types', and objects the members
    /// of `Object` and `Function` as well.
    pub(crate) fn get_property_of_type_ex(&mut self, t: TypeId, name: &str, skip_augment: bool) -> Option<SymbolId> {
        let t = self.reduced_apparent_type(t);
        let f = self.flags(t);
        if f.intersects(TypeFlags::OBJECT) {
            let r = self.resolve_structured_type_members(t);
            if let Some(&p) = r.property_map.get(name) {
                return Some(p);
            }
            if skip_augment {
                return None;
            }
            let function = if t == self.any_function_type {
                self.global_type("Function")
            } else if !r.call_signatures.is_empty() {
                self.global_type("CallableFunction").or_else(|| self.global_type("Function"))
            } else if !r.construct_signatures.is_empty() {
                self.global_type("NewableFunction").or_else(|| self.global_type("Function"))
            } else {
                None
            };
            if let Some(func) = function
                && let Some(p) = self.get_property_of_object_type(func, name)
            {
                return Some(p);
            }
            let object = self.global_type("Object")?;
            return self.get_property_of_object_type(object, name);
        }
        if f.intersects(TypeFlags::INTERSECTION) {
            if let Some(p) = self.get_property_of_union_or_intersection_type(t, name, true) {
                return Some(p);
            }
            if !skip_augment {
                return self.get_property_of_union_or_intersection_type(t, name, skip_augment);
            }
            return None;
        }
        if f.intersects(TypeFlags::UNION) {
            return self.get_property_of_union_or_intersection_type(t, name, skip_augment);
        }
        None
    }

    /// `getPropertyOfObjectType`.
    pub(crate) fn get_property_of_object_type(&mut self, t: TypeId, name: &str) -> Option<SymbolId> {
        if !self.flags(t).intersects(TypeFlags::OBJECT) {
            return None;
        }
        let r = self.resolve_structured_type_members(t);
        r.property_map.get(name).copied()
    }

    /// `getPropertyOfUnionOrIntersectionType`: a partial property of a
    /// union is not one of its properties.
    pub(crate) fn get_property_of_union_or_intersection_type(&mut self, t: TypeId, name: &str, skip_augment: bool) -> Option<SymbolId> {
        let p = self.get_union_or_intersection_property(t, name, skip_augment)?;
        if self.symbols.get(p).check_flags.intersects(CheckFlags::READ_PARTIAL) {
            return None;
        }
        Some(p)
    }

    /// `getUnionOrIntersectionProperty`, cached per type and name.
    pub(crate) fn get_union_or_intersection_property(&mut self, t: TypeId, name: &str, skip_augment: bool) -> Option<SymbolId> {
        let key = (t, name.to_string(), skip_augment);
        if let Some(p) = self.properties.union_properties.get(&key) {
            return *p;
        }
        if !self.properties.active_union_properties.insert(key.clone()) {
            return None;
        }
        let p = self.create_union_or_intersection_property(t, name, skip_augment);
        self.properties.active_union_properties.remove(&key);
        self.properties.union_properties.insert(key, p);
        if let Some(p) = p
            && skip_augment
            && !self.symbols.get(p).check_flags.intersects(CheckFlags::READ_PARTIAL | CheckFlags::WRITE_PARTIAL)
        {
            self.properties.union_properties.entry((t, name.to_string(), false)).or_insert(Some(p));
        }
        p
    }

    /// `createUnionOrIntersectionProperty`.
    fn create_union_or_intersection_property(&mut self, containing: TypeId, name: &str, skip_augment: bool) -> Option<SymbolId> {
        let is_union = self.flags(containing).intersects(TypeFlags::UNION);
        let mut prop_flags = SymbolFlags::NONE;
        let mut single: Option<SymbolId> = None;
        let mut prop_set: Vec<SymbolId> = Vec::new();
        let mut index_types: Vec<TypeId> = Vec::new();
        let mut check_flags = if is_union { CheckFlags::NONE } else { CheckFlags::READONLY };
        let mut optional_flag = if is_union { SymbolFlags::NONE } else { SymbolFlags::OPTIONAL };
        let mut synthetic_flag = CheckFlags::SYNTHETIC_METHOD;
        for current in self.ty(containing).types().to_vec() {
            let member = if is_union {
                current
            } else {
                self.get_type_with_this_argument(current, Some(containing))
            };
            let t = self.apparent_type(member);
            if t == self.error || self.flags(t).intersects(TypeFlags::NEVER) {
                continue;
            }
            match self.get_property_of_type_ex(t, name, skip_augment) {
                Some(prop) => {
                    let pflags = self.symbols.get(prop).flags;
                    let modifiers = self.declaration_modifier_flags(prop);
                    if pflags.intersects(SymbolFlags::CLASS_MEMBER) {
                        if is_union {
                            optional_flag |= pflags & SymbolFlags::OPTIONAL;
                        } else {
                            optional_flag = SymbolFlags(optional_flag.0 & pflags.0);
                        }
                    }
                    match single {
                        None => {
                            single = Some(prop);
                            prop_flags = if pflags.intersects(SymbolFlags::ACCESSOR) { pflags & SymbolFlags::ACCESSOR } else { SymbolFlags::PROPERTY };
                        }
                        Some(s) if s != prop => {
                            let is_instantiation = self.target_symbol(prop) == self.target_symbol(s);
                            if !(is_instantiation && self.compare_properties_equal(s, prop)) {
                                if prop_set.is_empty() {
                                    prop_set.push(s);
                                }
                                if !prop_set.contains(&prop) {
                                    prop_set.push(prop);
                                }
                            }
                            if prop_flags.intersects(SymbolFlags::ACCESSOR) && (pflags & SymbolFlags::ACCESSOR) != (prop_flags & SymbolFlags::ACCESSOR) {
                                prop_flags = prop_flags.without(SymbolFlags::ACCESSOR) | SymbolFlags::PROPERTY;
                            }
                        }
                        _ => {}
                    }
                    let readonly = self.is_readonly_symbol(prop);
                    if is_union && readonly {
                        check_flags |= CheckFlags::READONLY;
                    } else if !is_union && !readonly {
                        check_flags = check_flags.without(CheckFlags::READONLY);
                    }
                    if modifiers & modifier::NON_PUBLIC == 0 {
                        check_flags |= CheckFlags::CONTAINS_PUBLIC;
                    }
                    if modifiers & modifier::PROTECTED != 0 {
                        check_flags |= CheckFlags::CONTAINS_PROTECTED;
                    }
                    if modifiers & modifier::PRIVATE != 0 {
                        check_flags |= CheckFlags::CONTAINS_PRIVATE;
                    }
                    if modifiers & modifier::STATIC != 0 {
                        check_flags |= CheckFlags::CONTAINS_STATIC;
                    }
                    if !self.is_prototype_property(prop) {
                        synthetic_flag = CheckFlags::SYNTHETIC_PROPERTY;
                    }
                }
                None if is_union => {
                    if let Some(info) = (!is_late_bound_name(name)).then(|| self.applicable_index_info_for_name(t, name)).flatten() {
                        prop_flags = prop_flags.without(SymbolFlags::ACCESSOR) | SymbolFlags::PROPERTY;
                        check_flags |= CheckFlags::WRITE_PARTIAL | if info.readonly { CheckFlags::READONLY } else { CheckFlags::NONE };
                        if self.is_tuple_type(t) {
                            index_types.push(self.rest_type_of_tuple_type(t).unwrap_or(self.undefined));
                        } else {
                            index_types.push(info.value);
                        }
                    } else if self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL) && !self.object_flags(t).intersects(ObjectFlags::CONTAINS_SPREAD) {
                        check_flags |= CheckFlags::WRITE_PARTIAL;
                        index_types.push(self.undefined);
                    } else {
                        check_flags |= CheckFlags::READ_PARTIAL;
                    }
                }
                None => {}
            }
        }
        let single = single?;
        let partial = check_flags.intersects(CheckFlags::READ_PARTIAL | CheckFlags::WRITE_PARTIAL);
        if is_union
            && (!prop_set.is_empty() || partial)
            && check_flags.intersects(CheckFlags::CONTAINS_PRIVATE | CheckFlags::CONTAINS_PROTECTED)
            && !(!prop_set.is_empty() && self.has_common_declaration(&prop_set))
        {
            return None;
        }
        if prop_set.is_empty() && !check_flags.intersects(CheckFlags::READ_PARTIAL) && index_types.is_empty() {
            return Some(single);
        }
        if prop_set.is_empty() {
            prop_set.push(single);
        }
        let mut declarations = Vec::new();
        let mut first_type: Option<TypeId> = None;
        let mut name_type = None;
        let mut prop_types = Vec::new();
        let mut first_value_declaration = None;
        let mut non_uniform_declaration = false;
        for &prop in &prop_set {
            let p = self.symbols.get(prop).clone();
            match (first_value_declaration, p.value_declaration) {
                (None, v) => first_value_declaration = v,
                (Some(f), Some(v)) if f != v => non_uniform_declaration = true,
                _ => {}
            }
            declarations.extend(p.declarations.iter().copied());
            let t = self.get_type_of_symbol(prop);
            if first_type.is_none() {
                first_type = Some(t);
                name_type = self.links.get(&prop).and_then(|l| l.name_type);
            }
            if Some(t) != first_type {
                check_flags |= CheckFlags::HAS_NON_UNIFORM_TYPE;
            }
            if crate::flow::is_literal_type(self, t) || self.is_pattern_literal_type(t) {
                check_flags |= CheckFlags::HAS_LITERAL_PART;
            }
            if self.flags(t).intersects(TypeFlags::NEVER) {
                check_flags |= CheckFlags::HAS_NEVER_TYPE;
            }
            prop_types.push(t);
        }
        prop_types.extend(index_types);
        let mut sym = Symbol::new(prop_flags | optional_flag | SymbolFlags::TRANSIENT, name);
        sym.check_flags = check_flags | synthetic_flag;
        sym.declarations = declarations;
        if !non_uniform_declaration && let Some(v) = first_value_declaration {
            sym.value_declaration = Some(v);
            sym.parent = self.symbols.get(single).parent;
        }
        let id = self.symbols.add(sym);
        let ty = if is_union { self.get_union_type(&prop_types) } else { self.get_intersection_type(&prop_types, None) };
        let l = self.links(id);
        l.containing_type = Some(containing);
        l.name_type = name_type;
        l.ty = Some(ty);
        Some(id)
    }

    /// `getTargetSymbol`: an instantiated symbol's original.
    pub(crate) fn target_symbol(&self, s: SymbolId) -> SymbolId {
        if self.symbols.get(s).check_flags.intersects(CheckFlags::INSTANTIATED) {
            return self.links.get(&s).and_then(|l| l.target).unwrap_or(s);
        }
        s
    }

    /// `compareProperties` with `compareTypesEqual`.
    fn compare_properties_equal(&mut self, a: SymbolId, b: SymbolId) -> bool {
        if a == b {
            return true;
        }
        let (ma, mb) = (self.declaration_modifier_flags(a) & modifier::NON_PUBLIC, self.declaration_modifier_flags(b) & modifier::NON_PUBLIC);
        if ma != mb {
            return false;
        }
        if ma != 0 {
            if self.target_symbol(a) != self.target_symbol(b) {
                return false;
            }
        } else if self.symbols.get(a).flags.intersects(SymbolFlags::OPTIONAL) != self.symbols.get(b).flags.intersects(SymbolFlags::OPTIONAL) {
            return false;
        }
        if self.is_readonly_symbol(a) != self.is_readonly_symbol(b) {
            return false;
        }
        self.get_type_of_symbol(a) == self.get_type_of_symbol(b)
    }

    fn has_common_declaration(&self, props: &[SymbolId]) -> bool {
        let first = self.symbols.get(props[0]).declarations.clone();
        first.iter().any(|d| props[1..].iter().all(|p| self.symbols.get(*p).declarations.contains(d)))
    }

    /// `isPrototypeProperty`: a method, which lives on the prototype.
    fn is_prototype_property(&self, s: SymbolId) -> bool {
        let sym = self.symbols.get(s);
        sym.flags.intersects(SymbolFlags::METHOD) || sym.check_flags.intersects(CheckFlags::SYNTHETIC_METHOD)
    }

    /// `getDeclarationModifierFlagsFromSymbol`.
    pub(crate) fn declaration_modifier_flags(&self, s: SymbolId) -> u8 {
        let sym = self.symbols.get(s);
        if let Some(d) = sym.value_declaration {
            let decl = if sym.flags.intersects(SymbolFlags::GET_ACCESSOR) {
                sym.declarations
                    .iter()
                    .copied()
                    .find(|x| matches!(self.kind(*x), AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Get))
                    .unwrap_or(d)
            } else {
                d
            };
            return self.node_modifier_flags(decl);
        }
        if sym.check_flags.intersects(CheckFlags::SYNTHETIC_PROPERTY | CheckFlags::SYNTHETIC_METHOD) {
            let c = sym.check_flags;
            let access = if c.intersects(CheckFlags::CONTAINS_PRIVATE) {
                modifier::PRIVATE
            } else if c.intersects(CheckFlags::CONTAINS_PUBLIC) {
                0
            } else {
                modifier::PROTECTED
            };
            let st = if c.intersects(CheckFlags::CONTAINS_STATIC) { modifier::STATIC } else { 0 };
            return access | st;
        }
        if sym.flags.intersects(SymbolFlags::PROTOTYPE) {
            return modifier::STATIC;
        }
        0
    }

    fn node_modifier_flags(&self, d: crate::symbol::Decl) -> u8 {
        let access = |a: Option<TSAccessibility>| match a {
            Some(TSAccessibility::Private) => modifier::PRIVATE,
            Some(TSAccessibility::Protected) => modifier::PROTECTED,
            _ => 0,
        };
        match self.kind(d) {
            AstKind::PropertyDefinition(p) => {
                access(p.accessibility)
                    | if p.r#static { modifier::STATIC } else { 0 }
                    | if p.readonly { modifier::READONLY } else { 0 }
                    | if p.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition { modifier::ABSTRACT } else { 0 }
                    | if matches!(p.key, PropertyKey::PrivateIdentifier(_)) { modifier::PRIVATE } else { 0 }
            }
            AstKind::MethodDefinition(m) => {
                access(m.accessibility)
                    | if m.r#static { modifier::STATIC } else { 0 }
                    | if m.r#type == MethodDefinitionType::TSAbstractMethodDefinition { modifier::ABSTRACT } else { 0 }
                    | if matches!(m.key, PropertyKey::PrivateIdentifier(_)) { modifier::PRIVATE } else { 0 }
            }
            AstKind::AccessorProperty(p) => access(p.accessibility) | if p.r#static { modifier::STATIC } else { 0 },
            AstKind::TSPropertySignature(p) => {
                if p.readonly {
                    modifier::READONLY
                } else {
                    0
                }
            }
            AstKind::FormalParameter(p) => access(p.accessibility) | if p.readonly { modifier::READONLY } else { 0 },
            _ => 0,
        }
    }

    /// `isReadonlySymbol`.
    pub(crate) fn is_readonly_symbol(&self, s: SymbolId) -> bool {
        let sym = self.symbols.get(s);
        sym.check_flags.intersects(CheckFlags::READONLY)
            || (sym.flags.intersects(SymbolFlags::PROPERTY) && self.declaration_modifier_flags(s) & modifier::READONLY != 0)
            || (sym.flags.intersects(SymbolFlags::VARIABLE) && sym.value_declaration.is_some_and(|d| self.is_const_declaration(d)))
            || (sym.flags.intersects(SymbolFlags::ACCESSOR) && !sym.flags.intersects(SymbolFlags::SET_ACCESSOR))
            || sym.flags.intersects(SymbolFlags::ENUM_MEMBER)
    }

    fn is_const_declaration(&self, d: crate::symbol::Decl) -> bool {
        let nodes = self.sem(d.file).nodes();
        matches!(nodes.kind(d.node), AstKind::VariableDeclarator(_))
            && matches!(nodes.parent_kind(d.node), AstKind::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const)
    }

    /// `getIndexInfosOfType`.
    pub(crate) fn index_infos_of_type(&mut self, t: TypeId) -> Vec<IndexInfo> {
        let a = self.reduced_apparent_type(t);
        if !self.flags(a).intersects(TypeFlags::STRUCTURED_TYPE) {
            return Vec::new();
        }
        self.resolve_structured_type_members(a).index_infos.clone()
    }

    /// `getIndexInfoOfType`: the signature whose key is exactly `key`.
    pub(crate) fn get_index_info_of_type(&mut self, t: TypeId, key: TypeId) -> Option<IndexInfo> {
        self.index_infos_of_type(t).into_iter().find(|i| i.key == key)
    }

    /// `getIndexTypeOfTypeEx`.
    pub(crate) fn get_index_type_of_type_or(&mut self, t: TypeId, key: TypeId, default: TypeId) -> TypeId {
        self.get_index_info_of_type(t, key).map_or(default, |i| i.value)
    }

    /// `getApplicableIndexInfo`.
    pub(crate) fn get_applicable_index_info(&mut self, t: TypeId, key: TypeId) -> Option<IndexInfo> {
        let infos = self.index_infos_of_type(t);
        self.find_applicable_index_info(&infos, key)
    }

    /// `getApplicableIndexInfoForName`.
    pub(crate) fn applicable_index_info_for_name(&mut self, t: TypeId, name: &str) -> Option<IndexInfo> {
        if is_late_bound_name(name) {
            return self.get_applicable_index_info(t, self.es_symbol);
        }
        let key = self.get_literal_type(Literal::Str(name.to_string()));
        self.get_applicable_index_info(t, key)
    }

    /// `findApplicableIndexInfo`: a `string` signature only where no other
    /// applies, and several that apply as one whose value is their
    /// intersection.
    pub(crate) fn find_applicable_index_info(&mut self, infos: &[IndexInfo], key: TypeId) -> Option<IndexInfo> {
        let mut string_info = None;
        let mut applicable = Vec::new();
        for info in infos {
            if info.key == self.string {
                string_info = Some(info.clone());
            } else if self.is_applicable_index_type(key, info.key) {
                applicable.push(info.clone());
            }
        }
        match applicable.len() {
            0 => string_info.filter(|_| self.is_applicable_index_type(key, self.string)),
            1 => applicable.pop(),
            _ => {
                let readonly = applicable.iter().all(|i| i.readonly);
                let values: Vec<TypeId> = applicable.iter().map(|i| i.value).collect();
                let value = self.get_intersection_type(&values, None);
                Some(IndexInfo { key: self.unknown, value, readonly, declaration: None })
            }
        }
    }

    /// `isApplicableIndexType`: a `string` signature applies to keys
    /// assignable to `string` or `number`, a `number` one to numbers,
    /// `${number}` and numeric string literals.
    pub(crate) fn is_applicable_index_type(&mut self, source: TypeId, target: TypeId) -> bool {
        if self.is_type_assignable_to(source, target) {
            return true;
        }
        if target == self.string {
            return self.is_type_assignable_to(source, self.number);
        }
        if target == self.number {
            if source == self.numeric_string_type() {
                return true;
            }
            if let TypeData::Literal { value: Literal::Str(s), .. } = &self.ty(source).data {
                return is_numeric_literal_name(s);
            }
        }
        false
    }

    /// `numericStringType`: `${number}`.
    pub(crate) fn numeric_string_type(&mut self) -> TypeId {
        self.get_template_literal_type(vec![String::new(), String::new()], vec![self.number])
    }

    /// `getSignaturesOfType`.
    pub(crate) fn get_signatures_of_type(&mut self, t: TypeId, construct: bool) -> Vec<SignatureId> {
        let a = self.reduced_apparent_type(t);
        self.get_signatures_of_structured_type(a, construct)
    }

    /// `getSignaturesOfStructuredType`.
    pub(crate) fn get_signatures_of_structured_type(&mut self, t: TypeId, construct: bool) -> Vec<SignatureId> {
        if !self.flags(t).intersects(TypeFlags::STRUCTURED_TYPE) {
            return Vec::new();
        }
        let r = self.resolve_structured_type_members(t);
        if construct { r.construct_signatures.clone() } else { r.call_signatures.clone() }
    }

    /// `typeHasCallOrConstructSignatures`.
    pub(crate) fn type_has_call_or_construct_signatures(&mut self, t: TypeId) -> bool {
        if !self.flags(t).intersects(TypeFlags::STRUCTURED_TYPE) {
            return false;
        }
        let r = self.resolve_structured_type_members(t);
        !r.call_signatures.is_empty() || !r.construct_signatures.is_empty()
    }

    /// `getNonMissingTypeOfSymbol`: without `exactOptionalPropertyTypes`
    /// the missing type is `undefined` itself, so there is nothing to remove.
    pub(crate) fn get_non_missing_type_of_symbol(&mut self, s: SymbolId) -> TypeId {
        self.get_type_of_symbol(s)
    }

    /// `getTypeOfPropertyInType`.
    pub(crate) fn get_type_of_property_in_type(&mut self, t: TypeId, name: &str) -> TypeId {
        let t = self.apparent_type(t);
        let prop = if self.flags(t).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            self.get_property_of_union_or_intersection_type(t, name, false)
        } else {
            self.get_property_of_object_type(t, name)
        };
        if let Some(p) = prop {
            return self.get_type_of_symbol(p);
        }
        match self.applicable_index_info_for_name(t, name) {
            Some(info) => info.value,
            None => self.undefined,
        }
    }

    /// `getDeclaringClass`.
    pub(crate) fn declaring_class(&mut self, prop: SymbolId) -> Option<TypeId> {
        let parent = self.symbols.get(prop).parent?;
        if !self.symbols.get(parent).flags.intersects(SymbolFlags::CLASS) {
            return None;
        }
        Some(self.get_declared_type_of_symbol(parent))
    }

    /// `forEachProperty`: a synthetic property's constituents, each by its
    /// own constituents in turn.
    pub(crate) fn for_each_property(&mut self, prop: SymbolId, f: &mut dyn FnMut(&mut Self, SymbolId) -> bool) -> bool {
        if self.symbols.get(prop).check_flags.intersects(CheckFlags::SYNTHETIC_PROPERTY | CheckFlags::SYNTHETIC_METHOD) {
            let Some(containing) = self.links.get(&prop).and_then(|l| l.containing_type) else { return false };
            let name = self.symbols.get(prop).name.clone();
            for t in self.ty(containing).types().to_vec() {
                if let Some(p) = self.get_property_of_type(t, &name)
                    && self.for_each_property(p, f)
                {
                    return true;
                }
            }
            return false;
        }
        f(self, prop)
    }

    /// `isValidOverrideOf`: every protected part of the target property is
    /// declared in a class the source property's class derives from.
    pub(crate) fn is_valid_override_of(&mut self, source: SymbolId, target: SymbolId) -> bool {
        !self.for_each_property(target, &mut |c, tp| {
            if c.declaration_modifier_flags(tp) & modifier::PROTECTED == 0 {
                return false;
            }
            let base = c.declaring_class(tp);
            !c.is_property_in_class_derived_from(source, base)
        })
    }

    /// `isPropertyInClassDerivedFrom`.
    fn is_property_in_class_derived_from(&mut self, prop: SymbolId, base: Option<TypeId>) -> bool {
        self.for_each_property(prop, &mut |c, sp| match (c.declaring_class(sp), base) {
            (Some(source_class), Some(base)) => c.has_base_type(source_class, base),
            _ => false,
        })
    }

    /// `compareProperties`.
    pub(crate) fn compare_properties(&mut self, a: SymbolId, b: SymbolId, compare: &mut dyn FnMut(&mut Self, TypeId, TypeId) -> u8) -> u8 {
        if a == b {
            return crate::relater::TRUE;
        }
        let (ma, mb) = (self.declaration_modifier_flags(a) & modifier::NON_PUBLIC, self.declaration_modifier_flags(b) & modifier::NON_PUBLIC);
        if ma != mb {
            return crate::relater::FALSE;
        }
        if ma != 0 {
            if self.target_symbol(a) != self.target_symbol(b) {
                return crate::relater::FALSE;
            }
        } else if self.symbols.get(a).flags.intersects(SymbolFlags::OPTIONAL) != self.symbols.get(b).flags.intersects(SymbolFlags::OPTIONAL) {
            return crate::relater::FALSE;
        }
        if self.is_readonly_symbol(a) != self.is_readonly_symbol(b) {
            return crate::relater::FALSE;
        }
        let (ta, tb) = (self.get_non_missing_type_of_symbol(a), self.get_non_missing_type_of_symbol(b));
        compare(self, ta, tb)
    }

    /// `getRestTypeOfTupleType`.
    pub(crate) fn rest_type_of_tuple_type(&mut self, t: TypeId) -> Option<TypeId> {
        let fixed = self.tuple_info(t)?.fixed_length;
        self.element_type_of_slice_of_tuple_type(t, fixed, 0, false, false)
    }
}

/// `isNumericLiteralName`: the name is how its number prints.
pub(crate) fn is_numeric_literal_name(name: &str) -> bool {
    crate::binder::number_name(crate::jsnum::string_to_number(name)) == name
}

/// `isLateBoundName`: the name a property keyed by a unique symbol is
/// stored under.
pub(crate) fn is_late_bound_name(name: &str) -> bool {
    name.starts_with("__@")
}
