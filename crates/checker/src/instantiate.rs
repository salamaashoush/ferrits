//! `instantiateType` and `instantiateSignature`: a type with its type
//! parameters replaced through a mapper. An anonymous type is instantiated
//! lazily, as `tsc` does it: the copy names the same symbol under the
//! composed mapper, and its members are instantiated when they are asked for.

use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::mapper::{Mapper, MapperId};
use crate::symbol::{CheckFlags, Symbol, SymbolFlags, SymbolId};
use crate::types::*;

impl Checker<'_> {
    pub fn map_type(&mut self, m: MapperId, t: TypeId) -> TypeId {
        match self.mappers[m.0 as usize].clone() {
            Mapper::Array { sources, targets } => match sources.iter().position(|s| *s == t) {
                Some(i) => targets.get(i).copied().unwrap_or(self.any),
                None => t,
            },
            Mapper::Composite(first, second) => {
                let x = self.map_type(first, t);
                self.instantiate_type(x, Some(second))
            }
            Mapper::Merged(first, second) => {
                let x = self.map_type(first, t);
                if x != t { x } else { self.map_type(second, t) }
            }
        }
    }

    pub fn combine_mappers(&mut self, first: Option<MapperId>, second: MapperId) -> MapperId {
        match first {
            Some(f) => self.mapper(Mapper::Composite(f, second)),
            None => second,
        }
    }

    pub fn instantiate_type(&mut self, t: TypeId, mapper: Option<MapperId>) -> TypeId {
        let Some(m) = mapper else { return t };
        if !self.could_contain_type_variables(t, &mut FxHashMap::default()) {
            return t;
        }
        if let Some(done) = self.instantiations.get(&(t, m)) {
            return *done;
        }
        let out = self.instantiate_worker(t, m);
        self.instantiations.insert((t, m), out);
        out
    }

    fn instantiate_alias(&mut self, t: TypeId, m: MapperId) -> Option<Alias> {
        let alias = self.ty(t).alias.clone()?;
        let args = alias.args.iter().map(|a| self.instantiate_type(*a, Some(m))).collect();
        Some(Alias { symbol: alias.symbol, args })
    }

    fn instantiate_worker(&mut self, t: TypeId, m: MapperId) -> TypeId {
        match self.ty(t).data.clone() {
            TypeData::TypeParameter { .. } => self.map_type(m, t),
            TypeData::Union { types, .. } => {
                let mapped: Vec<TypeId> = types.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                let alias = self.instantiate_alias(t, m);
                self.get_union_type_ex(&mapped, crate::checker::UnionReduction::Literal, alias, None)
            }
            TypeData::Intersection { types } => {
                let mapped: Vec<TypeId> = types.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                let alias = self.instantiate_alias(t, m);
                self.get_intersection_type(&mapped, alias)
            }
            TypeData::Object(ObjectKind::Reference { target, args }) => {
                let mapped = args.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                let r = self.create_type_reference(target, mapped);
                match self.instantiate_alias(t, m) {
                    Some(alias) => self.with_alias(r, alias),
                    None => r,
                }
            }
            TypeData::Object(ObjectKind::Anonymous { mapper }) => {
                let composed = self.combine_mappers(mapper, m);
                let mut copy = self.ty(t).clone();
                copy.data = TypeData::Object(ObjectKind::Anonymous { mapper: Some(composed) });
                copy.object_flags |= ObjectFlags::INSTANTIATED;
                copy.alias = self.instantiate_alias(t, m);
                let id = self.add(copy);
                // A type whose members were known where it was made, a
                // function type's, has them instantiated now: there is no
                // symbol to read them from again.
                if self.ty(t).symbol.is_none()
                    && let Some(r) = self.resolved.get(&t).cloned()
                {
                    let r = self.instantiate_resolved(&r, m);
                    self.resolved.insert(id, r);
                }
                id
            }
            TypeData::Index { target } => {
                let x = self.instantiate_type(target, Some(m));
                self.get_index_type(x)
            }
            TypeData::IndexedAccess { object, index } => {
                let o = self.instantiate_type(object, Some(m));
                let i = self.instantiate_type(index, Some(m));
                self.get_indexed_access_type(o, i)
            }
            _ => t,
        }
    }

    /// Whether a type may mention a type parameter, which is when
    /// instantiating it can change it.
    pub(crate) fn could_contain_type_variables(&self, t: TypeId, seen: &mut FxHashMap<TypeId, bool>) -> bool {
        if let Some(v) = seen.get(&t) {
            return *v;
        }
        seen.insert(t, false);
        let ty = self.ty(t);
        let v = ty.flags.intersects(TypeFlags::INSTANTIABLE)
            || ty.alias.as_ref().is_some_and(|a| a.args.iter().any(|x| self.could_contain_type_variables(*x, seen)))
            || match &ty.data {
                TypeData::Union { types, .. } | TypeData::Intersection { types } => {
                    types.iter().any(|x| self.could_contain_type_variables(*x, seen))
                }
                TypeData::Object(ObjectKind::Reference { args, .. }) => args.iter().any(|x| self.could_contain_type_variables(*x, seen)),
                // An anonymous type may name its enclosing declaration's type
                // parameters in any member; finding out means resolving them.
                TypeData::Object(ObjectKind::Anonymous { .. }) => true,
                _ => false,
            };
        seen.insert(t, v);
        v
    }

    pub(crate) fn instantiate_resolved(&mut self, r: &Resolved, m: MapperId) -> Resolved {
        Resolved {
            properties: r.properties.iter().map(|p| self.instantiate_symbol(*p, m)).collect(),
            call_signatures: r.call_signatures.iter().map(|s| self.instantiate_signature(*s, m)).collect(),
            construct_signatures: r.construct_signatures.iter().map(|s| self.instantiate_signature(*s, m)).collect(),
            index_infos: r
                .index_infos
                .iter()
                .map(|i| IndexInfo {
                    key: i.key,
                    value: self.instantiate_type(i.value, Some(m)),
                    readonly: i.readonly,
                    declaration: i.declaration,
                })
                .collect(),
        }
    }

    /// A transient copy of a symbol whose type is the original's under `m`.
    pub fn instantiate_symbol(&mut self, s: SymbolId, m: MapperId) -> SymbolId {
        let original = self.symbols.get(s).clone();
        // Unwrap one already instantiated so the chain stays one deep.
        let (target, mapper) = match self.links.get(&s) {
            Some(l) if original.check_flags.intersects(CheckFlags::INSTANTIATED) => {
                let (t, inner) = (l.target.unwrap_or(s), l.mapper);
                (t, self.combine_mappers(inner, m))
            }
            _ => (s, m),
        };
        let mut copy = Symbol::new(original.flags | SymbolFlags::TRANSIENT, original.name.clone());
        copy.declarations = original.declarations.clone();
        copy.value_declaration = original.value_declaration;
        copy.parent = original.parent;
        copy.check_flags = original.check_flags | CheckFlags::INSTANTIATED;
        let id = self.symbols.add(copy);
        let links = self.links(id);
        links.target = Some(target);
        links.mapper = Some(mapper);
        id
    }

    /// `instantiateSignature`: type parameters of its own are freshened so a
    /// generic method of a generic class stays generic.
    pub fn instantiate_signature(&mut self, s: SignatureId, m: MapperId) -> SignatureId {
        let sig = self.signature(s).clone();
        let mut mapper = m;
        let mut fresh = Vec::new();
        if !sig.type_parameters.is_empty() {
            for tp in &sig.type_parameters {
                let mut copy = self.ty(*tp).clone();
                copy.data = TypeData::TypeParameter { constraint: None, is_this: false, target: Some(*tp), mapper: None };
                fresh.push(self.add(copy));
            }
            let own = self.mapper(Mapper::Array { sources: sig.type_parameters.clone(), targets: fresh.clone() });
            mapper = self.mapper(Mapper::Merged(own, m));
            for f in &fresh {
                if let TypeData::TypeParameter { mapper: fm, .. } = &mut self.types[f.0 as usize].data {
                    *fm = Some(mapper);
                }
            }
        }
        let parameters = sig.parameters.iter().map(|p| self.instantiate_symbol(*p, mapper)).collect();
        let resolved_return = sig.resolved_return.map(|r| self.instantiate_type(r, Some(mapper)));
        let out = Signature {
            declaration: sig.declaration,
            type_parameters: fresh,
            this_parameter: sig.this_parameter,
            parameters,
            min_argument_count: sig.min_argument_count,
            has_rest: sig.has_rest,
            resolved_return,
            target: Some(s),
            mapper: Some(mapper),
            is_construct: sig.is_construct,
            is_abstract: sig.is_abstract,
        };
        self.add_signature(out)
    }
}
