//! `resolveStructuredTypeMembers`, `getTypeOfSymbol` and what they stand on:
//! the properties and signatures an object type has, from its declarations,
//! its base types and the mapper it was instantiated under.

use std::rc::Rc;
use oxc_ast::AstKind;
use oxc_ast::ast::*;

use crate::checker::{Checker, Resolving};
use crate::facts::TypeFacts;
use crate::mapper::Mapper;
use crate::symbol::{CheckFlags, Decl, SymbolFlags, SymbolId, internal};
use crate::types::*;

impl<'a> Checker<'a> {
    // ---------------------------------------------------------- members

    pub fn resolve_structured_type_members(&mut self, t: TypeId) -> Rc<Resolved> {
        if let Some(r) = self.resolved.get(&t) {
            return Rc::clone(r);
        }
        if self.resolving_members.contains(&t) {
            // A deferred reference whose arguments are still being read
            // needs its own members to read them. `tsc` meets that in
            // `getTypeArguments`, so it is asked here for it to be reported.
            if self.deferred_reference_node(t).is_some() {
                self.type_arguments(t);
            }
            return Rc::default();
        }
        self.resolving_members.push(t);
        let r = Rc::new(self.resolve_members_worker(t));
        self.resolving_members.pop();
        self.resolved.insert(t, Rc::clone(&r));
        r
    }

    fn resolve_members_worker(&mut self, t: TypeId) -> Resolved {
        let ty = self.ty(t).clone();
        match &ty.data {
            TypeData::Object(ObjectKind::Interface { type_parameters, this_type, .. }) => {
                // The declared members, then each base's not redeclared,
                // as `resolveObjectTypeMembers` does for the target type.
                let Some(sym) = ty.symbol else { return Resolved::default() };
                // A base's `this` is this type's own, still open, as
                // `resolveObjectTypeMembers` leaves it: a reference to this
                // type closes it over whatever the reference is, so a member
                // a subclass inherits from two levels up still answers the
                // subclass. Closing it here over this type made it answer
                // the class in between.
                let mut r = self.members_of_symbol(sym, false);
                let this = match this_type {
                    Some(this) => *this,
                    None if type_parameters.is_empty() => t,
                    None => self.create_type_reference(t, type_parameters.clone()),
                };
                for base in self.get_base_types(t) {
                    let base_members = self.members_of_type_as(base, this);
                    self.inherit(&mut r, &base_members);
                }
                r
            }
            TypeData::Object(ObjectKind::Reference { target, .. }) => {
                let args = self.type_arguments(t);
                if let TypeData::Object(ObjectKind::TupleTarget { .. }) = &self.ty(*target).data {
                    return self.tuple_members(*target, args);
                }
                let params = self.interface_type_parameters(*target);
                let declared = self.resolve_structured_type_members(*target);
                let this = match &self.ty(*target).data {
                    TypeData::Object(ObjectKind::Interface { this_type: Some(this), .. }) => Some(*this),
                    _ => None,
                };
                let mut sources = params;
                let mut targets = args;
                if let Some(this) = this {
                    sources.push(this);
                    if targets.len() == sources.len() - 1 {
                        targets.push(t);
                    }
                }
                let m = self.mapper(Mapper::Array { sources, targets });
                self.instantiate_resolved(&declared, m)
            }
            TypeData::Object(ObjectKind::Mapped { .. }) => self.resolve_mapped_type_members(t),
            TypeData::Object(ObjectKind::ReverseMapped { .. }) => self.resolve_reverse_mapped_type_members(t),
            TypeData::Object(ObjectKind::Anonymous { mapper: Some(m), target: Some(target), .. }) => {
                let base = self.resolve_structured_type_members(*target);
                self.instantiate_resolved(&base, *m)
            }
            TypeData::Object(ObjectKind::Anonymous { mapper, .. }) => {
                let Some(sym) = ty.symbol else { return Resolved::default() };
                let flags = self.symbols.get(sym).flags;
                let base = if flags.intersects(SymbolFlags::TYPE_LITERAL) {
                    self.members_of_symbol(sym, false)
                } else if flags.intersects(SymbolFlags::CLASS) {
                    self.static_side_members(t, sym)
                } else if flags.intersects(SymbolFlags::FUNCTION | SymbolFlags::METHOD) {
                    // A function has its exports: a merged namespace's, and
                    // the properties assigned to it.
                    let has_exports = self.symbols.get(sym).exports.as_ref().is_some_and(|e| !e.is_empty());
                    let mut r = if has_exports { self.members_of_symbol(sym, true) } else { Resolved::default() };
                    r.call_signatures = self.signatures_of_symbol(sym);
                    r
                } else if flags.intersects(SymbolFlags::ENUM | SymbolFlags::MODULE) {
                    let mut r = self.members_of_symbol(sym, true);
                    // `enumNumberIndexInfo`: a numeric enum's object maps its
                    // values back to their names.
                    if flags.intersects(SymbolFlags::ENUM) && r.index_infos.is_empty() {
                        let declared = self.get_declared_type_of_symbol(sym);
                        let numeric = self.flags(declared).intersects(TypeFlags::ENUM)
                            || r.properties.clone().into_iter().any(|p| {
                                let t = self.get_type_of_symbol(p);
                                self.flags(t).intersects(TypeFlags::NUMBER_LIKE)
                            });
                        if numeric {
                            r.index_infos.push(IndexInfo { key: self.number, value: self.string, readonly: true, declaration: None });
                        }
                    }
                    r
                } else {
                    self.members_of_symbol(sym, false)
                };
                match mapper {
                    Some(m) => self.instantiate_resolved(&base, *m),
                    None => base,
                }
            }
            TypeData::Union { types, .. } => self.resolve_union_type_members(types),
            TypeData::Intersection { types } => self.resolve_intersection_type_members(types),
            _ => Resolved::default(),
        }
    }

    /// A base type's members as a derived type sees them, its `this` being
    /// the derived one.
    fn members_of_type_as(&mut self, base: TypeId, this: TypeId) -> Resolved {
        if self.flags(base).intersects(TypeFlags::INTERSECTION) {
            let base = self.get_type_with_this_argument(base, Some(this));
            let mut r = Rc::unwrap_or_clone(self.resolve_structured_type_members(base));
            for p in self.get_properties_of_type(base) {
                let name = &self.symbols.get(p).name;
                if !r.property_map.contains_key(name.as_str()) {
                    r.property_map.insert(name.clone(), p);
                    r.properties.push(p);
                }
            }
            return r;
        }
        let (target, args) = match self.reference_target(base) {
            Some(target) => (target, self.type_arguments(base)),
            None => (base, Vec::new()),
        };
        let declared = self.resolve_structured_type_members(target);
        let mut sources = self.interface_type_parameters(target);
        let mut targets = args;
        if let TypeData::Object(ObjectKind::Interface { this_type: Some(t), .. }) = &self.ty(target).data {
            sources.push(*t);
            targets.push(this);
        }
        if sources.is_empty() {
            return Rc::unwrap_or_clone(declared);
        }
        let m = self.mapper(Mapper::Array { sources, targets });
        self.instantiate_resolved(&declared, m)
    }

    fn inherit(&self, r: &mut Resolved, base: &Resolved) {
        for &p in &base.properties {
            let name = &self.symbols.get(p).name;
            if !r.property_map.contains_key(name.as_str()) {
                r.property_map.insert(name.clone(), p);
                r.properties.push(p);
            }
        }
        if r.call_signatures.is_empty() {
            r.call_signatures.clone_from(&base.call_signatures);
        }
        if r.construct_signatures.is_empty() {
            r.construct_signatures.clone_from(&base.construct_signatures);
        }
        for i in &base.index_infos {
            if !r.index_infos.iter().any(|x| x.key == i.key) {
                r.index_infos.push(i.clone());
            }
        }
    }

