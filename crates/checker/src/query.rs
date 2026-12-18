//! `getTypeAtLocation`: the type at a node of the syntax, which is what a
//! test compares against `tsc`'s own baselines. The file is checked first,
//! as `tsc` checks it, and every expression's type is read from where the
//! check left it; a name reads its symbol's.

use std::rc::Rc;
use oxc_ast::AstKind;
use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::symbol::{Decl, FileId};
use crate::types::{Literal, ObjectKind, TypeData, TypeFlags, TypeId};

impl Checker<'_> {
    /// What a reference is declared to hold, before any test or store on
    /// the way to it narrows it: a name's declared type, or a property's
    /// as its object declares it.
    pub fn declared_type_at(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        self.check_source_file(f);
        let nodes = self.sem(f).nodes();
        match nodes.kind(node) {
            AstKind::IdentifierReference(id) => {
                let s = self.resolve_reference(f, id)?;
                let s = self.resolve_alias(s);
                Some(self.get_type_of_symbol(s))
            }
            AstKind::StaticMemberExpression(m) => {
                let object = self.type_at_node(f, m.object.node_id())?;
                let object = self.get_non_nullable_type(object);
                self.get_type_of_property_of_type(object, m.property.name.as_str())
            }
            _ => None,
        }
    }

    /// The argument a program's own type guard is about at a call, `v` in
    /// `isText(v)`: a claim the program makes rather than a test, which a
    /// compiler keeps checking where the value is read. A guard the platform
    /// declares is a test and is not one.
    pub fn guarded_argument(&mut self, f: FileId, call: NodeId) -> Option<NodeId> {
        self.check_source_file(f);
        let AstKind::CallExpression(c) = self.sem(f).nodes().kind(call) else { return None };
        let sig = self.get_effects_signature(f, c)?;
        let declared = self.signature(sig).declaration?;
        if self.files[declared.file as usize].name.starts_with("lib.") {
            return None;
        }
        let p = self.get_type_predicate_of_signature(sig)?;
        self.type_predicate_argument(&p, c)
    }

    /// What a call's type parameters were inferred as, by name, where the
    /// signature it resolved to is an instance of a generic one.
    pub fn inferred_type_arguments(&mut self, f: FileId, call: NodeId) -> Option<Vec<(String, TypeId)>> {
        self.check_source_file(f);
        let s = self.get_resolved_signature(f, call, crate::expr::CheckMode::NORMAL);
        let sig = self.signature(s).clone();
        let (target, mapper) = (sig.target?, sig.mapper?);
        let params = self.signature(target).type_parameters.clone();
        let mut out = Vec::with_capacity(params.len());
        for p in params {
            let name = self.ty(p).symbol.map(|s| self.symbols.get(s).name.clone())?;
            out.push((name, self.instantiate_type(p, Some(mapper))));
        }
        Some(out)
    }

    /// The pattern a destructured name read at `node` came out of, where a
    /// test on a sibling narrows it.
    pub fn destructured_at(&mut self, f: FileId, node: NodeId) -> Option<NodeId> {
        self.check_source_file(f);
        let AstKind::IdentifierReference(id) = self.sem(f).nodes().kind(node) else { return None };
        let s = self.resolve_reference(f, id)?;
        self.narrowing_pattern(f, s).map(|at| at.pattern)
    }

    /// What a destructured name holds at `node`, its pattern's parent given
    /// as `parent` and narrowed by the tests on the way there.
    pub fn narrow_destructured(&mut self, f: FileId, node: NodeId, parent: TypeId) -> Option<TypeId> {
        self.check_source_file(f);
        let AstKind::IdentifierReference(id) = self.sem(f).nodes().kind(node) else { return None };
        let s = self.resolve_reference(f, id)?;
        let at = self.narrowing_pattern(f, s)?;
        self.narrow_through_pattern(f, at, parent, node)
    }

    /// What a property read by a binding pattern holds where the pattern
    /// is: `declared`, the member's type as the host holds it, narrowed by
    /// the tests and stores on the way to the pattern.
    pub fn narrow_binding_property(&mut self, f: FileId, property: NodeId, declared: TypeId) -> TypeId {
        self.check_source_file(f);
        self.get_flow_type_of_destructuring(f, property, declared)
    }

    /// An object type holding these properties, by name, type and whether
    /// each is optional, made as `new_object` and then filled so a type may
    /// hold itself.
    pub fn new_object(&mut self) -> TypeId {
        let t = self.create_anonymous_type(None, None);
        self.resolved.insert(t, Rc::new(crate::types::Resolved::default()));
        t
    }

    pub fn set_object_properties(&mut self, t: TypeId, properties: &[(String, TypeId, bool)]) {
        use crate::symbol::{Symbol, SymbolFlags};
        let mut ids = Vec::with_capacity(properties.len());
        for (name, pt, optional) in properties {
            let flags = SymbolFlags::PROPERTY | SymbolFlags::TRANSIENT | if *optional { SymbolFlags::OPTIONAL } else { SymbolFlags::NONE };
            let id = self.symbols.add(Symbol::new(flags, name.clone()));
            self.links(id).ty = Some(*pt);
            ids.push(id);
        }
        self.resolved.insert(
            t,
            Rc::new(crate::types::Resolved::from_properties(ids, Vec::new(), Vec::new(), Vec::new(), &self.symbols)),
        );
    }

    /// A function type a host declares: its parameters' types, how many a
    /// call must pass, whether the last is a rest, and its result.
    /// A function type of one signature, a call or with `construct` a `new`.
    pub fn function_type(&mut self, params: &[TypeId], min_args: usize, rest: bool, ret: TypeId, construct: bool) -> TypeId {
        use crate::symbol::{Symbol, SymbolFlags};
        let mut ids = Vec::with_capacity(params.len());
        for (i, p) in params.iter().enumerate() {
            let id = self.symbols.add(Symbol::new(SymbolFlags::FUNCTION_SCOPED_VARIABLE | SymbolFlags::TRANSIENT, format!("arg{i}")));
            self.links(id).ty = Some(*p);
            ids.push(id);
        }
        let s = self.add_signature(crate::types::Signature {
            parameters: ids,
            min_argument_count: min_args,
            has_rest: rest,
            resolved_return: Some(ret),
            ..Default::default()
        });
        if construct {
            self.anonymous_with_signatures(Vec::new(), vec![s])
        } else {
            self.anonymous_with_signatures(vec![s], Vec::new())
        }
    }

    /// Whether a declaration in play answers a module specifier or a global
    /// name, which a host need not then declare.
    pub fn knows_module(&self, spec: &str) -> bool {
        self.symbols.ambient_modules.contains_key(spec)
    }

    /// `spec` read as the module `target` the declarations in play already
    /// declare: a second name for one module. False where they declare none.
    pub fn alias_module(&mut self, spec: &str, target: &str) -> bool {
        let Some(module) = self.symbols.ambient_modules.get(target).copied() else { return false };
        self.symbols.ambient_modules.insert(spec.to_string(), module);
        true
    }

    /// Every declaration of the symbol a declaration merged into, the
    /// first being the one it merged into: an interface a `declare module`
    /// block writes answers the interface of the module it augments.
    pub fn merged_declarations(&self, file: FileId, node: NodeId) -> Vec<(FileId, NodeId)> {
        let Some(s) = self.symbols.declared.get(&crate::symbol::Decl { file, node }) else { return Vec::new() };
        self.symbols.get(*s).declarations.iter().map(|d| (d.file, d.node)).collect()
    }

    pub fn knows_global(&self, name: &str) -> bool {
        self.symbols.globals.contains_key(name)
    }

    /// A module a host declares, for a specifier no declaration answers:
    /// its exports by name and the type of the value each is.
    pub fn declare_host_module(&mut self, spec: &str, exports: &[(String, TypeId)]) {
        use crate::symbol::{Symbol, SymbolFlags};
        if self.symbols.ambient_modules.contains_key(spec) {
            return;
        }
        let module = self.symbols.add(Symbol::new(SymbolFlags::VALUE_MODULE | SymbolFlags::TRANSIENT, format!("\"{spec}\"")));
        let mut table = crate::symbol::SymbolTable::default();
        for (name, t) in exports {
            let id = self.symbols.add(Symbol::new(SymbolFlags::BLOCK_SCOPED_VARIABLE | SymbolFlags::TRANSIENT, name.clone()));
            self.links(id).ty = Some(*t);
            table.insert(name.clone(), id);
        }
        self.symbols.get_mut(module).exports = Some(table);
        self.symbols.ambient_modules.insert(spec.to_string(), module);
    }

    /// A global type name a host declares, which the declarations in play do
    /// not; a name they declare is left as they declare it.
    pub fn declare_host_type(&mut self, name: &str, t: TypeId) {
        use crate::symbol::{Symbol, SymbolFlags};
        if self.symbols.globals.contains_key(name) {
            return;
        }
        let id = self.symbols.add(Symbol::new(SymbolFlags::TYPE_ALIAS | SymbolFlags::TRANSIENT, name.to_string()));
        self.links(id).declared = Some(t);
        self.symbols.globals.insert(name.to_string(), id);
    }

    /// `t` with each type parameter it mentions that `names` binds replaced
    /// by the type bound, then resolved as `tsc` resolves an instantiation:
    /// a conditional, an indexed access or `NoInfer` over a bound parameter
    /// is the type it comes to. `t` itself where it mentions none.
    pub fn instantiate_by_names(&mut self, t: TypeId, names: &[(String, TypeId)]) -> TypeId {
        if names.is_empty() || !self.could_contain_type_variables(t) {
            return t;
        }
        let m = self.mapper(crate::mapper::Mapper::Names(names.to_vec()));
        self.instantiate_type(t, Some(m))
    }

    /// `t` with every type parameter it still mentions read at its
    /// constraint, resolved as an instantiation is.
    pub fn instantiate_at_constraints(&mut self, t: TypeId) -> TypeId {
        if !self.could_contain_type_variables(t) {
            return t;
        }
        let m = self.mapper(crate::mapper::Mapper::Constraints);
        self.instantiate_type(t, Some(m))
    }

    /// Whether two types are one type, a fresh literal and its regular
    /// twin being one.
    pub fn same_type(&mut self, a: TypeId, b: TypeId) -> bool {
        a == b || self.get_regular_type_of_literal_type(a) == self.get_regular_type_of_literal_type(b)
    }

    /// What a reference holds where it is read had it been declared
    /// `declared`: the check stage's narrowing over a declared type the host
    /// gives, where the host knows more than the declaration says.
    pub fn narrow_reference(&mut self, f: FileId, node: NodeId, declared: TypeId) -> TypeId {
        self.check_source_file(f);
        // A variable's flow starts where `checkIdentifier` starts it: a
        // closure's read of one assigned after it reads the declared type.
        if let AstKind::IdentifierReference(id) = self.sem(f).nodes().kind(node)
            && let Some(symbol) = self.resolve_reference(f, id)
        {
            let symbol = self.resolve_alias(symbol);
            let immediate = self.symbols.get(symbol).value_declaration;
            if let Some(declaration) = immediate {
                let start = self.identifier_flow_start(f, node, symbol, declaration, immediate, declared);
                return self.get_flow_type_of_reference(f, node, declared, Some(start.initial), start.container);
            }
        }
        self.get_flow_type_of_reference(f, node, declared, Some(declared), None)
    }

    /// `narrow_reference` with only the tests on the way narrowing, a store
    /// leaving the declared type as it is: for a host whose binding holds
    /// a cell a store does not change the type of.
    pub fn narrow_reference_by_tests(&mut self, f: FileId, node: NodeId, declared: TypeId) -> TypeId {
        let keep = std::mem::replace(&mut self.stores_keep_declared, true);
        let t = self.narrow_reference(f, node, declared);
        self.stores_keep_declared = keep;
        t
    }

    /// `narrow_reference` with every assertion taken at its word, for a
    /// host asking whether any value of `declared` can reach `node`.
    pub fn narrow_reference_exact(&mut self, f: FileId, node: NodeId, declared: TypeId) -> TypeId {
        let keep = std::mem::replace(&mut self.options.assertions_keep_impossible, false);
        let t = self.narrow_reference(f, node, declared);
        self.options.assertions_keep_impossible = keep;
        t
    }

    /// Whether `tsc` (without `closure_assignments_keep_declared`) narrows the
    /// identifier reference at `node` to `never` because its only writes live
    /// inside closures.
    pub fn is_tsc_closure_never(&mut self, f: FileId, node: NodeId) -> bool {
        if !self.options.closure_assignments_keep_declared {
            return self.type_at_node(f, node).is_some_and(|t| self.flags(t).intersects(TypeFlags::NEVER));
        }
        let Some(declared) = self.declared_type_at(f, node) else { return false };
        let keep = std::mem::replace(&mut self.options.closure_assignments_keep_declared, false);
        let flow_ty = self.narrow_reference(f, node, declared);
        self.options.closure_assignments_keep_declared = keep;
        self.flags(flow_ty).intersects(TypeFlags::NEVER)
    }

    /// Types a host builds to ask the check stage about: an intrinsic by
    /// name, a literal, a union, an array, a global declared type.
    pub fn intrinsic_type(&self, name: &str) -> Option<TypeId> {
        Some(match name {
            "string" => self.string,
            "number" => self.number,
            "boolean" => self.boolean,
            "bigint" => self.bigint,
            "symbol" => self.es_symbol,
            "undefined" => self.undefined,
            "null" => self.null,
            "unknown" => self.unknown,
            "any" => self.any,
            "never" => self.never,
            "void" => self.void,
            "object" => self.non_primitive,
            _ => return None,
        })
    }

    pub fn string_literal_type(&mut self, v: &str) -> TypeId {
        self.get_literal_type(Literal::Str(v.to_string()))
    }

    pub fn number_literal_type(&mut self, v: f64) -> TypeId {
        self.get_literal_type(Literal::num(v))
    }

    pub fn boolean_literal_type(&self, v: bool) -> TypeId {
        if v { self.true_ } else { self.false_ }
    }

    pub fn union_of(&mut self, types: &[TypeId]) -> TypeId {
        self.get_union_type(types)
    }

    pub fn array_of(&mut self, element: TypeId) -> TypeId {
        self.create_array_type(element, false)
    }

    /// `{ [key: string]: value }`.
    pub fn string_record_of(&mut self, value: TypeId) -> TypeId {
        let t = self.create_anonymous_type(None, None);
        self.types[t.0 as usize].object_flags |= crate::types::ObjectFlags::OBJECT_REST_TYPE;
        let index_infos = vec![crate::types::IndexInfo { key: self.string, value, readonly: false, declaration: None }];
        self.resolved.insert(t, Rc::new(crate::types::Resolved { index_infos, ..Default::default() }));
        t
    }

    /// Which of its callee's signatures the call at `node` resolves to, by
    /// position in declaration order, where the callee has several and the
    /// call resolves to one of them.
    pub fn chosen_overload(&mut self, f: FileId, node: NodeId) -> Option<usize> {
        self.check_source_file(f);
        let _ = self.get_resolved_signature(f, node, crate::expr::CheckMode::NORMAL);
        self.chosen_overloads.get(&Decl { file: f, node }).copied()
    }

    /// A tuple of these elements, each required unless marked optional.
    pub fn tuple_of(&mut self, elements: &[(TypeId, bool)]) -> TypeId {
        let types = elements.iter().map(|e| e.0).collect();
        let flags = elements
            .iter()
            .map(|e| if e.1 { crate::types::ElementFlags::OPTIONAL } else { crate::types::ElementFlags::REQUIRED })
            .collect();
        let labels = vec![None; elements.len()];
        self.create_tuple_type(types, flags, false, labels)
    }

    /// An open tuple `[...elements, ...rest[]]`.
    pub fn open_tuple_of(&mut self, elements: &[(TypeId, bool)], rest: TypeId) -> TypeId {
        let mut types = Vec::with_capacity(elements.len() + 1);
        let mut flags = Vec::with_capacity(elements.len() + 1);
        for &(t, opt) in elements {
            types.push(t);
            flags.push(if opt {
                crate::types::ElementFlags::OPTIONAL
            } else {
                crate::types::ElementFlags::REQUIRED
            });
        }
        types.push(rest);
        flags.push(crate::types::ElementFlags::REST);
        let labels = vec![None; types.len()];
        self.create_tuple_type(types, flags, false, labels)
    }

    /// Whether `t` is `{}` representing `NonNullable<unknown>`: either the
    /// checker's intrinsic `empty_object` (from nullish narrowing /
    /// `get_non_nullable_type`) or `NonNullable`'s `{}` from `lib.es5.d.ts`,
    /// distinct from a user-written empty interface or `type Env = {}`.
    pub fn is_non_nullable_empty_object(&self, t: TypeId) -> bool {
        if t == self.empty_object {
            return true;
        }
        if let Some(alias) = &self.ty(t).alias
            && self.symbols.get(alias.symbol).name == "NonNullable"
        {
            return true;
        }
        if let Some(sym) = self.ty(t).symbol
            && let Some(d) = self.symbols.get(sym).declarations.first()
            && self.files[d.file as usize].name.starts_with("lib.")
        {
            return true;
        }
        false
    }

    /// The instance type of the class declared at `node`, its type parameters
    /// given `args`.
    pub fn class_instance_type(&mut self, f: FileId, node: NodeId, args: Vec<TypeId>) -> Option<TypeId> {
        let s = *self.symbols.declared.get(&Decl { file: f, node })?;
        let params = self.local_type_parameters_of_symbol(s);
        let args = if params.is_empty() { args } else { self.fill_missing_type_arguments(&params, args) };
        Some(if args.is_empty() { self.get_declared_type_of_symbol(s) } else { self.type_reference_to_symbol(s, args) })
    }

    /// A global type by name, its type parameters given `args`.
    pub fn global_type_of(&mut self, name: &str, args: Vec<TypeId>) -> Option<TypeId> {
        let s = self.global_symbol(name)?;
        if !self.symbols.get(s).flags.intersects(crate::symbol::SymbolFlags::TYPE) {
            return None;
        }
        // A generic named bare is its defaults, `Uint8Array<ArrayBufferLike>`,
        // as a reference written without arguments is.
        let params = self.local_type_parameters_of_symbol(s);
        let args = if params.is_empty() { args } else { self.fill_missing_type_arguments(&params, args) };
        Some(if args.is_empty() { self.get_declared_type_of_symbol(s) } else { self.type_reference_to_symbol(s, args) })
    }

    /// What a function's body answers as `tsc` infers its return type, the
    /// value an `async` one's promise settles with. `None` for a generator,
    /// whose answer is the `Generator` and not what it returns.
    pub fn body_return_type(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        self.check_source_file(f);
        let d = Decl { file: f, node };
        let (is_async, is_generator) = self.function_flags(d);
        if is_generator {
            return None;
        }
        let s = self.signature_of_declaration(d)?;
        let t = self.return_type_of_signature(s);
        Some(if is_async { self.get_awaited_type(t) } else { t })
    }

    /// What a synchronous generator function's `yield`s hand over, its
    /// `return` hands back and its `yield`s are sent, as `tsc` reads them
    /// off the return type it declared or inferred. `None` for anything else.
    pub fn generator_types(&mut self, f: FileId, node: NodeId) -> Option<(TypeId, TypeId, TypeId)> {
        self.check_source_file(f);
        let d = Decl { file: f, node };
        let (is_async, is_generator) = self.function_flags(d);
        if !is_generator || is_async {
            return None;
        }
        let s = self.signature_of_declaration(d)?;
        let t = self.return_type_of_signature(s);
        let types = self.get_iteration_types_of_generator_function_return_type(t, false);
        use crate::iteration::IterationTypeKind as K;
        Some((types.get(K::Yield)?, types.get(K::Return)?, types.get(K::Next)?))
    }

    /// Whether the `switch` at `node` names every value its discriminant can
    /// take, as `tsc` decides it: an enum's members, a union's literals, a
    /// `typeof`'s answers.
    pub fn switch_is_exhaustive(&mut self, f: FileId, node: NodeId) -> bool {
        self.check_source_file(f);
        let AstKind::SwitchStatement(s) = self.sem(f).nodes().kind(node) else { return false };
        self.is_exhaustive_switch_statement(f, s)
    }

    /// The type a type reference written at `node` names, where it names one.
    pub fn type_of_type_reference(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        let AstKind::TSTypeReference(r) = self.sem(f).nodes().kind(node) else { return None };
        let t = self.type_from_type_reference(f, r);
        (t != self.error).then_some(t)
    }

    pub fn type_at_node(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        self.check_source_file(f);
        let d = Decl { file: f, node };
        // A `this` parameter's name is its annotation's type.
        if let AstKind::TSThisParameter(p) = self.sem(f).nodes().kind(node) {
            return Some(match &p.type_annotation {
                Some(a) => self.get_type_from_type_node(f, &a.type_annotation),
                None => self.any,
            });
        }
        // A name a `typeof` reads, and its parts, are typed as the query
        // checks them.
        if matches!(self.sem(f).nodes().kind(node), AstKind::TSQualifiedName(_) | AstKind::ThisExpression(_)) {
            let nodes = self.sem(f).nodes();
            let mut at = node;
            while let AstKind::TSQualifiedName(_) = nodes.parent_kind(at) {
                at = nodes.parent_id(at);
            }
            if let AstKind::TSTypeQuery(q) = nodes.parent_kind(at) {
                if let Some(t) = self.node_types.get(&d) {
                    return Some(*t);
                }
                self.type_from_type_query(f, q);
                return self.node_types.get(&d).copied();
            }
        }
        let parent = self.sem(f).nodes().parent_id(node);
        // The type writer asks a class's `extends` expression for the base
        // type the class takes from it, and the expression's own type only
        // where that is `any`.
        if let AstKind::Class(c) = self.sem(f).nodes().kind(parent)
            && c.heritage.as_ref().is_some_and(|h| h.expression.node_id() == node)
            && let Some(t) = self.base_type_of_class_node(f, parent)
            && !self.flags(t).intersects(TypeFlags::ANY)
        {
            return Some(t);
        }
        // A name in `import x = A.B.C`: the whole is what the alias names, a
        // qualifier the namespace it names.
        if let Some(t) = self.type_of_import_equals_name(f, node) {
            return Some(t);
        }
        // `getRegularTypeOfExpression`: the right side of a property access
        // is the access.
        let at = match self.sem(f).nodes().kind(parent) {
            AstKind::StaticMemberExpression(m) if m.property.node_id() == node => Decl { file: f, node: parent },
            AstKind::PrivateFieldExpression(m) if m.field.node_id() == node => Decl { file: f, node: parent },
            _ => d,
        };
        if let Some(e) = self.expressions.get(&at).copied() {
            let t = self.get_type_of_expression(f, e);
            return Some(self.get_regular_type_of_literal_type(t));
        }
        match self.kind(d) {
            // A tag's template, which no check reads as an expression: its
            // text as a literal, or a string.
            AstKind::TemplateLiteral(t) if matches!(self.sem(f).nodes().kind(parent), AstKind::TaggedTemplateExpression(_)) => {
                if t.expressions.is_empty() {
                    let text = t.quasis.iter().map(|q| q.value.cooked.as_ref().map_or_else(|| q.value.raw.to_string(), ToString::to_string)).collect::<String>();
                    return Some(self.get_literal_type(crate::types::Literal::Str(text)));
                }
                return Some(self.string);
            }
            // A pattern being assigned to, and an element's default, which
            // tsc reads as a literal and an assignment.
            AstKind::ObjectAssignmentTarget(_) | AstKind::ArrayAssignmentTarget(_) | AstKind::AssignmentTargetWithDefault(_) => {
                return self.node_types.get(&d).copied();
            }
            // An index signature's parameter, whose type is its annotation.
            AstKind::TSIndexSignatureName(n) => return Some(self.get_type_from_type_node(f, &n.type_annotation.type_annotation)),
            // `checkSpreadExpression`: an array's or an argument list's
            // spread is the element type of what it spreads.
            AstKind::SpreadElement(sp) if !matches!(self.sem(f).nodes().kind(parent), AstKind::ObjectExpression(_)) => {
                let t = self.get_type_of_expression(f, &sp.argument);
                return Some(self.check_iterated_type_or_element_type(crate::iteration::usage::SPREAD, t));
            }
            AstKind::ArrayPattern(_) | AstKind::ObjectPattern(_)
                if matches!(self.sem(f).nodes().kind(parent), AstKind::FormalParameter(_)) =>
            {
                return Some(self.declared_type_of_binding(f, node));
            }
            AstKind::BindingIdentifier(id) => {
                let s = self.binding_symbol(f, id)?;
                // `isTypeDeclarationName`: a class declaration's, an
                // interface's, an alias's or an enum's name is the type it
                // declares.
                let type_declaration = match self.sem(f).nodes().kind(parent) {
                    AstKind::Class(c) => c.r#type == oxc_ast::ast::ClassType::ClassDeclaration,
                    AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_) | AstKind::TSEnumDeclaration(_) | AstKind::TSTypeParameter(_) => true,
                    _ => false,
                };
                if type_declaration {
                    return Some(self.get_declared_type_of_symbol(s));
                }
                // Two `import x = ...` of one name are two aliases in tsc,
                // each typed by what it names (`getTypeOfAlias`).
                let duplicate_aliases = {
                    let decls = &self.symbols.get(s).declarations;
                    decls.len() > 1 && decls.iter().all(|d| matches!(self.kind(*d), AstKind::TSImportEqualsDeclaration(_)))
                };
                if duplicate_aliases && let AstKind::TSImportEqualsDeclaration(_) = self.sem(f).nodes().kind(parent) {
                    let Some(target) = self.alias_target_of_declaration(Decl { file: f, node: parent }, 0) else { return Some(self.error) };
                    let target = self.resolve_alias(target);
                    return Some(if self.symbols.get(target).flags.intersects(crate::symbol::SymbolFlags::VALUE) {
                        self.get_type_of_symbol(target)
                    } else {
                        self.error
                    });
                }
                return Some(self.get_type_of_symbol(s));
            }
            AstKind::IdentifierReference(id) => {
                // A name in a type, outside `typeof`, is no expression: the
                // whole name is the type it names and a qualifier is nothing
                // `getTypeOfNode` answers.
                let nodes = self.sem(f).nodes();
                let mut top = node;
                while let AstKind::TSQualifiedName(_) = nodes.parent_kind(top) {
                    top = nodes.parent_id(top);
                }
                match nodes.parent_kind(top) {
                    AstKind::TSTypeQuery(_) => {}
                    AstKind::TSTypeReference(_) | AstKind::TSInterfaceHeritage(_) | AstKind::TSClassImplements(_) | AstKind::TSImportType(_) => {
                        if top != node {
                            return Some(self.error);
                        }
                        let s = self.resolve_reference_with_meaning(f, id, crate::symbol::SymbolFlags::TYPE)?;
                        return Some(self.get_declared_type_of_symbol(s));
                    }
                    _ if top != node => return Some(self.error),
                    _ => {}
                }
                if let Some(t) = self.node_types.get(&d) {
                    return Some(*t);
                }
                let s = self.resolve_reference(f, id)?;
                let s = self.resolve_alias(s);
                return Some(self.get_type_of_symbol(s));
            }
            AstKind::IdentifierName(_) | AstKind::PrivateIdentifier(_) | AstKind::StringLiteral(_) | AstKind::NumericLiteral(_) => {
                if let Some(t) = self.node_types.get(&d) {
                    return Some(*t);
                }
                // A binding element's property name, `x` in `{ x: y } = o`,
                // is no expression and no declaration's name.
                if let AstKind::BindingProperty(b) = self.sem(f).nodes().kind(parent)
                    && !b.shorthand
                {
                    // A computed one, `["x"]`, is an expression.
                    if b.computed
                        && let Some(e) = b.key.as_expression()
                    {
                        let t = self.check_expression_cached(f, e);
                        return Some(self.get_regular_type_of_literal_type(t));
                    }
                    return Some(self.error);
                }
                // The middle of a qualified name in a type, `Y` in `X.Y.Z`,
                // is a qualifier too.
                if let AstKind::TSQualifiedName(_) = self.sem(f).nodes().kind(parent)
                    && matches!(self.sem(f).nodes().parent_kind(parent), AstKind::TSQualifiedName(_))
                {
                    return Some(self.error);
                }
                // A member's name is its symbol's type.
                let nodes = self.sem(f).nodes();
                let parent = nodes.parent_id(node);
                if let Some(s) = self.symbols.declared.get(&Decl { file: f, node: parent }).copied() {
                    return Some(self.get_type_of_symbol(s));
                }
            }
            _ => {}
        }
        self.node_types.get(&d).copied()
    }

    /// `getTypeOfNode` for a class's `ExpressionWithTypeArguments`: its
    /// first base type with the class's `this`.
    fn base_type_of_class_node(&mut self, f: FileId, class: NodeId) -> Option<TypeId> {
        let sym = self.symbols.declared.get(&Decl { file: f, node: class }).copied()?;
        let class_type = self.get_declared_type_of_symbol(sym);
        let base = self.get_base_types(class_type).first().copied()?;
        let this = match &self.ty(class_type).data {
            TypeData::Object(ObjectKind::Interface { this_type, .. }) => *this_type,
            _ => None,
        };
        Some(self.get_type_with_this_argument(base, this))
    }

    fn type_of_import_equals_name(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        let nodes = self.sem(f).nodes();
        if !matches!(nodes.kind(node), AstKind::IdentifierReference(_) | AstKind::IdentifierName(_)) {
            return None;
        }
        let mut top = node;
        while let AstKind::TSQualifiedName(q) = nodes.parent_kind(top) {
            let qid = nodes.parent_id(top);
            // A qualified name's left is a qualifier; its right climbs.
            if type_name_node_id(&q.left) == top {
                break;
            }
            top = qid;
        }
        let mut decl = top;
        while let AstKind::TSQualifiedName(_) = nodes.parent_kind(decl) {
            decl = nodes.parent_id(decl);
        }
        let AstKind::TSImportEqualsDeclaration(_) = nodes.parent_kind(decl) else { return None };
        let s = if top == decl {
            let import = nodes.parent_id(decl);
            let target = self.alias_target_of_declaration(Decl { file: f, node: import }, 0);
            let Some(target) = target else { return Some(self.error) };
            self.resolve_alias(target)
        } else {
            self.entity_symbol_at(f, node, 0)?
        };
        // `isInRightSideOfImportOrExportAssignment`: the type it declares,
        // or its value's where it declares none.
        let declared = self.get_declared_type_of_symbol(s);
        Some(if self.is_error_type(declared) { self.get_type_of_symbol(s) } else { declared })
    }

    /// The symbol a part of an entity name stands for, by its left.
    fn entity_symbol_at(&mut self, f: FileId, node: NodeId, depth: u32) -> Option<crate::symbol::SymbolId> {
        if depth > 32 {
            return None;
        }
        let nodes = self.sem(f).nodes();
        match nodes.kind(node) {
            AstKind::IdentifierReference(id) => {
                let s = self.resolve_reference(f, id)?;
                Some(self.resolve_alias(s))
            }
            AstKind::IdentifierName(n) => {
                let AstKind::TSQualifiedName(q) = nodes.parent_kind(node) else { return None };
                let left = self.entity_symbol_at(f, type_name_node_id(&q.left), depth + 1)?;
                let s = self.symbols.get(left).exports.as_ref()?.get(n.name.as_str()).copied()?;
                Some(self.resolve_alias(s))
            }
            AstKind::TSQualifiedName(q) => {
                let left = self.entity_symbol_at(f, type_name_node_id(&q.left), depth + 1)?;
                let s = self.symbols.get(left).exports.as_ref()?.get(q.right.name.as_str()).copied()?;
                Some(self.resolve_alias(s))
            }
            _ => None,
        }
    }
}

fn type_name_node_id(name: &oxc_ast::ast::TSTypeName<'_>) -> NodeId {
    match name {
        oxc_ast::ast::TSTypeName::IdentifierReference(id) => id.node_id(),
        oxc_ast::ast::TSTypeName::QualifiedName(q) => q.node_id(),
        oxc_ast::ast::TSTypeName::ThisExpression(t) => t.node_id(),
    }
}
