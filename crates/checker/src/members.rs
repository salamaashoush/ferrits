//! `resolveStructuredTypeMembers`, `getTypeOfSymbol` and what they stand on:
//! the properties and signatures an object type has, from its declarations,
//! its base types and the mapper it was instantiated under.

use oxc_ast::AstKind;
use oxc_ast::ast::*;

use crate::checker::{Checker, Resolving};
use crate::mapper::Mapper;
use crate::symbol::{CheckFlags, Decl, SymbolFlags, SymbolId, internal};
use crate::types::*;

impl<'a> Checker<'a> {
    // ---------------------------------------------------------- members

    pub fn resolve_structured_type_members(&mut self, t: TypeId) -> Resolved {
        if let Some(r) = self.resolved.get(&t) {
            return r.clone();
        }
        if !self.push_resolution(Resolving::Members(t)) {
            return Resolved::default();
        }
        let r = self.resolve_members_worker(t);
        self.pop_resolution();
        self.resolved.insert(t, r.clone());
        r
    }

    fn resolve_members_worker(&mut self, t: TypeId) -> Resolved {
        let ty = self.ty(t).clone();
        match &ty.data {
            TypeData::Object(ObjectKind::Interface { type_parameters, this_type, .. }) => {
                // The declared members, then each base's not redeclared,
                // as `resolveObjectTypeMembers` does for the target type.
                let Some(sym) = ty.symbol else { return Resolved::default() };
                let mut r = self.members_of_symbol(sym, false);
                let this = this_type.unwrap_or(t);
                let reference = if type_parameters.is_empty() { t } else { self.create_type_reference(t, type_parameters.clone()) };
                let _ = this;
                for base in self.get_base_types(t) {
                    let base_members = self.members_of_type_as(base, reference);
                    self.inherit(&mut r, &base_members);
                }
                r
            }
            TypeData::Object(ObjectKind::Reference { target, args }) => {
                if let TypeData::Object(ObjectKind::TupleTarget { .. }) = &self.ty(*target).data {
                    return self.tuple_members(*target, args.clone());
                }
                let params = self.interface_type_parameters(*target);
                let declared = self.resolve_structured_type_members(*target);
                let this = match &self.ty(*target).data {
                    TypeData::Object(ObjectKind::Interface { this_type: Some(this), .. }) => Some(*this),
                    _ => None,
                };
                let mut sources = params;
                let mut targets = args.clone();
                if let Some(this) = this {
                    sources.push(this);
                    targets.push(t);
                }
                let m = self.mapper(Mapper::Array { sources, targets });
                self.instantiate_resolved(&declared, m)
            }
            TypeData::Object(ObjectKind::Anonymous { mapper, .. }) => {
                let Some(sym) = ty.symbol else { return Resolved::default() };
                let flags = self.symbols.get(sym).flags;
                let base = if flags.intersects(SymbolFlags::TYPE_LITERAL) {
                    self.members_of_symbol(sym, false)
                } else if flags.intersects(SymbolFlags::CLASS) {
                    self.static_side_members(sym)
                } else if flags.intersects(SymbolFlags::FUNCTION | SymbolFlags::METHOD) {
                    Resolved { call_signatures: self.signatures_of_symbol(sym), ..Resolved::default() }
                } else if flags.intersects(SymbolFlags::ENUM | SymbolFlags::MODULE) {
                    self.members_of_symbol(sym, true)
                } else {
                    self.members_of_symbol(sym, false)
                };
                match mapper {
                    Some(m) => self.instantiate_resolved(&base, *m),
                    None => base,
                }
            }
            _ => Resolved::default(),
        }
    }

    /// A base type's members as a derived type sees them, its `this` being
    /// the derived one.
    fn members_of_type_as(&mut self, base: TypeId, this: TypeId) -> Resolved {
        let (target, args) = match &self.ty(base).data {
            TypeData::Object(ObjectKind::Reference { target, args }) => (*target, args.clone()),
            _ => (base, Vec::new()),
        };
        let declared = self.resolve_structured_type_members(target);
        let mut sources = self.interface_type_parameters(target);
        let mut targets = args;
        if let TypeData::Object(ObjectKind::Interface { this_type: Some(t), .. }) = &self.ty(target).data {
            sources.push(*t);
            targets.push(this);
        }
        if sources.is_empty() {
            return declared;
        }
        let m = self.mapper(Mapper::Array { sources, targets });
        self.instantiate_resolved(&declared, m)
    }

