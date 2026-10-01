//! Type operators: `keyof` (`getIndexType`), `T[K]`
//! (`getIndexedAccessType`), and the widening of literal types.

use crate::checker::Checker;
use crate::types::*;

impl Checker<'_> {
    /// `keyof T`: the union of a type's property names as literal types and
    /// its index signatures' key types; deferred where `T` is generic.
    pub fn get_index_type(&mut self, t: TypeId) -> TypeId {
        let f = self.flags(t);
        if f.intersects(TypeFlags::INSTANTIABLE) {
            let mut ty = Type::new(TypeFlags::INDEX, TypeData::Index { target: t });
            ty.symbol = None;
            return self.add(ty);
        }
        if f.intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            let keys: Vec<TypeId> = members.iter().map(|m| self.get_index_type(*m)).collect();
            return self.get_intersection_type(&keys, None);
        }
        if f.intersects(TypeFlags::ANY) {
            return self.get_union_type(&[self.string, self.number, self.es_symbol]);
        }
        if f.intersects(TypeFlags::UNKNOWN | TypeFlags::NEVER) {
            return self.never;
        }
        let r = self.resolve_structured_type_members(t);
        let mut keys = Vec::new();
        for info in &r.index_infos {
            keys.push(info.key);
            if info.key == self.string {
                keys.push(self.number);
            }
        }
        for p in r.properties {
            let name = self.symbols.get(p).name.clone();
            keys.push(self.get_literal_type(Literal::Str(name)));
        }
        // The union remembers it was `keyof T`, which is how it prints
        // (`getLiteralTypeFromProperties` with an origin).
        let origin = self.add(Type::new(TypeFlags::INDEX, TypeData::Index { target: t }));
        let u = self.get_union_type(&keys);
        if !self.flags(u).intersects(TypeFlags::UNION) {
            return u;
        }
        let types = self.ty(u).types().to_vec();
        let object_flags = self.object_flags(u);
        self.get_union_type_from_sorted_list(types, object_flags, None, Some(origin))
    }

    /// `T[K]` for a known object and key, the property's or the index
    /// signature's type; deferred where either is generic.
    pub fn get_indexed_access_type(&mut self, object: TypeId, index: TypeId) -> TypeId {
        if self.flags(object).intersects(TypeFlags::INSTANTIABLE) || self.flags(index).intersects(TypeFlags::INSTANTIABLE) {
            return self.add(Type::new(TypeFlags::INDEXED_ACCESS, TypeData::IndexedAccess { object, index }));
        }
        if self.flags(index).intersects(TypeFlags::UNION) {
            let members = self.ty(index).types().to_vec();
            let parts: Vec<TypeId> = members.iter().map(|m| self.get_indexed_access_type(object, *m)).collect();
            return self.get_union_type(&parts);
        }
        if let TypeData::Literal { value, .. } = self.ty(index).data.clone() {
            let name = match value {
                Literal::Str(s) => s,
                Literal::Num(bits) => crate::binder::number_name(f64::from_bits(bits)),
                _ => return self.error,
            };
            if let Some(p) = self.get_property_of_type(object, &name) {
                return self.get_type_of_symbol(p);
            }
        }
        let apparent = self.apparent_type(object);
        let r = self.resolve_structured_type_members(apparent);
        let index_is_number = self.flags(index).intersects(TypeFlags::NUMBER_LIKE);
        for info in &r.index_infos {
            if info.key == index || (index_is_number && info.key == self.number) {
                return info.value;
            }
        }
        for info in &r.index_infos {
            if info.key == self.string && (self.flags(index).intersects(TypeFlags::STRING_LIKE | TypeFlags::NUMBER_LIKE)) {
                return info.value;
            }
        }
        self.error
    }

    /// `getWidenedLiteralType`: a literal as its primitive, where it is fresh
    /// or a union of them.
    pub fn get_widened_literal_type(&mut self, t: TypeId) -> TypeId {
        let f = self.flags(t);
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

    /// A `const`'s declared type: the literal it was initialised with, no
    /// longer fresh.
    pub fn widen_type_for_const(&mut self, t: TypeId) -> TypeId {
        self.get_regular_type(t)
    }
}
