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
    pub fn map_through(&mut self, m: MapperId, t: TypeId) -> TypeId {
        match self.mappers[m.0 as usize].clone() {
            Mapper::Array { sources, targets } => match sources.iter().position(|s| *s == t) {
                Some(i) => targets.get(i).copied().unwrap_or(self.any),
                None => t,
            },
            Mapper::Composite(first, second) => {
                let x = self.map_through(first, t);
                self.instantiate_type(x, Some(second))
            }
            Mapper::Merged(first, second) => {
                let x = self.map_through(first, t);
                if x != t { x } else { self.map_through(second, t) }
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
        // `instantiationDepth`: past a hundred nested instantiations `tsc`
        // reports the type as excessively deep and answers the error type.
        if self.instantiation_depth >= 100 {
            return self.error;
        }
        self.instantiation_depth += 1;
        let out = self.instantiate_worker(t, m);
        self.instantiation_depth -= 1;
        self.instantiations.insert((t, m), out);
        out
    }

    /// `getObjectTypeInstantiation`: one instantiation per set of values of
    /// the type parameters the declaration can see, however the mapper that
    /// produced them was composed.
    fn object_type_instantiation(&mut self, t: TypeId, m: MapperId) -> TypeId {
        let TypeData::Object(ObjectKind::Anonymous { mapper, decl, target }) = self.ty(t).data.clone() else { return t };
        let Some(decl) = decl else { return t };
        let target = target.unwrap_or(t);
        let params = self.outer_type_parameters(decl);
        if params.is_empty() {
            return t;
        }
        let mut args = Vec::with_capacity(params.len());
        for p in &params {
            let x = match mapper {
                Some(old) => self.map_through(old, *p),
                None => *p,
            };
            args.push(self.instantiate_type(x, Some(m)));
        }
        if args == params {
            return target;
        }
        let key = (target, args.clone());
        if let Some(done) = self.object_instantiations.get(&key) {
            return *done;
        }
        let new_mapper = self.mapper(Mapper::Array { sources: params, targets: args });
        let mut copy = self.ty(target).clone();
        copy.data = TypeData::Object(ObjectKind::Anonymous { mapper: Some(new_mapper), decl: Some(decl), target: Some(target) });
        copy.object_flags |= ObjectFlags::INSTANTIATED;
        copy.alias = self.instantiate_alias(t, m);
        let id = self.add(copy);
        self.object_instantiations.insert(key, id);
        // Members known where the type was made, a function type's, are
        // instantiated now: there is no symbol to read them from again.
        if self.ty(target).symbol.is_none()
            && let Some(r) = self.resolved.get(&target).cloned()
        {
            let r = self.instantiate_resolved(&r, new_mapper);
            self.resolved.insert(id, r);
        }
        id
    }

    /// `getOuterTypeParameters`: every type parameter in scope where `decl`
    /// is written, outermost first, and the `this` types of the classes and
    /// interfaces around it.
    pub(crate) fn outer_type_parameters(&mut self, decl: crate::symbol::Decl) -> Vec<TypeId> {
        if let Some(p) = self.outer_params.get(&decl) {
            return p.clone();
        }
        use oxc_ast::AstKind as K;
        let nodes = self.sem(decl.file).nodes();
        let mut chain = Vec::new();
        for anc in nodes.ancestor_ids(decl.node).skip(1) {
            chain.push(anc);
        }
        chain.reverse();
        let mut out = Vec::new();
        for anc in chain {
            let kind = nodes.kind(anc);
            let tps = match kind {
                K::Class(c) => c.type_parameters.as_deref(),
                K::TSInterfaceDeclaration(i) => i.type_parameters.as_deref(),
                K::TSTypeAliasDeclaration(a) => a.type_parameters.as_deref(),
                K::Function(func) => func.type_parameters.as_deref(),
                K::ArrowFunctionExpression(a) => a.type_parameters.as_deref(),
                K::TSMethodSignature(m) => m.type_parameters.as_deref(),
                K::TSCallSignatureDeclaration(c) => c.type_parameters.as_deref(),
                K::TSConstructSignatureDeclaration(c) => c.type_parameters.as_deref(),
                K::TSFunctionType(ft) => ft.type_parameters.as_deref(),
                K::TSConstructorType(ct) => ct.type_parameters.as_deref(),
                _ => None,
            };
            if let Some(tps) = tps {
                // A class's or an interface's parameters are its declared
                // type's, merged across declarations.
                let declared_owner = matches!(kind, K::Class(_) | K::TSInterfaceDeclaration(_));
                if declared_owner && let Some(sym) = self.symbols.declared.get(&crate::symbol::Decl { file: decl.file, node: anc }).copied() {
                    let declared = self.get_declared_type_of_symbol(sym);
                    out.extend(self.interface_type_parameters(declared));
                } else {
                    out.extend(self.type_parameters_of(decl.file, Some(tps)));
                }
            }
            if matches!(kind, K::Class(_) | K::TSInterfaceDeclaration(_))
                && let Some(sym) = self.symbols.declared.get(&crate::symbol::Decl { file: decl.file, node: anc }).copied()
            {
                let declared = self.get_declared_type_of_symbol(sym);
                if let TypeData::Object(ObjectKind::Interface { this_type: Some(this), .. }) = &self.ty(declared).data {
                    out.push(*this);
                }
            }
        }
        self.outer_params.insert(decl, out.clone());
        out
    }

    fn instantiate_alias(&mut self, t: TypeId, m: MapperId) -> Option<Alias> {
        let alias = self.ty(t).alias.clone()?;
        let args = alias.args.iter().map(|a| self.instantiate_type(*a, Some(m))).collect();
        Some(Alias { symbol: alias.symbol, args })
    }

    fn instantiate_worker(&mut self, t: TypeId, m: MapperId) -> TypeId {
        match self.ty(t).data.clone() {
            TypeData::TypeParameter { .. } => self.map_through(m, t),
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
            TypeData::Object(ObjectKind::Anonymous { .. }) => self.object_type_instantiation(t, m),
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
        self.instantiate_signature_ex(s, m, false)
    }

    /// `getSignatureInstantiation`: a generic signature with its own type
    /// parameters replaced by `args`, one per list of arguments.
    pub(crate) fn get_signature_instantiation(&mut self, s: SignatureId, args: Vec<TypeId>) -> SignatureId {
        if let Some(done) = self.signature_instantiations.get(&(s, args.clone())) {
            return *done;
        }
        let params = self.signature(s).type_parameters.clone();
        let m = self.mapper(Mapper::Array { sources: params, targets: args.clone() });
        let inst = self.instantiate_signature_ex(s, m, true);
        self.signature_instantiations.insert((s, args), inst);
        inst
    }

    /// `instantiateSignatureEx`. Unless erased, the signature's own type
    /// parameters are cloned so the copy is generic in parameters of its own
    /// whose constraints see the mapper.
    pub(crate) fn instantiate_signature_ex(&mut self, s: SignatureId, m: MapperId, erase: bool) -> SignatureId {
        let sig = self.signature(s).clone();
        let mut mapper = m;
        let mut fresh = Vec::new();
        if !sig.type_parameters.is_empty() && !erase {
            for tp in &sig.type_parameters {
                let mut copy = self.ty(*tp).clone();
                copy.data = TypeData::TypeParameter { constraint: None, is_this: false, target: Some(*tp), mapper: None };
                fresh.push(self.add(copy));
            }
            let own = self.mapper(Mapper::Array { sources: sig.type_parameters.clone(), targets: fresh.clone() });
            mapper = self.mapper(Mapper::Composite(own, m));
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