    /// The members a symbol's table declares: properties in declaration order,
    /// and the signatures filed under the internal names.
    pub(crate) fn members_of_symbol(&mut self, sym: SymbolId, exports: bool) -> Resolved {
        let table = {
            let s = self.symbols.get(sym);
            if exports { s.exports.clone() } else { s.members.clone() }
        };
        let mut entries: Vec<(String, SymbolId)> = table.map(|t| t.into_iter().collect()).unwrap_or_default();
        // `globalThis` has the globals a `var` declares, not the block scoped
        // ones nor an ambient module.
        if exports && Some(sym) == self.global_symbol("globalThis") {
            entries.retain(|(_, id)| {
                let s = self.symbols.get(*id);
                !s.flags.intersects(SymbolFlags::BLOCK_SCOPED)
                    && !(s.flags.intersects(SymbolFlags::VALUE_MODULE)
                        && !s.declarations.is_empty()
                        && s.declarations.iter().all(|d| matches!(self.kind(*d), AstKind::TSExternalModuleDeclaration(_))))
            });
        }
        for late in self.late_bound_members(sym, exports) {
            entries.push((self.symbols.get(late).name.clone(), late));
        }
        // A class's `prototype` is its first export, made before its
        // members are bound.
        entries.sort_by_key(|(_, id)| {
            if self.symbols.get(*id).flags.intersects(SymbolFlags::PROTOTYPE) {
                return (0, 0);
            }
            let d = self.symbols.get(*id).declarations.first().copied();
            d.map(|d| (d.file, self.node_start(d))).unwrap_or((u32::MAX, 0))
        });
        let mut r = Resolved::default();
        for (name, id) in entries {
            match name.as_str() {
                internal::CALL => r.call_signatures.extend(self.signatures_of_symbol(id)),
                internal::NEW => r.construct_signatures.extend(self.signatures_of_symbol(id)),
                internal::INDEX => {
                    let infos = self.index_infos_of_symbol(id);
                    r.index_infos.extend(infos);
                }
                internal::CONSTRUCTOR => {}
                _ => {
                    // `getNamedMembers`: only what has a value is a property.
                    if !self.symbol_is_value(id) {
                        continue;
                    }
                    let sym_name = &self.symbols.get(id).name;
                    let key = if *sym_name == name { name } else { sym_name.clone() };
                    r.push_property(id, key);
                }
            }
        }
        r
    }

    /// `symbolIsValue`.
    pub(crate) fn symbol_is_value(&mut self, s: SymbolId) -> bool {
        let flags = self.symbols.get(s).flags;
        if flags.intersects(SymbolFlags::VALUE) {
            return true;
        }
        if flags.intersects(SymbolFlags::ALIAS) {
            let target = self.resolve_alias(s);
            return target != s && self.symbols.get(target).flags.intersects(SymbolFlags::VALUE);
        }
        false
    }

    /// `getResolvedMembersOrExportsOfSymbol`'s late-bound half: a member
    /// whose computed name has a literal or a unique symbol type is bound
    /// under the name that type gives it, declarations of one name merged.
    fn late_bound_members(&mut self, sym: SymbolId, is_static: bool) -> Vec<SymbolId> {
        if let Some(v) = self.late_bound.get(&(sym, is_static)) {
            return v.clone();
        }
        // A name that needs its own container's members finds none.
        self.late_bound.insert((sym, is_static), Vec::new());
        let decls = self.symbols.late_members.get(&sym).cloned().unwrap_or_default();
        let mut out: Vec<SymbolId> = Vec::new();
        for (decl, flags, st) in decls {
            if st != is_static {
                continue;
            }
            let Some(key) = self.computed_key_expression(decl) else { continue };
            if !crate::enums::is_entity_name_expression(key) {
                continue;
            }
            let t = self.check_computed_property_name(decl.file, key);
            if !self.flags(t).intersects(TypeFlags::STRING_LITERAL | TypeFlags::NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL) {
                continue;
            }
            let Some(name) = self.property_name_of_type(t) else { continue };
            let existing = out.iter().copied().find(|s| self.symbols.get(*s).name == name && !self.symbols.get(*s).flags.intersects(crate::symbol::excludes(flags)));
            let id = match existing {
                Some(id) => id,
                None => {
                    let mut s = crate::symbol::Symbol::new(SymbolFlags::NONE, name);
                    s.check_flags = CheckFlags::LATE;
                    s.parent = Some(sym);
                    let id = self.symbols.add(s);
                    out.push(id);
                    id
                }
            };
            self.symbols.get_mut(id).add_declaration(decl, flags);
            self.links(id).name_type = Some(t);
            self.symbols.declared.insert(decl, id);
        }
        self.late_bound.insert((sym, is_static), out.clone());
        out
    }

    /// The expression a member's computed name is.
    fn computed_key_expression(&self, d: Decl) -> Option<&'a Expression<'a>> {
        match self.kind(d) {
            AstKind::TSPropertySignature(p) if p.computed => p.key.as_expression(),
            AstKind::TSMethodSignature(m) if m.computed => m.key.as_expression(),
            AstKind::PropertyDefinition(p) if p.computed => p.key.as_expression(),
            AstKind::MethodDefinition(m) if m.computed => m.key.as_expression(),
            AstKind::AccessorProperty(p) if p.computed => p.key.as_expression(),
            _ => None,
        }
    }