    fn inherit(&self, r: &mut Resolved, base: &Resolved) {
        for p in &base.properties {
            let name = &self.symbols.get(*p).name;
            if !r.properties.iter().any(|q| self.symbols.get(*q).name == *name) {
                r.properties.push(*p);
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
    fn members_of_symbol(&mut self, sym: SymbolId, exports: bool) -> Resolved {
        let table = {
            let s = self.symbols.get(sym);
            if exports { s.exports.clone() } else { s.members.clone() }
        };
        let Some(table) = table else { return Resolved::default() };
        let mut entries: Vec<(String, SymbolId)> = table.into_iter().collect();
        entries.sort_by_key(|(_, id)| {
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
                    let s = self.symbols.get(id);
                    if s.flags.intersects(SymbolFlags::TYPE_PARAMETER) {
                        continue;
                    }
                    r.properties.push(id);
                }
            }
        }
        r
    }

    fn static_side_members(&mut self, class: SymbolId) -> Resolved {
        let mut r = self.members_of_symbol(class, true);
        r.properties.retain(|p| {
            let n = &self.symbols.get(*p).name;
            n != internal::CONSTRUCTOR
        });
        let ctor = self.symbols.get(class).exports.as_ref().and_then(|e| e.get(internal::CONSTRUCTOR)).copied();
        let declared = self.get_declared_type_of_symbol(class);
        let params = self.interface_type_parameters(declared);
        let instance = if params.is_empty() { declared } else { self.create_type_reference(declared, params.clone()) };
        let mut sigs = match ctor {
            Some(c) => self.signatures_of_symbol(c),
            None => Vec::new(),
        };
        if sigs.is_empty() {
            sigs.push(self.add_signature(Signature { is_construct: true, ..Signature::default() }));
        }
        for s in &mut sigs {
            let mut sig = self.signature(*s).clone();
            sig.resolved_return = Some(instance);
            sig.type_parameters.clone_from(&params);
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
        let mut out = Vec::new();
        for d in decls {
            let AstKind::TSIndexSignature(i) = self.kind(d) else { continue };
            let value = self.get_type_from_type_node(d.file, &i.type_annotation.type_annotation);
            let key = self.get_type_from_type_node(d.file, &i.parameter.type_annotation.type_annotation);
            out.push(IndexInfo { key, value, readonly: i.readonly, declaration: Some(d) });
        }
        out
    }

    /// A tuple's members: its positions, `length`, and `Array`'s over the
    /// union of its elements (the tuple target's base type).
    fn tuple_members(&mut self, target: TypeId, args: Vec<TypeId>) -> Resolved {
        let TypeData::Object(ObjectKind::TupleTarget { element_flags, fixed_length, .. }) = self.ty(target).data.clone() else {
            return Resolved::default();
        };
        let element = self.get_union_type(&args);
        let array = self.create_array_type(element, false);
        let mut r = self.resolve_structured_type_members(array);
        let mut props = Vec::new();
        for (i, (arg, flags)) in args.iter().zip(&element_flags).enumerate() {
            if !flags.intersects(ElementFlags::FIXED) {
                continue;
            }
            let mut sym = crate::symbol::Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT, i.to_string());
            if flags.intersects(ElementFlags::OPTIONAL) {
                sym.flags |= SymbolFlags::OPTIONAL;
            }
            let id = self.symbols.add(sym);
            let t = if flags.intersects(ElementFlags::OPTIONAL) { self.add_optionality(*arg) } else { *arg };
            self.links(id).ty = Some(t);
            props.push(id);
        }
        let length = {
            let sym = crate::symbol::Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT, "length");
            let id = self.symbols.add(sym);
            let t = if element_flags.iter().all(|f| f.intersects(ElementFlags::REQUIRED)) && fixed_length == element_flags.len() {
                self.get_literal_type(Literal::num(fixed_length as f64))
            } else {
                self.number
            };
            self.links(id).ty = Some(t);
            id
        };
        props.push(length);
        r.properties.retain(|p| self.symbols.get(*p).name != "length");
        props.extend(r.properties);
        r.properties = props;
        r
    }

    /// `getBaseTypes`: what a class or interface extends.
    pub fn get_base_types(&mut self, t: TypeId) -> Vec<TypeId> {
        let Some(sym) = self.ty(t).symbol else { return Vec::new() };
        let decls = self.symbols.get(sym).declarations.clone();
        let mut out = Vec::new();
        for d in decls {
            match self.kind(d) {
                AstKind::TSInterfaceDeclaration(i) => {
                    for h in &i.extends {
                        let args: Vec<TypeId> = match &h.type_arguments {
                            Some(a) => a.params.iter().map(|t| self.get_type_from_type_node(d.file, t)).collect(),
                            None => Vec::new(),
                        };
                        if let Some(sym) = self.resolve_type_name(d.file, &h.type_name) {
                            out.push(self.type_reference_to_symbol(sym, args));
                        }
                    }
                }
                AstKind::Class(c) => {
                    if let Some(h) = &c.heritage
                        && let Some(b) = self.heritage_type(d.file, &h.expression, h.type_arguments.as_deref())
                    {
                        out.push(b);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn heritage_type(&mut self, f: crate::symbol::FileId, e: &'a Expression<'a>, args: Option<&'a TSTypeParameterInstantiation<'a>>) -> Option<TypeId> {
        let sym = match e {
            Expression::Identifier(id) => {
                let s = self.resolve_reference(f, id)?;
                self.resolve_alias(s)
            }
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(id) = &m.object else { return None };
                let s = self.resolve_reference(f, id)?;
                let s = self.resolve_alias(s);
                *self.symbols.get(s).exports.as_ref()?.get(m.property.name.as_str())?
            }
            _ => return None,
        };
        let args: Vec<TypeId> = match args {
            Some(a) => a.params.iter().map(|t| self.get_type_from_type_node(f, t)).collect(),
            None => Vec::new(),
        };
        Some(self.type_reference_to_symbol(sym, args))
    }

    // -------------------------------------------------------- properties

    pub fn get_properties_of_type(&mut self, t: TypeId) -> Vec<SymbolId> {
        let t = self.apparent_type(t);
        self.resolve_structured_type_members(t).properties
    }

    pub fn get_property_of_type(&mut self, t: TypeId, name: &str) -> Option<SymbolId> {
        let t = self.apparent_type(t);
        if self.flags(t).intersects(TypeFlags::UNION) {
            return self.union_property(t, name);
        }
        let r = self.resolve_structured_type_members(t);
        let found = r.properties.into_iter().find(|p| self.symbols.get(*p).name == name);
        if found.is_some() {
            return found;
        }
        // `Function` and `Object` members of anything callable or an object.
        if !r.call_signatures.is_empty() || !r.construct_signatures.is_empty() {
            let function = self.global_type("Function")?;
            let fr = self.resolve_structured_type_members(function);
            if let Some(p) = fr.properties.into_iter().find(|p| self.symbols.get(*p).name == name) {
                return Some(p);
            }
        }
        let object = self.global_type("Object")?;
        if object == t {
            return None;
        }
        let or = self.resolve_structured_type_members(object);
        or.properties.into_iter().find(|p| self.symbols.get(*p).name == name)
    }

    /// A property every member of a union has, its type their union
    /// (`createUnionOrIntersectionProperty`).
    fn union_property(&mut self, t: TypeId, name: &str) -> Option<SymbolId> {
        let members = self.ty(t).types().to_vec();
        let mut types = Vec::new();
        let mut first = None;
        let mut optional = false;
        for m in members {
            let p = self.get_property_of_type(m, name)?;
            first.get_or_insert(p);
            optional |= self.symbols.get(p).flags.intersects(SymbolFlags::OPTIONAL);
            types.push(self.get_type_of_symbol(p));
        }
        let first = first?;
        let mut sym = crate::symbol::Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT, name);
        if optional {
            sym.flags |= SymbolFlags::OPTIONAL;
        }
        sym.declarations = self.symbols.get(first).declarations.clone();
        sym.check_flags = CheckFlags::SYNTHETIC_PROPERTY;
        let id = self.symbols.add(sym);
        let ty = self.get_union_type(&types);
        self.links(id).ty = Some(ty);
        Some(id)
    }

    pub fn global_type(&mut self, name: &str) -> Option<TypeId> {
        let s = self.global_symbol(name)?;
        Some(self.get_declared_type_of_symbol(s))
    }

    /// `getApparentType`: a primitive as its wrapper interface, a type
    /// parameter as its constraint.
    pub fn apparent_type(&mut self, t: TypeId) -> TypeId {
        let f = self.flags(t);
        let wrapper = if f.intersects(TypeFlags::STRING_LIKE) {
            Some("String")
        } else if f.intersects(TypeFlags::NUMBER_LIKE) {
            Some("Number")
        } else if f.intersects(TypeFlags::BIG_INT_LIKE) {
            Some("BigInt")
        } else if f.intersects(TypeFlags::BOOLEAN_LIKE) {
            Some("Boolean")
        } else if f.intersects(TypeFlags::ES_SYMBOL_LIKE) {
            Some("Symbol")
        } else if f.intersects(TypeFlags::NON_PRIMITIVE) {
            Some("Object")
        } else {
            None
        };
        if let Some(w) = wrapper {
            return self.global_type(w).unwrap_or(self.empty_object);
        }
        if f.intersects(TypeFlags::TYPE_PARAMETER) {
            let c = self.constraint_of_type_parameter(t).unwrap_or(self.unknown);
            return if c == t { self.unknown } else { self.apparent_type(c) };
        }
        t
    }

    // ------------------------------------------------- getTypeOfSymbol

    pub fn get_type_of_symbol(&mut self, s: SymbolId) -> TypeId {
        if let Some(t) = self.links.get(&s).and_then(|l| l.ty) {
            return t;
        }
        let sym = self.symbols.get(s).clone();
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
        let t = self.type_of_symbol_worker(s, &sym);
        self.pop_resolution();
        self.links(s).ty = Some(t);
        t
    }

    fn type_of_symbol_worker(&mut self, s: SymbolId, sym: &crate::symbol::Symbol) -> TypeId {
        let flags = sym.flags;
        if flags.intersects(SymbolFlags::ALIAS) {
            let target = self.resolve_alias(s);
            return if target == s { self.error } else { self.get_type_of_symbol(target) };
        }
        if flags.intersects(SymbolFlags::FUNCTION | SymbolFlags::METHOD | SymbolFlags::CLASS | SymbolFlags::ENUM | SymbolFlags::VALUE_MODULE) {
            return self.create_anonymous_type(Some(s), None);
        }
        if flags.intersects(SymbolFlags::ENUM_MEMBER) {
            return self.number;
        }
        let Some(d) = sym.value_declaration.or_else(|| sym.declarations.first().copied()) else {
            return self.error;
        };
        let optional = flags.intersects(SymbolFlags::OPTIONAL);
        let declared = self.type_of_declaration(s, d);
        if optional { self.add_optionality(declared) } else { declared }
    }

    /// The type a variable, parameter or property declaration gives its
    /// symbol (`getTypeOfVariableOrParameterOrProperty`).
    fn type_of_declaration(&mut self, s: SymbolId, d: Decl) -> TypeId {
        let f = d.file;
        match self.kind(d) {
            AstKind::VariableDeclarator(v) => {
                // A destructuring declares several names at one declarator.
                if !matches!(v.id, BindingPattern::BindingIdentifier(_)) {
                    return self.type_of_binding_element(s, d);
                }
                if let Some(a) = &v.type_annotation {
                    return self.get_type_from_type_node(f, &a.type_annotation);
                }
                if let Some(auto) = self.auto_type_of_declarator(d, v) {
                    return auto;
                }
                match &v.init {
                    Some(init) => {
                        let t = self.check_declaration_initializer(f, init);
                        let is_const = matches!(self.sem(f).nodes().parent_kind(d.node), AstKind::VariableDeclaration(decl) if decl.kind == VariableDeclarationKind::Const);
                        if is_const { self.widen_type_for_const(t) } else { self.get_widened_literal_type(t) }
                    }
                    None => {
                        let nodes = self.sem(f).nodes();
                        let stmt = nodes.parent_id(nodes.parent_id(d.node));
                        match nodes.kind(stmt) {
                            AstKind::ForInStatement(_) => self.string,
                            AstKind::ForOfStatement(s) => self.check_right_hand_side_of_for_of(f, s),
                            _ => self.any,
                        }
                    }
                }
            }
            AstKind::FormalParameter(p) => {
                let base = match &p.type_annotation {
                    Some(a) => self.get_type_from_type_node(f, &a.type_annotation),
                    None => match self.contextual_parameter_type(d) {
                        Some(t) => t,
                        None => match &p.initializer {
                            Some(init) => {
                                let t = self.check_expression_cached(f, init);
                                self.get_widened_literal_type(t)
                            }
                            None => self.any,
                        },
                    },
                };
                if p.optional && !base_is_any(self, base) { self.add_optionality(base) } else { base }
            }
            AstKind::FormalParameterRest(r) => match &r.type_annotation {
                Some(a) => self.get_type_from_type_node(f, &a.type_annotation),
                None => self.create_array_type(self.any, false),
            },
            AstKind::TSPropertySignature(p) => match &p.type_annotation {
                Some(a) => self.get_type_from_type_node(f, &a.type_annotation),
                None => self.any,
            },
            AstKind::PropertyDefinition(p) => match (&p.type_annotation, &p.value) {
                (Some(a), _) => self.get_type_from_type_node(f, &a.type_annotation),
                (None, Some(init)) => {
                    let t = self.check_expression_cached(f, init);
                    self.get_widened_literal_type(t)
                }
                (None, None) => self.any,
            },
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
            AstKind::ObjectProperty(p) => self.check_expression_for_mutable_location(f, &p.value),
            AstKind::CatchParameter(_) => self.unknown,
            _ => self.any,
        }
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
    fn declared_type_of_binding(&mut self, f: crate::symbol::FileId, node: oxc_syntax::node::NodeId) -> TypeId {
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
            AstKind::AssignmentPattern(a) => {
                let t = self.declared_type_of_binding(f, p);
                let non_undefined = self.get_type_with_facts(t, crate::facts::TypeFacts::NE_UNDEFINED);
                let d = self.check_expression_cached(f, &a.right);
                let d = self.get_widened_literal_type(d);
                self.get_union_type(&[non_undefined, d])
            }
            AstKind::BindingProperty(bp) => {
                let pattern = nodes.parent_id(p);
                let parent = self.declared_type_of_binding(f, pattern);
                match crate::binder::property_key_name(&bp.key) {
                    Some(name) => self.type_of_destructured_property(parent, &name),
                    None => self.any,
                }
            }
            AstKind::ArrayPattern(a) => {
                let parent = self.declared_type_of_binding(f, p);
                let index = a.elements.iter().position(|e| e.as_ref().is_some_and(|e| pattern_node(e) == node)).unwrap_or(0);
                self.type_of_destructured_array_element(parent, index)
            }
            AstKind::BindingRestElement(_) => {
                let pattern = nodes.parent_id(p);
                let parent = self.declared_type_of_binding(f, pattern);
                match nodes.kind(pattern) {
                    AstKind::ArrayPattern(_) => self.type_of_destructured_spread_expression(parent),
                    _ => parent,
                }
            }
            _ => self.any,
        }
    }

    /// `checkDeclarationInitializer`, computed from a known point: a
    /// declared type must not rest on a loop's incomplete types.
    fn check_declaration_initializer(&mut self, f: crate::symbol::FileId, init: &'a Expression<'a>) -> TypeId {
        let save_stack = std::mem::take(&mut self.flow.loop_stack);
        let save_cache = self.flow.type_cache.take();
        let t = self.check_expression_cached(f, init);
        self.flow.loop_stack = save_stack;
        self.flow.type_cache = save_cache;
        t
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

fn base_is_any(c: &Checker<'_>, t: TypeId) -> bool {
    c.flags(t).intersects(TypeFlags::ANY)
}
