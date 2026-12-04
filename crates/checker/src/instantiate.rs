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
        // The two that hold lists are answered through a borrow: this runs
        // for every type every instantiation reaches, and a clone of the
        // mapper was an allocation each time.
        match &self.mappers[m.0 as usize] {
            Mapper::Array { sources, targets } => {
                return match sources.iter().position(|s| *s == t) {
                    Some(i) => targets.get(i).copied().unwrap_or(self.any),
                    None => t,
                };
            }
            Mapper::Names(_) => {
                if !self.flags(t).intersects(TypeFlags::TYPE_PARAMETER) {
                    return t;
                }
                let Some(sym) = self.ty(t).symbol else { return t };
                let name = &self.symbols.get(sym).name;
                let Mapper::Names(names) = &self.mappers[m.0 as usize] else { unreachable!("matched above") };
                return names.iter().find(|(n, _)| n == name).map_or(t, |(_, to)| *to);
            }
            _ => {}
        }
        match self.mappers[m.0 as usize].clone() {
            Mapper::Array { .. } | Mapper::Names(_) => unreachable!("answered above"),
            Mapper::Composite(first, second) => {
                let x = self.map_through(first, t);
                self.instantiate_type(x, Some(second))
            }
            Mapper::Merged(first, second) => {
                let x = self.map_through(first, t);
                self.map_through(second, x)
            }
            Mapper::Permissive => {
                if self.flags(t).intersects(TypeFlags::TYPE_PARAMETER) { self.wildcard } else { t }
            }
            Mapper::Restrictive => {
                if self.flags(t).intersects(TypeFlags::TYPE_PARAMETER) { self.restrictive_type_parameter(t) } else { t }
            }
            Mapper::Fixing(ctx) => self.map_through_inference(ctx, t, true),
            Mapper::NonFixing(ctx) => self.map_through_inference(ctx, t, false),
            Mapper::ReportUnreliable => self.report_marker(t, false),
            Mapper::ReportUnmeasurable => self.report_marker(t, true),
            Mapper::Constraints => {
                if !self.flags(t).intersects(TypeFlags::TYPE_PARAMETER) {
                    return t;
                }
                match self.constraint_of_type_parameter(t) {
                    // A constraint naming parameters is read the same way.
                    Some(c) => {
                        let m = self.mapper(Mapper::Constraints);
                        self.instantiate_type(c, Some(m))
                    }
                    None => self.unknown,
                }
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
        if !self.could_contain_type_variables(t) {
            return t;
        }
        // A hundred nested instantiations, or five million for one statement
        // or expression, is a generic type that keeps making new identities.
        if self.instantiation_depth == 100 || self.instantiation_count >= 5_000_000 {
            return self.error;
        }
        // Results are cached for as long as their mapper is in use and no
        // longer (`activeTypeMappersCaches`).
        let index = self.active_mappers.iter().rposition(|a| *a == m);
        if let Some(i) = index
            && let Some(done) = self.active_mapper_caches[i].get(&t)
        {
            return *done;
        }
        if index.is_none() {
            self.active_mappers.push(m);
            self.active_mapper_caches.push(FxHashMap::default());
        }
        self.instantiation_count += 1;
        self.instantiation_depth += 1;
        let out = self.instantiate_worker(t, m);
        self.instantiation_depth -= 1;
        match index {
            Some(i) => {
                self.active_mapper_caches[i].insert(t, out);
            }
            None => {
                self.active_mappers.pop();
                self.active_mapper_caches.pop();
            }
        }
        out
    }

    /// `getObjectTypeInstantiation`: one instantiation per set of values of
    /// the type parameters the declaration can see, however the mapper that
    /// produced them was composed.
    fn object_type_instantiation(&mut self, t: TypeId, m: MapperId, alias_override: Option<Alias>) -> TypeId {
        // A deferred reference is declared by its node, and instantiated
        // from the reference that node resolved to.
        let (mapper, decl, target, mapped, reference) = match self.ty(t).data.clone() {
            TypeData::Object(ObjectKind::Anonymous { mapper, decl: Some(decl), target }) => (mapper, decl, target.unwrap_or(t), false, None),
            TypeData::Object(ObjectKind::Mapped { mapper, decl, target }) => (mapper, decl, target.unwrap_or(t), true, None),
            TypeData::Object(ObjectKind::Reference { target: generic, node: Some(node), mapper, .. }) => {
                (mapper, node, self.deferred_references.get(&node).copied().unwrap_or(t), false, Some(generic))
            }
            _ => return t,
        };
        let known = self.outer_params.contains_key(&decl);
        let mut params = self.outer_type_parameters(decl);
        // One no alias names with arguments is instantiated over the type
        // parameters its syntax can name and no others.
        if reference.is_some() && !known && self.ty(target).alias.as_ref().is_none_or(|a| a.args.is_empty()) {
            params.retain(|tp| self.is_type_parameter_possibly_referenced(*tp, decl.file, decl.node));
            self.outer_params.insert(decl, params.clone());
        }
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
        let alias = alias_override.or_else(|| self.instantiate_alias(t, m));
        if args == params && alias == self.ty(target).alias {
            return target;
        }
        let key = (target, args.clone(), alias.clone());
        if let Some(done) = self.object_instantiations.get(&key) {
            return *done;
        }
        let new_mapper = self.mapper(Mapper::Array { sources: params, targets: args });
        let id = if let Some(generic) = reference {
            self.create_deferred_type_reference(generic, decl, Some(new_mapper), alias)
        } else if mapped {
            self.instantiate_mapped_type(target, new_mapper, alias)
        } else {
            let mut copy = self.ty(target).clone();
            copy.data = TypeData::Object(ObjectKind::Anonymous { mapper: Some(new_mapper), decl: Some(decl), target: Some(target) });
            copy.object_flags |= ObjectFlags::INSTANTIATED;
            copy.alias = alias;
            self.add(copy)
        };
        self.object_instantiations.insert(key, id);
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
        for anc in nodes.ancestor_ids(decl.node) {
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
            match kind {
                K::TSConditionalType(c) => out.extend(self.infer_type_parameters(decl.file, c)),
                K::TSMappedType(m) => {
                    if let Some(sym) = self.binding_symbol(decl.file, &m.key) {
                        out.push(self.declared_type_of_type_parameter(sym));
                    }
                }
                _ => {}
            }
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

    /// `instantiateTypeWithAlias`: an instantiation named by an alias of
    /// its own rather than its original's, which is what an alias whose
    /// whole type instantiates another one is.
    pub(crate) fn instantiate_type_with_alias(&mut self, t: TypeId, m: MapperId, alias: Option<Alias>) -> TypeId {
        let Some(alias) = alias else { return self.instantiate_type(t, Some(m)) };
        let alias_args = self.ty(t).alias.as_ref().map(|a| a.args.clone()).unwrap_or_default();
        let alias_has_variables = alias_args.iter().any(|x| self.could_contain_type_variables(*x));
        if !self.could_contain_type_variables(t) && !alias_has_variables {
            return t;
        }
        if self.instantiation_depth == 100 || self.instantiation_count >= 5_000_000 {
            return self.error;
        }
        let key = (t, m, alias.clone());
        if let Some(done) = self.alias_instantiations.get(&key) {
            return *done;
        }
        self.instantiation_count += 1;
        self.instantiation_depth += 1;
        let out = self.instantiate_worker_ex(t, m, Some(alias));
        self.instantiation_depth -= 1;
        self.alias_instantiations.insert(key, out);
        out
    }

    fn instantiate_worker(&mut self, t: TypeId, m: MapperId) -> TypeId {
        self.instantiate_worker_ex(t, m, None)
    }

    fn instantiate_worker_ex(&mut self, t: TypeId, m: MapperId, alias: Option<Alias>) -> TypeId {
        // The arms that read nothing out of the data are answered before it
        // is copied: an object type's data holds its whole declaration.
        match &self.ty(t).data {
            TypeData::TypeParameter { .. } => return self.map_through(m, t),
            TypeData::Object(ObjectKind::Reference { node: None, resolved_type_arguments: Some(_), .. }) => {}
            TypeData::Object(ObjectKind::Anonymous { .. } | ObjectKind::Reference { .. } | ObjectKind::Mapped { .. }) => {
                return self.object_type_instantiation(t, m, alias);
            }
            TypeData::Union { .. }
            | TypeData::Intersection { .. }
            | TypeData::Index { .. }
            | TypeData::IndexedAccess { .. }
            | TypeData::Conditional { .. }
            | TypeData::TemplateLiteral { .. }
            | TypeData::StringMapping { .. }
            | TypeData::Substitution { .. } => {}
            _ => return t,
        }
        match self.ty(t).data.clone() {
            TypeData::TypeParameter { .. } => self.map_through(m, t),
            TypeData::Union { types, .. } => {
                let mapped: Vec<TypeId> = types.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                if mapped == types && alias.as_ref().map(|a| a.symbol) == self.ty(t).alias.as_ref().map(|a| a.symbol) {
                    return t;
                }
                let alias = alias.or_else(|| self.instantiate_alias(t, m));
                self.get_union_type_ex(&mapped, crate::checker::UnionReduction::Literal, alias, None)
            }
            TypeData::Intersection { types } => {
                let mapped: Vec<TypeId> = types.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                if mapped == types && alias.as_ref().map(|a| a.symbol) == self.ty(t).alias.as_ref().map(|a| a.symbol) {
                    return t;
                }
                let alias = alias.or_else(|| self.instantiate_alias(t, m));
                self.get_intersection_type(&mapped, alias)
            }
            TypeData::Object(ObjectKind::Reference { target, node: None, resolved_type_arguments: Some(args), .. }) => {
                let mapped: Vec<TypeId> = args.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                if mapped == args {
                    return t;
                }
                self.create_normalized_type_reference(target, mapped)
            }
            TypeData::Object(ObjectKind::Anonymous { .. } | ObjectKind::Reference { .. }) => self.object_type_instantiation(t, m, alias),
            TypeData::Index { target } => {
                let x = self.instantiate_type(target, Some(m));
                self.get_index_type(x)
            }
            TypeData::IndexedAccess { object, index, access_flags } => {
                let o = self.instantiate_type(object, Some(m));
                let i = self.instantiate_type(index, Some(m));
                let alias = alias.or_else(|| self.instantiate_alias(t, m));
                self.get_indexed_access_type_or_undefined_ex(o, i, access_flags, None, alias).unwrap_or(self.unknown)
            }
            TypeData::Object(ObjectKind::Mapped { .. }) => self.object_type_instantiation(t, m, alias),
            TypeData::Conditional { mapper, .. } => {
                let combined = self.combine_mappers(mapper, m);
                self.conditional_type_instantiation(t, combined, false, alias)
            }
            TypeData::TemplateLiteral { texts, types } => {
                let mapped = types.iter().map(|x| self.instantiate_type(*x, Some(m))).collect();
                self.get_template_literal_type(texts, mapped)
            }
            TypeData::StringMapping { symbol, target } => {
                let x = self.instantiate_type(target, Some(m));
                self.get_string_mapping_type(symbol, x)
            }
            TypeData::Substitution { base, constraint } => {
                let new_base = self.instantiate_type(base, Some(m));
                if self.flags(constraint).intersects(TypeFlags::UNKNOWN) {
                    return self.get_no_infer_type(new_base);
                }
                let new_constraint = self.instantiate_type(constraint, Some(m));
                // Resolved to the base where the conditional type it came from
                // resolves to its true branch: the base then satisfies it.
                if self.flags(new_base).intersects(TypeFlags::TYPE_VARIABLE) && self.is_generic_type(new_constraint) {
                    return self.get_substitution_type(new_base, new_constraint);
                }
                if self.flags(new_constraint).intersects(TypeFlags::ANY_OR_UNKNOWN) || {
                    let rb = self.restrictive_instantiation(new_base);
                    let rc = self.restrictive_instantiation(new_constraint);
                    self.is_type_assignable_to(rb, rc)
                } {
                    return new_base;
                }
                if self.flags(new_base).intersects(TypeFlags::TYPE_VARIABLE) {
                    return self.get_substitution_type(new_base, new_constraint);
                }
                self.get_intersection_type(&[new_constraint, new_base], None)
            }
            _ => t,
        }
    }

    /// Whether a type may mention a type parameter, which is when
    /// instantiating it can change it.
    pub fn could_contain_type_variables(&mut self, t: TypeId) -> bool {
        if let Some(v) = self.could_contain.get(&t) {
            return *v;
        }
        let mut exact = true;
        let v = self.could_contain_walk(t, &mut FxHashMap::default(), &mut exact);
        if exact {
            self.could_contain.insert(t, v);
        }
        v
    }

    /// `exact` is cleared by an answer that may change: one read while a
    /// type it reaches was still being walked, or one given for a reference
    /// whose arguments are not resolved yet.
    fn could_contain_walk(&self, t: TypeId, seen: &mut FxHashMap<TypeId, Option<bool>>, exact: &mut bool) -> bool {
        if let Some(v) = self.could_contain.get(&t) {
            return *v;
        }
        if let Some(v) = seen.get(&t) {
            return v.unwrap_or_else(|| {
                *exact = false;
                false
            });
        }
        seen.insert(t, None);
        let ty = self.ty(t);
        let v = ty.flags.intersects(TypeFlags::INSTANTIABLE)
            || ty.alias.as_ref().is_some_and(|a| a.args.iter().any(|x| self.could_contain_walk(*x, seen, exact)))
            || match &ty.data {
                TypeData::Union { types, .. } | TypeData::Intersection { types } => {
                    types.iter().any(|x| self.could_contain_walk(*x, seen, exact))
                }
                TypeData::Object(ObjectKind::Reference { node: None, resolved_type_arguments: Some(args), .. }) => {
                    args.iter().any(|x| self.could_contain_walk(*x, seen, exact))
                }
                TypeData::Object(ObjectKind::Reference { node: None, .. }) => {
                    *exact = false;
                    true
                }
                // An anonymous type may name its enclosing declaration's type
                // parameters in any member, and a deferred reference in any
                // argument; finding out means resolving them.
                TypeData::Object(ObjectKind::Anonymous { .. } | ObjectKind::Mapped { .. } | ObjectKind::Reference { .. }) => true,
                TypeData::TemplateLiteral { types, .. } => types.iter().any(|x| self.could_contain_walk(*x, seen, exact)),
                _ => false,
            };
        seen.insert(t, Some(v));
        v
    }

    pub(crate) fn instantiate_resolved(&mut self, r: &Resolved, m: MapperId) -> Resolved {
        let mut properties = Vec::with_capacity(r.properties.len());
        let mut property_map = rustc_hash::FxHashMap::with_capacity_and_hasher(r.properties.len(), Default::default());
        for &p in &r.properties {
            let inst = self.instantiate_symbol(p, m);
            let name = self.symbols.get(inst).name.clone();
            property_map.entry(name).or_insert(inst);
            properties.push(inst);
        }
        Resolved {
            properties,
            property_map,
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
        let original = self.symbols.get(s);
        let (flags, name, declarations, value_declaration, parent, check_flags) = (
            original.flags,
            original.name.clone(),
            original.declarations.clone(),
            original.value_declaration,
            original.parent,
            original.check_flags,
        );
        // Unwrap one already instantiated so the chain stays one deep.
        let (target, mapper) = match self.links.get(&s) {
            Some(l) if check_flags.intersects(CheckFlags::INSTANTIATED) => {
                let (t, inner) = (l.target.unwrap_or(s), l.mapper);
                (t, self.combine_mappers(inner, m))
            }
            _ => (s, m),
        };
        let mut copy = Symbol::new(flags | SymbolFlags::TRANSIENT, name);
        copy.declarations = declarations;
        copy.value_declaration = value_declaration;
        copy.parent = parent;
        copy.check_flags = check_flags | CheckFlags::INSTANTIATED;
        let name_type = self.links.get(&s).and_then(|l| l.name_type);
        let id = self.symbols.add(copy);
        let links = self.links(id);
        links.target = Some(target);
        links.mapper = Some(mapper);
        links.name_type = name_type;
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
        let targets = if args.len() < params.len() { self.fill_missing_type_arguments(&params, args.clone()) } else { args.clone() };
        let m = self.mapper(Mapper::Array { sources: params, targets });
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
        // The return type is instantiated when it is asked for: instantiating
        // it here through an inference's fixing mapper would fix what the
        // return type mentions before the arguments have been inferred from.
        let out = Signature {
            declaration: sig.declaration,
            type_parameters: fresh,
            this_parameter: sig.this_parameter.map(|p| self.instantiate_symbol(p, mapper)),
            parameters,
            min_argument_count: sig.min_argument_count,
            has_rest: sig.has_rest,
            resolved_return: None,
            target: Some(s),
            mapper: Some(mapper),
            is_construct: sig.is_construct,
            is_abstract: sig.is_abstract,
            has_literal_types: sig.has_literal_types,
            non_inferrable: sig.non_inferrable,
            composite: None,
        };
        self.add_signature(out)
    }
}