    fn static_side_members(&mut self, t: TypeId, class: SymbolId) -> Resolved {
        let mut r = self.members_of_symbol(class, true);
        r.properties.retain(|p| {
            let n = &self.symbols.get(*p).name;
            n != internal::CONSTRUCTOR
        });
        r.property_map.remove(internal::CONSTRUCTOR);
        let ctor = self.symbols.get(class).exports.as_ref().and_then(|e| e.get(internal::CONSTRUCTOR)).copied();
        let declared = self.get_declared_type_of_symbol(class);
        let params = self.interface_type_parameters(declared);
        let instance = if params.is_empty() { declared } else { self.create_type_reference(declared, params.clone()) };
        let mut sigs = match ctor {
            Some(c) => self.signatures_of_symbol(c),
            None => Vec::new(),
        };
        let base_ctor = self.get_base_constructor_type_of_class(declared);
        let base_info = if base_ctor != self.undefined
            && base_ctor != self.error
            && base_ctor != self.null
            && !self.flags(base_ctor).intersects(TypeFlags::ANY)
        {
            let apparent = self.apparent_type(base_ctor);
            if apparent != t
                && apparent != self.error
                && apparent != self.unknown
                && !self.flags(apparent).intersects(TypeFlags::ANY)
                && !self.resolving_members.contains(&apparent)
            {
                Some((apparent, self.resolve_structured_type_members(apparent)))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((_, ref base_r)) = base_info {
            for &p in &base_r.properties {
                let name = &self.symbols.get(p).name;
                if name != internal::CONSTRUCTOR && !r.property_map.contains_key(name.as_str()) {
                    r.property_map.insert(name.clone(), p);
                    r.properties.push(p);
                }
            }
            if r.call_signatures.is_empty() {
                r.call_signatures.clone_from(&base_r.call_signatures);
            }
            for i in &base_r.index_infos {
                if !r.index_infos.iter().any(|x| x.key == i.key) {
                    r.index_infos.push(i.clone());
                }
            }
        }
        if sigs.is_empty() {
            if let Some((base_ty, ref base_r)) = base_info
                && !base_r.construct_signatures.is_empty()
            {
                let heritage_args = self
                    .base_type_node_of_class(declared)
                    .and_then(|(f, h)| h.type_arguments.as_ref().map(|a| (f, a)));
                let type_arguments: Vec<TypeId> = match heritage_args {
                    Some((f, a)) => a.params.iter().map(|x| self.get_type_from_type_node(f, x)).collect(),
                    None => Vec::new(),
                };
                let inst = if !type_arguments.is_empty() {
                    self.get_instantiated_constructors_for_type_arguments(base_ty, type_arguments)
                } else {
                    Vec::new()
                };
                if !inst.is_empty() {
                    sigs = inst;
                } else {
                    sigs.clone_from(&base_r.construct_signatures);
                }
            } else {
                sigs.push(self.add_signature(Signature { is_construct: true, ..Signature::default() }));
            }
        }
        for s in &mut sigs {
            let mut sig = self.signature(*s).clone();
            sig.resolved_return = Some(instance);
            if ctor.is_some() || !params.is_empty() {
                sig.type_parameters.clone_from(&params);
            }
            sig.is_construct = true;
            *s = self.add_signature(sig);
        }
        r.construct_signatures = sigs;
        r
    }

    /// Every signature the declarations of a function, method or signature
    /// symbol declare, overloads in order.
    pub fn signatures_of_symbol(&mut self, sym: SymbolId) -> Vec<SignatureId> {
        let decls = self.symbols.get(sym).declarations.clone();
        let mut out = Vec::new();
        let has_overloads = decls.iter().filter(|d| self.is_overload(**d)).count() > 0;
        for d in decls {
            // Where there are overloads the implementation is not a signature.
            if has_overloads && !self.is_overload(d) && self.has_body(d) {
                continue;
            }
            if let Some(s) = self.signature_of_declaration(d) {
                out.push(s);
            }
        }
        out
    }

    fn is_overload(&self, d: Decl) -> bool {
        match self.kind(d) {
            AstKind::Function(f) => f.body.is_none(),
            AstKind::MethodDefinition(m) => m.value.body.is_none(),
            _ => false,
        }
    }

    fn has_body(&self, d: Decl) -> bool {
        match self.kind(d) {
            AstKind::Function(f) => f.body.is_some(),
            AstKind::MethodDefinition(m) => m.value.body.is_some(),
            _ => false,
        }
    }

    pub fn signature_of_declaration(&mut self, d: Decl) -> Option<SignatureId> {
        let f = d.file;
        Some(match self.kind(d) {
            AstKind::Function(func) => self.signature_from_parts(
                f,
                Some(d),
                func.type_parameters.as_deref(),
                &func.params,
                func.return_type.as_deref().map(|r| &r.type_annotation),
                false,
            ),
            AstKind::ArrowFunctionExpression(a) => self.signature_from_parts(
                f,
                Some(d),
                a.type_parameters.as_deref(),
                &a.params,
                a.return_type.as_deref().map(|r| &r.type_annotation),
                false,
            ),
            AstKind::MethodDefinition(m) => self.signature_from_parts(
                f,
                Some(d),
                m.value.type_parameters.as_deref(),
                &m.value.params,
                m.value.return_type.as_deref().map(|r| &r.type_annotation),
                m.kind == MethodDefinitionKind::Constructor,
            ),
            AstKind::TSMethodSignature(m) => self.signature_from_parts(
                f,
                Some(d),
                m.type_parameters.as_deref(),
                &m.params,
                m.return_type.as_deref().map(|r| &r.type_annotation),
                false,
            ),
            AstKind::TSCallSignatureDeclaration(c) => self.signature_from_parts(
                f,
                Some(d),
                c.type_parameters.as_deref(),
                &c.params,
                c.return_type.as_deref().map(|r| &r.type_annotation),
                false,
            ),
            AstKind::TSConstructSignatureDeclaration(c) => self.signature_from_parts(
                f,
                Some(d),
                c.type_parameters.as_deref(),
                &c.params,
                c.return_type.as_deref().map(|r| &r.type_annotation),
                true,
            ),
            _ => return None,
        })
    }

    fn index_infos_of_symbol(&mut self, sym: SymbolId) -> Vec<IndexInfo> {
        let decls = self.symbols.get(sym).declarations.clone();
        let mut out: Vec<IndexInfo> = Vec::new();
        for d in decls {
            let AstKind::TSIndexSignature(i) = self.kind(d) else { continue };
            let value = self.get_type_from_type_node(d.file, &i.type_annotation.type_annotation);
            let key = self.get_type_from_type_node(d.file, &i.parameter.type_annotation.type_annotation);
            if self.flags(key).intersects(TypeFlags::UNION) {
                let members = self.ty(key).types().to_vec();
                for k in members {
                    if self.is_valid_index_key_type(k) && !out.iter().any(|info| info.key == k) {
                        out.push(IndexInfo { key: k, value, readonly: i.readonly, declaration: Some(d) });
                    }
                }
            } else if !out.iter().any(|info| info.key == key) {
                out.push(IndexInfo { key, value, readonly: i.readonly, declaration: Some(d) });
            }
        }
        out
    }

    /// A tuple's members: its positions, `length`, and `Array`'s over the
    /// union of its elements (the tuple target's base type).
    /// `createTupleTargetType`'s members with the reference's arguments:
    /// an element property for each position before the first variable
    /// one, `length`, and the array the tuple extends, all readonly for a
    /// readonly tuple.
    fn tuple_members(&mut self, target: TypeId, args: Vec<TypeId>) -> Resolved {
        let TypeData::Object(ObjectKind::TupleTarget { element_flags, min_length, readonly, .. }) = self.ty(target).data.clone() else {
            return Resolved::default();
        };
        let arity = element_flags.len();
        let element = self.get_union_type(&args[..arity.min(args.len())]);
        let array = self.create_array_type(element, readonly);
        let mut r = self.resolve_structured_type_members(array);
        let check_flags = if readonly { CheckFlags::READONLY } else { CheckFlags::NONE };
        let mut props = Vec::new();
        let mut combined = ElementFlags::NONE;
        for (i, (arg, flags)) in args.iter().zip(&element_flags).enumerate() {
            combined |= *flags;
            if combined.intersects(ElementFlags::VARIABLE) {
                break;
            }
            let mut sym = crate::symbol::Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT, i.to_string());
            if flags.intersects(ElementFlags::OPTIONAL) {
                sym.flags |= SymbolFlags::OPTIONAL;
            }
            sym.check_flags = check_flags;
            let id = self.symbols.add(sym);
            let t = if flags.intersects(ElementFlags::OPTIONAL) { self.add_optionality(*arg) } else { *arg };
            self.links(id).ty = Some(t);
            props.push(id);
        }
        let length = {
            let mut sym = crate::symbol::Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT, "length");
            sym.check_flags = check_flags;
            let id = self.symbols.add(sym);
            let t = if element_flags.iter().any(|f| f.intersects(ElementFlags::VARIABLE)) {
                self.number
            } else {
                let literals: Vec<TypeId> = (min_length..=arity).map(|n| self.get_literal_type(Literal::num(n as f64))).collect();
                self.get_union_type(&literals)
            };
            self.links(id).ty = Some(t);
            id
        };
        props.push(length);
        let rm = Rc::make_mut(&mut r);
        rm.properties.retain(|p| self.symbols.get(*p).name != "length");
        props.extend(rm.properties.iter().copied());
        rm.set_properties(props, &self.symbols);
        Rc::unwrap_or_clone(r)
    }

    /// `getBaseTypes`: what a class or interface extends.
    /// `getBaseTypes`: a class's base is what its `extends` expression
    /// constructs, an interface's the types its `extends` names, each left
    /// out where it would make the type its own base.
    pub fn get_base_types(&mut self, t: TypeId) -> Vec<TypeId> {
        if let Some(b) = self.base_types.get(&t) {
            return b.clone();
        }
        let Some(sym) = self.ty(t).symbol else { return Vec::new() };
        let flags = self.symbols.get(sym).flags;
        if !self.object_flags(t).intersects(ObjectFlags::CLASS | ObjectFlags::INTERFACE) || !flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE) {
            return Vec::new();
        }
        if !self.push_resolution(Resolving::BaseTypes(t)) {
            return self.base_types_partial.get(&t).cloned().unwrap_or_default();
        }
        self.base_types_partial.insert(t, Vec::new());
        if flags.intersects(SymbolFlags::CLASS) {
            self.resolve_base_types_of_class(t);
        }
        if flags.intersects(SymbolFlags::INTERFACE) {
            self.resolve_base_types_of_interface(t);
        }
        self.pop_resolution();
        let out = self.base_types_partial.remove(&t).unwrap_or_default();
        // Members resolved while the bases were not yet known are resolved
        // again (`ObjectFlagsMembersResolved` cleared).
        self.resolved.remove(&t);
        self.base_types.insert(t, out.clone());
        out
    }

    fn add_base_type(&mut self, t: TypeId, base: TypeId) {
        self.base_types_partial.entry(t).or_default().push(base);
    }

    /// `getBaseTypeNodeOfClass`: the class declaration's `extends`.
    fn base_type_node_of_class(&self, t: TypeId) -> Option<(crate::symbol::FileId, &'a ClassHeritage<'a>)> {
        let sym = self.ty(t).symbol?;
        self.symbols.get(sym).declarations.iter().find_map(|d| match self.kind(*d) {
            AstKind::Class(c) => c.heritage.as_ref().map(|h| (d.file, h)),
            _ => None,
        })
    }

    /// `resolveBaseTypesOfClass`.
    fn resolve_base_types_of_class(&mut self, t: TypeId) {
        let ctor = self.get_base_constructor_type_of_class(t);
        let ctor = self.apparent_type(ctor);
        if !self.flags(ctor).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::ANY) {
            return;
        }
        let Some((f, heritage)) = self.base_type_node_of_class(t) else { return };
        let type_arguments: Vec<TypeId> = match &heritage.type_arguments {
            Some(a) => a.params.iter().map(|x| self.get_type_from_type_node(f, x)).collect(),
            None => Vec::new(),
        };
        let ctor_symbol = self.ty(ctor).symbol;
        let class_symbol = ctor_symbol.filter(|s| self.symbols.get(*s).flags.intersects(SymbolFlags::CLASS));
        let base = if let Some(s) = class_symbol
            && self.are_all_outer_type_parameters_applied(s)
        {
            if !self.type_arguments_fit(s, type_arguments.len()) {
                return;
            }
            self.type_reference_to_symbol(s, type_arguments)
        } else if self.flags(ctor).intersects(TypeFlags::ANY) {
            ctor
        } else {
            let constructors = self.get_instantiated_constructors_for_type_arguments(ctor, type_arguments);
            let Some(&first) = constructors.first() else { return };
            self.return_type_of_signature(first)
        };
        if base == self.error {
            return;
        }
        let reduced = self.get_reduced_type(base);
        if !self.is_valid_base_type(reduced) {
            return;
        }
        if t == reduced || self.has_base_type(reduced, t) {
            return;
        }
        self.add_base_type(t, reduced);
    }

    /// `getInstantiatedConstructorsForTypeArguments`: the construct
    /// signatures taking as many type arguments as were written, instantiated
    /// with them.
    pub(crate) fn get_instantiated_constructors_for_type_arguments(&mut self, t: TypeId, type_arguments: Vec<TypeId>) -> Vec<SignatureId> {
        let count = type_arguments.len();
        let signatures: Vec<SignatureId> = self
            .get_signatures_of_type(t, true)
            .into_iter()
            .filter(|sig| {
                let params = self.signature(*sig).type_parameters.clone();
                count >= self.min_type_argument_count(&params) && count <= params.len()
            })
            .collect();
        signatures
            .into_iter()
            .map(|sig| if self.signature(sig).type_parameters.is_empty() { sig } else { self.get_signature_instantiation(sig, type_arguments.clone()) })
            .collect()
    }

    /// The `extends` clause of the class around a node.
    pub(crate) fn containing_class_heritage(&self, f: crate::symbol::FileId, node: oxc_syntax::node::NodeId) -> Option<(crate::symbol::FileId, &'a ClassHeritage<'a>)> {
        let nodes = self.sem(f).nodes();
        nodes.ancestor_kinds(node).find_map(|k| match k {
            AstKind::Class(c) => Some(c.heritage.as_ref().map(|h| (f, h))),
            _ => None,
        })?
    }

    /// `areAllOuterTypeParametersApplied` for a class's declared type, whose
    /// arguments are its own type parameters: true only where it has no outer
    /// ones.
    fn are_all_outer_type_parameters_applied(&mut self, class: SymbolId) -> bool {
        let declared = self.get_declared_type_of_symbol(class);
        match &self.ty(declared).data {
            TypeData::Object(ObjectKind::Interface { outer_type_parameters, .. }) => outer_type_parameters.is_empty(),
            _ => true,
        }
    }

    /// `getBaseConstructorTypeOfClass`: what the `extends` expression is,
    /// where it can be constructed.
    pub(crate) fn get_base_constructor_type_of_class(&mut self, t: TypeId) -> TypeId {
        if let Some(c) = self.base_constructor_types.get(&t) {
            return *c;
        }
        let Some((f, heritage)) = self.base_type_node_of_class(t) else {
            self.base_constructor_types.insert(t, self.undefined);
            return self.undefined;
        };
        if !self.push_resolution(Resolving::BaseConstructor(t)) {
            return self.error;
        }
        let ctor = self.check_expression(f, &heritage.expression);
        if self.flags(ctor).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) {
            self.resolve_structured_type_members(ctor);
        }
        if !self.pop_resolution() {
            return *self.base_constructor_types.entry(t).or_insert(self.error);
        }
        let valid = self.flags(ctor).intersects(TypeFlags::ANY) || ctor == self.null || self.is_constructor_type(ctor);
        *self.base_constructor_types.entry(t).or_insert(if valid { ctor } else { self.error })
    }

    /// `resolveBaseTypesOfInterface`.
    fn resolve_base_types_of_interface(&mut self, t: TypeId) {
        let Some(sym) = self.ty(t).symbol else { return };
        let decls = self.symbols.get(sym).declarations.clone();
        for d in decls {
            let AstKind::TSInterfaceDeclaration(i) = self.kind(d) else { continue };
            for h in &i.extends {
                let base = self.heritage_type_of_interface(d.file, h);
                let base = self.get_reduced_type(base);
                if base == self.error || !self.is_valid_base_type(base) {
                    continue;
                }
                if t != base && !self.has_base_type(base, t) {
                    self.add_base_type(t, base);
                }
            }
        }
    }

    /// The type an interface's `extends` element names.
    fn heritage_type_of_interface(&mut self, f: crate::symbol::FileId, h: &'a TSInterfaceHeritage<'a>) -> TypeId {
        let args: Vec<TypeId> = match &h.type_arguments {
            Some(a) => a.params.iter().map(|t| self.get_type_from_type_node(f, t)).collect(),
            None => Vec::new(),
        };
        let sym = self.resolve_type_name(f, &h.type_name);
        match sym {
            Some(s) => self.type_reference_to_symbol(s, args),
            None => self.error,
        }
    }

    /// `isValidBaseType`.
    fn is_valid_base_type(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::TYPE_PARAMETER)
            && let Some(c) = self.base_constraint_of_type(t)
        {
            return self.is_valid_base_type(c);
        }
        if self.flags(t).intersects(TypeFlags::OBJECT | TypeFlags::NON_PRIMITIVE | TypeFlags::ANY) {
            return !self.is_generic_mapped_type(t);
        }
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            return self.ty(t).types().to_vec().into_iter().all(|m| self.is_valid_base_type(m));
        }
        false
    }

    // -------------------------------------------------------- properties

    pub fn global_type(&mut self, name: &str) -> Option<TypeId> {
        let s = self.global_symbol(name)?;
        Some(self.get_declared_type_of_symbol(s))
    }

    // ------------------------------------------------- getTypeOfSymbol

    pub fn get_type_of_symbol(&mut self, s: SymbolId) -> TypeId {
        if let Some(t) = self.links.get(&s).and_then(|l| l.ty) {
            return t;
        }
        let sym = self.symbols.get(s).clone();
        if sym.check_flags.intersects(CheckFlags::MAPPED) {
            if !self.push_resolution(Resolving::Type(s)) {
                return self.error;
            }
            let t = self.type_of_mapped_symbol(s);
            self.pop_resolution();
            self.links(s).ty = Some(t);
            return t;
        }
        if sym.check_flags.intersects(CheckFlags::REVERSE_MAPPED) {
            let t = self.type_of_reverse_mapped_symbol(s);
            self.links(s).ty = Some(t);
            return t;
        }
        if sym.check_flags.intersects(CheckFlags::INSTANTIATED) {
            let (target, mapper) = {
                let l = self.links(s);
                (l.target, l.mapper)
            };
            let t = match target {
                Some(target) => {
                    let base = self.get_type_of_symbol(target);
                    self.instantiate_type(base, mapper)
                }
                None => self.error,
            };
            self.links(s).ty = Some(t);
            return t;
        }
        if !self.push_resolution(Resolving::Type(s)) {
            return self.any;
        }
        let mut t = self.type_of_symbol_worker(s, &sym);
        if !self.pop_resolution() && sym.flags.intersects(SymbolFlags::VARIABLE | SymbolFlags::PROPERTY | SymbolFlags::ACCESSOR) {
            t = self.any;
        }
        if let Some(t) = self.links.get(&s).and_then(|l| l.ty) {
            return t;
        }
        self.links(s).ty = Some(t);
        t
    }

    /// `getTypeOfSymbol`'s dispatch, in its order.
    fn type_of_symbol_worker(&mut self, s: SymbolId, sym: &crate::symbol::Symbol) -> TypeId {
        let flags = sym.flags;
        // `getTypeOfPrototypeProperty`: the class's instance type, its type
        // parameters read as `any`.
        if flags.intersects(SymbolFlags::PROTOTYPE) {
            let Some(class) = sym.parent else { return self.error };
            let declared = self.get_declared_type_of_symbol(class);
            let params = self.interface_type_parameters(declared);
            return if params.is_empty() { declared } else { self.create_type_reference(declared, vec![self.any; params.len()]) };
        }
        if flags.intersects(SymbolFlags::ACCESSOR) {
            return self.type_of_accessors(sym);
        }
        if flags.intersects(SymbolFlags::VARIABLE | SymbolFlags::PROPERTY) {
            let Some(d) = sym.value_declaration.or_else(|| sym.declarations.first().copied()) else {
                return self.error;
            };
            if flags.intersects(SymbolFlags::ASSIGNMENT) && matches!(self.kind(d), AstKind::AssignmentExpression(_)) {
                return self.widened_type_for_assignment_declaration(sym);
            }
            return self.type_of_declaration(s, d);
        }
        if flags.intersects(SymbolFlags::FUNCTION | SymbolFlags::METHOD | SymbolFlags::CLASS | SymbolFlags::ENUM | SymbolFlags::VALUE_MODULE) {
            let t = self.create_anonymous_type(Some(s), None);
            if flags.intersects(SymbolFlags::OPTIONAL) && !flags.intersects(SymbolFlags::CLASS) {
                return self.get_optional_type(t);
            }
            return t;
        }
        if flags.intersects(SymbolFlags::ENUM_MEMBER) {
            return self.get_declared_type_of_symbol(s);
        }
        if flags.intersects(SymbolFlags::ALIAS) {
            let target = self.resolve_alias(s);
            return if target == s { self.error } else { self.get_type_of_symbol(target) };
        }
        self.error
    }

    /// `getWidenedTypeForAssignmentDeclaration`: what each `f.x = value`
    /// assigns, as a mutable location reads it.
    fn widened_type_for_assignment_declaration(&mut self, sym: &crate::symbol::Symbol) -> TypeId {
        let mut types = Vec::new();
        for d in &sym.declarations {
            let AstKind::AssignmentExpression(a) = self.kind(*d) else { continue };
            let t = self.check_expression_for_mutable_location(d.file, &a.right, crate::expr::CheckMode::NORMAL);
            let t = if self.is_empty_array_literal_type(t) { self.any_array_type } else { t };
            if !types.contains(&t) {
                types.push(t);
            }
        }
        let t = if types.is_empty() { self.any } else { self.get_union_type(&types) };
        self.get_widened_type(t)
    }

    /// `getOptionalType`: `T | undefined`, where `undefined` is not already
    /// its first constituent.
    pub(crate) fn get_optional_type(&mut self, t: TypeId) -> TypeId {
        if t == self.undefined || (self.flags(t).intersects(TypeFlags::UNION) && self.ty(t).types()[0] == self.undefined) {
            return t;
        }
        self.get_union_type(&[t, self.undefined])
    }

    /// `getWidenedTypeForVariableLikeDeclaration`.
    fn widened_type_for_variable_like_declaration(&mut self, s: SymbolId, d: Decl) -> TypeId {
        let t = self.type_for_variable_like_declaration(s, d, true);
        match t {
            Some(t) => {
                let t = if self.flags(t).intersects(TypeFlags::UNIQUE_ES_SYMBOL) && self.ty(t).symbol != Some(s) && !self.has_type_annotation(d) {
                    self.es_symbol
                } else {
                    t
                };
                self.get_widened_type(t)
            }
            None => {
                // An unannotated pattern with nothing else to go by is the
                // type it implies.
                let pattern = match self.kind(d) {
                    AstKind::FormalParameter(p) => Some(&p.pattern),
                    AstKind::VariableDeclarator(v) => Some(&v.id),
                    AstKind::FormalParameterRest(r) => Some(&r.rest.argument),
                    _ => None,
                };
                match pattern {
                    Some(p @ (BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_))) => self.get_type_from_binding_pattern(d.file, p, false),
                    _ if matches!(self.kind(d), AstKind::FormalParameterRest(_)) => self.any_array_type,
                    _ => self.any,
                }
            }
        }
    }

    fn has_type_annotation(&self, d: Decl) -> bool {
        match self.kind(d) {
            AstKind::VariableDeclarator(v) => v.type_annotation.is_some(),
            AstKind::FormalParameter(p) => p.type_annotation.is_some(),
            AstKind::FormalParameterRest(r) => r.type_annotation.is_some(),
            AstKind::PropertyDefinition(p) => p.type_annotation.is_some(),
            AstKind::TSPropertySignature(p) => p.type_annotation.is_some(),
            _ => false,
        }
    }

    /// `getTypeForVariableLikeDeclaration`.
    fn type_for_variable_like_declaration(&mut self, s: SymbolId, d: Decl, include_optionality: bool) -> Option<TypeId> {
        let f = d.file;
        let kind = self.kind(d);
        let pattern = match kind {
            AstKind::FormalParameter(p) => Some(&p.pattern),
            AstKind::FormalParameterRest(r) => Some(&r.rest.argument),
            _ => None,
        };
        if let Some(pattern) = pattern
            && pattern.get_binding_identifier().is_none()
            && self.symbols.declared.get(&d) != Some(&s)
        {
            let node = self.find_binding_identifier(f, pattern, s)?;
            return Some(self.declared_type_of_binding(f, node));
        }
        if let AstKind::VariableDeclarator(v) = kind {
            if !matches!(v.id, BindingPattern::BindingIdentifier(_)) {
                return Some(self.type_of_binding_element(s, d));
            }
            let nodes = self.sem(f).nodes();
            let stmt = nodes.parent_id(nodes.parent_id(d.node));
            match nodes.kind(stmt) {
                AstKind::ForInStatement(st) => {
                    let e = self.check_expression(f, &st.right);
                    let e = self.get_non_nullable_type(e);
                    let index = self.get_index_type(e);
                    if self.flags(index).intersects(TypeFlags::TYPE_PARAMETER | TypeFlags::INDEX) {
                        return Some(self.get_intersection_type(&[index, self.string], None));
                    }
                    return Some(self.string);
                }
                AstKind::ForOfStatement(st) => return Some(self.check_right_hand_side_of_for_of(f, st)),
                _ => {}
            }
        }
        let (optional, annotation, initializer) = match kind {
            AstKind::VariableDeclarator(v) => (false, v.type_annotation.as_deref(), v.init.as_ref()),
            AstKind::FormalParameter(p) => (p.optional, p.type_annotation.as_deref(), p.initializer.as_deref()),
            AstKind::FormalParameterRest(r) => (false, r.type_annotation.as_deref(), None),
            AstKind::PropertyDefinition(p) => (p.optional, p.type_annotation.as_deref(), p.value.as_ref()),
            AstKind::TSPropertySignature(p) => (p.optional, p.type_annotation.as_deref(), None),
            _ => return None,
        };
        let is_optional = include_optionality && optional;
        let optionality = |c: &mut Self, t: TypeId| if is_optional { c.get_optional_type(t) } else { t };
        if let Some(a) = annotation {
            let t = self.get_type_from_type_node(f, &a.type_annotation);
            return Some(optionality(self, t));
        }
        if let AstKind::VariableDeclarator(v) = kind
            && let Some(auto) = self.auto_type_of_declarator(d, v)
        {
            return Some(auto);
        }
        if matches!(kind, AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_)) {
            if let Some(t) = self.setter_parameter_type_from_getter(d) {
                return Some(t);
            }
            if let Some(t) = self.contextual_parameter_type(d) {
                return Some(optionality(self, t));
            }
        }
        if let Some(init) = initializer {
            let t = self.check_declaration_initializer(f, init);
            let t = self.widened_literal_type_for_initializer(d, t);
            return Some(optionality(self, t));
        }
        None
    }

    /// `getWidenedLiteralTypeForInitializer`: a `const` or `readonly`
    /// declaration keeps its initializer's literal type, fresh or not.
    fn widened_literal_type_for_initializer(&mut self, d: Decl, t: TypeId) -> TypeId {
        let nodes = self.sem(d.file).nodes();
        let constant = match self.kind(d) {
            AstKind::VariableDeclarator(_) => matches!(nodes.parent_kind(d.node), AstKind::VariableDeclaration(v) if matches!(v.kind, VariableDeclarationKind::Const | VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing)),
            AstKind::PropertyDefinition(p) => p.readonly,
            AstKind::FormalParameter(p) => p.readonly,
            _ => false,
        };
        if constant { t } else { self.get_widened_literal_type(t) }
    }

    /// A set accessor's parameter takes the getter's return type.
    fn setter_parameter_type_from_getter(&mut self, d: Decl) -> Option<TypeId> {
        let nodes = self.sem(d.file).nodes();
        let params = nodes.parent_id(d.node);
        let func = nodes.parent_id(params);
        let method = nodes.parent_id(func);
        let accessor = match nodes.kind(method) {
            AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Set => Self::decl(d.file, method),
            AstKind::ObjectProperty(p) if p.kind == PropertyKind::Set => Self::decl(d.file, method),
            _ => return None,
        };
        let sym = self.symbols.declared.get(&accessor).copied()?;
        let getter = self.symbols.get(sym).declarations.clone().into_iter().find_map(|x| match self.kind(x) {
            AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Get => Some(Self::decl(x.file, m.value.node_id())),
            AstKind::ObjectProperty(p) if p.kind == PropertyKind::Get => Some(Self::decl(x.file, p.value.node_id())),
            _ => None,
        })?;
        let sig = self.signature_of_declaration(getter)?;
        Some(self.return_type_of_signature(sig))
    }

    /// The type a variable, parameter or property declaration gives its
    /// symbol (`getTypeOfVariableOrParameterOrProperty`).
    fn type_of_declaration(&mut self, s: SymbolId, d: Decl) -> TypeId {
        let f = d.file;
        match self.kind(d) {
            AstKind::VariableDeclarator(_)
            | AstKind::FormalParameter(_)
            | AstKind::FormalParameterRest(_)
            | AstKind::TSPropertySignature(_)
            | AstKind::PropertyDefinition(_) => self.widened_type_for_variable_like_declaration(s, d),
            AstKind::TSMethodSignature(m) if matches!(m.kind, TSMethodSignatureKind::Get) => match &m.return_type {
                Some(r) => self.get_type_from_type_node(f, &r.type_annotation),
                None => self.any,
            },
            AstKind::TSMethodSignature(_) => self.create_anonymous_type(Some(s), None),
            AstKind::MethodDefinition(m) if m.kind == MethodDefinitionKind::Get => match &m.value.return_type {
                Some(r) => self.get_type_from_type_node(f, &r.type_annotation),
                None => self.any,
            },
            AstKind::ObjectProperty(p) if p.method || matches!(p.kind, PropertyKind::Get) => {
                match &p.value {
                    Expression::FunctionExpression(func) if p.kind == PropertyKind::Get => match &func.return_type {
                        Some(r) => self.get_type_from_type_node(f, &r.type_annotation),
                        None => {
                            let sig = self.signature_of_declaration(Self::decl(f, func.node_id()));
                            match sig {
                                Some(sig) => self.return_type_of_signature(sig),
                                None => self.any,
                            }
                        }
                    },
                    _ => {
                        let t = self.check_expression_cached(f, &p.value);
                        self.get_widened_literal_type(t)
                    }
                }
            }
            AstKind::ObjectProperty(p) => self.check_expression_for_mutable_location(f, &p.value, crate::expr::CheckMode::NORMAL),
            // `getTypeForVariableLikeDeclaration`: what an annotation says,
            // which may only be `any` or `unknown`, else `unknown`.
            AstKind::CatchParameter(p) => match &p.type_annotation {
                Some(a) => self.get_type_from_type_node(f, &a.type_annotation),
                None => self.unknown,
            },
            _ => self.any,
        }
    }

    /// `getTypeOfAccessors`: the getter's annotation, the setter's, then
    /// what the getter's body returns.
    fn type_of_accessors(&mut self, sym: &crate::symbol::Symbol) -> TypeId {
        let mut getter = None;
        let mut setter = None;
        for d in &sym.declarations {
            if let Some((func, is_get)) = self.accessor_function(*d) {
                if is_get {
                    getter.get_or_insert(func);
                } else {
                    setter.get_or_insert(func);
                }
            }
        }
        if let Some(t) = getter.and_then(|g| self.annotated_accessor_type(g, true)) {
            return t;
        }
        if let Some(t) = setter.and_then(|s| self.annotated_accessor_type(s, false)) {
            return t;
        }
        if let Some(g) = getter
            && let Some(sig) = self.signature_of_declaration(g)
            && self.has_body(g)
        {
            return self.return_type_of_signature(sig);
        }
        self.any
    }

    /// `getWriteTypeOfSymbol`, its union and intersection halves aside.
    pub(crate) fn get_write_type_of_symbol(&mut self, s: SymbolId) -> TypeId {
        let (flags, check_flags) = {
            let sym = self.symbols.get(s);
            (sym.flags, sym.check_flags)
        };
        if !flags.intersects(SymbolFlags::ACCESSOR) || check_flags.intersects(CheckFlags::SYNTHETIC_PROPERTY) {
            return self.get_type_of_symbol(s);
        }
        if let Some(t) = self.links(s).write_ty {
            return t;
        }
        let t = if check_flags.intersects(CheckFlags::INSTANTIATED) {
            let (target, mapper) = {
                let l = self.links(s);
                (l.target, l.mapper)
            };
            match target {
                Some(target) => {
                    let base = self.get_write_type_of_symbol(target);
                    self.instantiate_type(base, mapper)
                }
                None => self.error,
            }
        } else {
            let decls = self.symbols.get(s).declarations.clone();
            let setter = decls.into_iter().find_map(|d| self.accessor_function(d).filter(|(_, is_get)| !is_get).map(|(func, _)| func));
            match setter.and_then(|d| self.annotated_accessor_type(d, false)) {
                Some(t) => t,
                None => self.get_type_of_symbol(s),
            }
        };
        self.links(s).write_ty = Some(t);
        t
    }

    /// An accessor declaration's function and whether it is the getter.
    fn accessor_function(&self, d: Decl) -> Option<(Decl, bool)> {
        match self.kind(d) {
            AstKind::MethodDefinition(m) if matches!(m.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Set) => {
                Some((Self::decl(d.file, m.value.node_id()), m.kind == MethodDefinitionKind::Get))
            }
            AstKind::ObjectProperty(p) if matches!(p.kind, PropertyKind::Get | PropertyKind::Set) => {
                Some((Self::decl(d.file, p.value.node_id()), p.kind == PropertyKind::Get))
            }
            AstKind::TSMethodSignature(m) if matches!(m.kind, TSMethodSignatureKind::Get | TSMethodSignatureKind::Set) => Some((d, m.kind == TSMethodSignatureKind::Get)),
            _ => None,
        }
    }

    /// `getAnnotatedAccessorType`: a getter's return annotation or a
    /// setter's parameter annotation.
    fn annotated_accessor_type(&mut self, d: Decl, is_get: bool) -> Option<TypeId> {
        let (return_type, params) = match self.kind(d) {
            AstKind::Function(func) => (func.return_type.as_deref(), Some(&*func.params)),
            AstKind::TSMethodSignature(m) => (m.return_type.as_deref(), Some(&*m.params)),
            _ => return None,
        };
        let node = if is_get {
            &return_type?.type_annotation
        } else {
            let p = params?.items.first()?;
            &p.type_annotation.as_ref()?.type_annotation
        };
        Some(self.get_type_from_type_node(d.file, node))
    }

    /// `T | undefined` for an optional position (`addOptionality`).
    pub fn add_optionality(&mut self, t: TypeId) -> TypeId {
        self.get_union_type(&[t, self.undefined])
    }

    /// `getTypeForBindingElement`: what destructuring the declarator's
    /// declared or initial type gives the name.
    fn type_of_binding_element(&mut self, s: SymbolId, d: Decl) -> TypeId {
        let AstKind::VariableDeclarator(v) = self.kind(d) else { return self.any };
        let Some(node) = self.find_binding_identifier(d.file, &v.id, s) else { return self.any };
        self.declared_type_of_binding(d.file, node)
    }

    fn find_binding_identifier(&self, f: crate::symbol::FileId, p: &BindingPattern<'a>, s: SymbolId) -> Option<oxc_syntax::node::NodeId> {
        match p {
            BindingPattern::BindingIdentifier(id) => (self.binding_symbol(f, id) == Some(s)).then(|| id.node_id()),
            BindingPattern::ObjectPattern(o) => o
                .properties
                .iter()
                .find_map(|p| self.find_binding_identifier(f, &p.value, s))
                .or_else(|| o.rest.as_ref().and_then(|r| self.find_binding_identifier(f, &r.argument, s))),
            BindingPattern::ArrayPattern(a) => a
                .elements
                .iter()
                .flatten()
                .find_map(|e| self.find_binding_identifier(f, e, s))
                .or_else(|| a.rest.as_ref().and_then(|r| self.find_binding_identifier(f, &r.argument, s))),
            BindingPattern::AssignmentPattern(a) => self.find_binding_identifier(f, &a.left, s),
        }
    }

    /// The declared type at a node of a declaration's binding pattern.
    pub(crate) fn declared_type_of_binding(&mut self, f: crate::symbol::FileId, node: oxc_syntax::node::NodeId) -> TypeId {
        let nodes = self.sem(f).nodes();
        let p = nodes.parent_id(node);
        match nodes.kind(p) {
            AstKind::VariableDeclarator(v) => {
                if let Some(a) = &v.type_annotation {
                    return self.get_type_from_type_node(f, &a.type_annotation);
                }
                match &v.init {
                    Some(init) => {
                        let t = self.check_declaration_initializer(f, init);
                        let is_const = matches!(nodes.parent_kind(p), AstKind::VariableDeclaration(decl) if decl.kind == VariableDeclarationKind::Const);
                        if is_const { t } else { self.get_widened_literal_type(t) }
                    }
                    None => {
                        let stmt = nodes.parent_id(nodes.parent_id(p));
                        match nodes.kind(stmt) {
                            AstKind::ForOfStatement(s) => self.check_right_hand_side_of_for_of(f, s),
                            AstKind::ForInStatement(_) => self.string,
                            _ => self.any,
                        }
                    }
                }
            }
            AstKind::FormalParameter(fp) => match self.parameter_symbol(f, fp) {
                Some(param) => self.get_type_of_symbol(param),
                None => self.any,
            },
            AstKind::AssignmentPattern(a) if pattern_node(&a.left) == node => self.binding_element_type(f, p, Some(&a.right)),
            AstKind::BindingRestElement(_) if matches!(nodes.parent_kind(p), AstKind::FormalParameterRest(_)) => {
                let pattern = nodes.parent_id(p);
                let AstKind::FormalParameterRest(rest) = nodes.kind(pattern) else { return self.any };
                let AstKind::FormalParameters(list) = nodes.parent_kind(pattern) else { return self.any };
                let param = self.rest_pattern_parameter_symbol(f, rest, list.items.len());
                self.get_type_of_symbol(param)
            }
            AstKind::BindingProperty(_) | AstKind::ArrayPattern(_) | AstKind::BindingRestElement(_) => self.binding_element_type(f, node, None),
            _ => self.any,
        }
    }

    /// `getBindingElementTypeFromParentType` for the element at `element`,
    /// which carries `default` where it is written with one.
    fn binding_element_type(&mut self, f: crate::symbol::FileId, element: oxc_syntax::node::NodeId, default: Option<&'a Expression<'a>>) -> TypeId {
        self.binding_element_type_from_parent(f, element, default, None)
    }

    /// `getBindingElementTypeFromParentType`, from the type of what the
    /// pattern destructures where one is given (a narrowed one, with no
    /// tuple bounds checked), else the declared one.
    pub(crate) fn binding_element_type_from_parent(
        &mut self,
        f: crate::symbol::FileId,
        element: oxc_syntax::node::NodeId,
        default: Option<&'a Expression<'a>>,
        given_parent: Option<TypeId>,
    ) -> TypeId {
        use crate::ops::{AF_ALLOW_MISSING, AF_EXPRESSION_POSITION};
        let nodes = self.sem(f).nodes();
        let container = nodes.parent_id(element);
        let (pattern, rest) = match nodes.kind(container) {
            AstKind::BindingProperty(_) | AstKind::BindingRestElement(_) => (nodes.parent_id(container), matches!(nodes.kind(container), AstKind::BindingRestElement(_))),
            AstKind::ArrayPattern(_) => (container, false),
            _ => return self.any,
        };
        let mut parent_type = given_parent.unwrap_or_else(|| self.declared_type_of_binding(f, pattern));
        if self.flags(parent_type).intersects(TypeFlags::ANY) {
            return parent_type;
        }
        // A pattern with an initializer that cannot be `undefined` reads
        // nothing `undefined` from the type it destructures.
        let initializer = match nodes.parent_kind(pattern) {
            AstKind::VariableDeclarator(v) => v.init.as_ref(),
            AstKind::FormalParameter(p) => p.initializer.as_deref(),
            AstKind::AssignmentPattern(a) => Some(&a.right),
            _ => None,
        };
        if let Some(init) = initializer {
            let t = self.get_type_of_expression(f, init);
            if !self.get_type_facts(t, TypeFacts::EQ_UNDEFINED).intersects(TypeFacts::EQ_UNDEFINED) {
                parent_type = self.get_type_with_facts(parent_type, TypeFacts::NE_UNDEFINED);
            }
        }
        let flags = AF_EXPRESSION_POSITION | if default.is_some() || given_parent.is_some() { AF_ALLOW_MISSING } else { 0 };
        let t = match nodes.kind(pattern) {
            AstKind::ObjectPattern(o) if rest => {
                let mut names = Vec::new();
                for prop in &o.properties {
                    names.push(self.binding_property_name_type(f, prop));
                }
                let reduced = self.get_reduced_type(parent_type);
                self.get_rest_type(reduced, &names, None)
            }
            AstKind::ObjectPattern(_) => {
                let AstKind::BindingProperty(prop) = nodes.kind(container) else { return self.any };
                let index = self.binding_property_name_type(f, prop);
                let name = prop.key.node_id();
                let declared = self.get_indexed_access_type_or_undefined_ex(parent_type, index, flags, Some((f, name)), None).unwrap_or(self.error);
                self.get_flow_type_of_destructuring(f, container, declared)
            }
            AstKind::ArrayPattern(a) => {
                let usage = crate::iteration::usage::DESTRUCTURING | if rest { 0 } else { crate::iteration::usage::POSSIBLY_OUT_OF_BOUNDS };
                let element_type = self.check_iterated_type_or_element_type(usage, parent_type);
                if rest {
                    let index = a.elements.len();
                    let constraint = self.map_type(parent_type, |c, t| if c.flags(t).intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE) { c.base_constraint_or_type(t) } else { t });
                    if self.every_type(constraint, |c, t| c.is_tuple_type(t)) {
                        self.map_type(constraint, |c, t| c.slice_tuple_type(t, index, 0))
                    } else {
                        self.create_array_type(element_type, false)
                    }
                } else {
                    let index = a.elements.iter().position(|e| e.as_ref().is_some_and(|e| pattern_node(e) == element)).unwrap_or(0);
                    if self.is_array_like_type(parent_type) {
                        let index = self.get_literal_type(Literal::num(index as f64));
                        self.get_indexed_access_type_or_undefined_ex(parent_type, index, flags, Some((f, element)), None).unwrap_or(self.error)
                    } else {
                        element_type
                    }
                }
            }
            _ => return self.any,
        };
        let Some(default) = default else { return t };
        if self.binding_root_has_annotation(f, element) {
            let d = self.check_expression_cached(f, default);
            if !self.get_type_facts(d, TypeFacts::IS_UNDEFINED).intersects(TypeFacts::IS_UNDEFINED) {
                return self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED);
            }
            return t;
        }
        let present = self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED);
        let d = self.check_expression_cached(f, default);
        let union = self.get_union_type_ex(&[present, d], crate::checker::UnionReduction::Subtype, None, None);
        let constant = self.sem(f).nodes().ancestor_kinds(element).find_map(|k| match k {
            AstKind::VariableDeclaration(v) => Some(matches!(v.kind, VariableDeclarationKind::Const | VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing)),
            AstKind::FormalParameter(_) | AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => Some(false),
            _ => None,
        });
        if constant == Some(true) { union } else { self.get_widened_literal_type(union) }
    }

    /// The literal type of a binding property's name.
    fn binding_property_name_type(&mut self, f: crate::symbol::FileId, prop: &'a BindingProperty<'a>) -> TypeId {
        if prop.computed
            && let Some(e) = prop.key.as_expression()
        {
            return self.check_computed_property_name(f, e);
        }
        match crate::binder::property_key_name(&prop.key) {
            Some(n) => self.get_literal_type(Literal::Str(n)),
            None => self.error,
        }
    }

    /// `walkUpBindingElementsAndPatterns(...).Type() != nil`: whether the
    /// declaration a binding element belongs to is annotated.
    fn binding_root_has_annotation(&self, f: crate::symbol::FileId, element: oxc_syntax::node::NodeId) -> bool {
        self.sem(f).nodes().ancestor_kinds(element).find_map(|k| match k {
            AstKind::VariableDeclarator(v) => Some(v.type_annotation.is_some()),
            AstKind::FormalParameter(p) => Some(p.type_annotation.is_some()),
            AstKind::FormalParameterRest(r) => Some(r.type_annotation.is_some()),
            _ => None,
        }) == Some(true)
    }

    /// `checkDeclarationInitializer`: the quick type where there is one,
    /// which is what lets `let y = await f(x)` have a type while `x`'s
    /// flow in a loop still needs `y`.
    fn check_declaration_initializer(&mut self, f: crate::symbol::FileId, init: &'a Expression<'a>) -> TypeId {
        match self.get_quick_type_of_expression(f, init) {
            Some(t) => t,
            None => self.check_expression_cached(f, init),
        }
    }

    /// `autoType` for a `let x;` and `autoArrayType` for a `let x = []`,
    /// whose types flow analysis follows from their assignments.
    fn auto_type_of_declarator(&self, d: Decl, v: &VariableDeclarator<'a>) -> Option<TypeId> {
        let nodes = self.sem(d.file).nodes();
        let declaration = nodes.parent_id(d.node);
        let AstKind::VariableDeclaration(decl) = nodes.kind(declaration) else { return None };
        if decl.declare || self.files[d.file as usize].name.ends_with(".d.ts") {
            return None;
        }
        if matches!(nodes.kind(nodes.parent_id(declaration)), AstKind::ExportDeclaration(_)) {
            return None;
        }
        let is_const = decl.kind == VariableDeclarationKind::Const;
        let null_or_undefined = match &v.init {
            None => true,
            Some(Expression::NullLiteral(_)) => true,
            Some(Expression::Identifier(i)) => i.name == "undefined" && self.resolve_reference(d.file, i).is_none_or(|s| self.symbols.globals.get("undefined") == Some(&s)),
            _ => false,
        };
        if !is_const && null_or_undefined {
            return Some(self.auto_type);
        }
        if let Some(Expression::ArrayExpression(a)) = &v.init
            && a.elements.is_empty()
        {
            return Some(self.auto_array_type);
        }
        None
    }
}

fn pattern_node(p: &BindingPattern<'_>) -> oxc_syntax::node::NodeId {
    match p {
        BindingPattern::BindingIdentifier(b) => b.node_id(),
        BindingPattern::ObjectPattern(o) => o.node_id(),
        BindingPattern::ArrayPattern(a) => a.node_id(),
        BindingPattern::AssignmentPattern(a) => a.node_id(),
    }
}

