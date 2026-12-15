//! Types read off syntax: `getTypeFromTypeNode`, the declared types of
//! classes, interfaces, type aliases and type parameters, and references to
//! generic ones (`createTypeReference`, `getTypeAliasInstantiation`).

use std::rc::Rc;
use oxc_ast::AstKind;
use oxc_ast::ast::*;

use crate::checker::{Checker, Resolving};
use crate::mapper::{Mapper, MapperId};
use crate::symbol::{Decl, FileId, SymbolFlags, SymbolId};
use crate::types::*;

impl<'a> Checker<'a> {
    pub fn sem(&self, f: FileId) -> crate::nodes::FileSemantic<'a> {
        self.files[f as usize].sem()
    }

    pub fn kind(&self, d: Decl) -> AstKind<'a> {
        self.sem(d.file).nodes().kind(d.node)
    }

    pub(crate) fn decl(f: FileId, node: oxc_syntax::node::NodeId) -> Decl {
        Decl { file: f, node }
    }

    /// The checker's symbol for one of oxc's.
    pub fn local(&self, f: FileId, s: oxc_syntax::symbol::SymbolId) -> SymbolId {
        self.symbols.locals[f as usize][s.index()]
    }

    /// What a name read in a file names: the binding oxc resolved it to, or
    /// the global of that name (`resolveName` past the last scope).
    pub fn resolve_reference(&self, f: FileId, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let scoping = self.sem(f).scoping();
        if let Some(s) = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()) {
            return Some(self.local(f, s));
        }
        // A namespace body sees what the namespace's other declarations
        // export, which oxc's scopes, one per declaration, do not hold.
        let nodes = self.sem(f).nodes();
        for a in nodes.ancestor_ids(id.node_id()) {
            if let AstKind::TSNamespaceDeclaration(_) = nodes.kind(a)
                && let Some(ns) = self.symbols.declared.get(&Decl { file: f, node: a })
                && let Some(s) = self.symbols.get(*ns).exports.as_ref().and_then(|e| e.get(id.name.as_str()))
                && self.symbols.get(*s).flags.intersects(SymbolFlags::MODULE_MEMBER)
            {
                return Some(*s);
            }
        }
        self.symbols.globals.get(id.name.as_str()).copied()
    }

    /// Resolve `id` in `f` with a required `meaning`, returning the
    /// alias-resolved symbol.
    ///
    /// When the innermost binding lacks `meaning` (e.g. `import * as Iterable`
    /// shadowing global `interface Iterable<T>`), walks outer scopes, enclosing
    /// merged `TSNamespaceDeclaration` exports, and globals before falling back
    /// to the first resolved symbol.
    pub(crate) fn resolve_reference_with_meaning(
        &mut self,
        f: FileId,
        id: &IdentifierReference<'a>,
        meaning: SymbolFlags,
    ) -> Option<SymbolId> {
        let mut fallback: Option<SymbolId> = None;
        let mut ref_scope = None;
        let first_local = {
            let scoping = self.sem(f).scoping();
            id.reference_id.get().and_then(|r| {
                let reference = scoping.get_reference(r);
                ref_scope = Some(reference.scope_id());
                reference.symbol_id().map(|s| self.local(f, s))
            })
        };
        if let Some(s) = first_local {
            let resolved = self.resolve_alias(s);
            if self.symbols.get(resolved).flags.intersects(meaning) {
                return Some(resolved);
            }
            fallback = Some(resolved);
        }
        if let Some(start_scope) = ref_scope {
            let name = id.name.as_str();
            let mut candidates = Vec::new();
            {
                let scoping = self.sem(f).scoping();
                for scope in scoping.scope_ancestors(start_scope) {
                    if let Some(s) = scoping.get_binding(scope, name.into()) {
                        let local = self.local(f, s);
                        if first_local != Some(local) {
                            candidates.push(local);
                        }
                    }
                }
            }
            for s in candidates {
                let resolved = self.resolve_alias(s);
                if self.symbols.get(resolved).flags.intersects(meaning) {
                    return Some(resolved);
                }
                if fallback.is_none() {
                    fallback = Some(resolved);
                }
            }
        }
        let mut ns_candidates = Vec::new();
        {
            let nodes = self.sem(f).nodes();
            for a in nodes.ancestor_ids(id.node_id()) {
                if let AstKind::TSNamespaceDeclaration(_) = nodes.kind(a)
                    && let Some(ns) = self.symbols.declared.get(&Decl { file: f, node: a })
                    && let Some(s) = self.symbols.get(*ns).exports.as_ref().and_then(|e| e.get(id.name.as_str()))
                    && self.symbols.get(*s).flags.intersects(SymbolFlags::MODULE_MEMBER)
                {
                    ns_candidates.push(*s);
                }
            }
        }
        for s in ns_candidates {
            let resolved = self.resolve_alias(s);
            if self.symbols.get(resolved).flags.intersects(meaning) {
                return Some(resolved);
            }
            if fallback.is_none() {
                fallback = Some(resolved);
            }
        }
        if let Some(&g) = self.symbols.globals.get(id.name.as_str()) {
            let resolved = self.resolve_alias(g);
            if self.symbols.get(resolved).flags.intersects(meaning) {
                return Some(resolved);
            }
            if fallback.is_none() {
                fallback = Some(resolved);
            }
        }
        fallback
    }

    /// The symbol a binding identifier declares.
    pub fn binding_symbol(&self, f: FileId, id: &BindingIdentifier<'a>) -> Option<SymbolId> {
        id.symbol_id.get().map(|s| self.local(f, s))
    }

    /// An import's target, followed to the declaration it names
    /// (`resolveAlias`), or the symbol itself where it is not one.
    pub fn resolve_alias(&mut self, s: SymbolId) -> SymbolId {
        if !self.symbols.get(s).flags.intersects(SymbolFlags::ALIAS) {
            return s;
        }
        if let Some(t) = self.links.get(&s).and_then(|l| l.target) {
            return t;
        }
        let target = self.alias_target(s).unwrap_or(s);
        self.links(s).target = Some(target);
        target
    }

    pub(crate) fn alias_target(&self, s: SymbolId) -> Option<SymbolId> {
        self.alias_target_at_depth(s, 0)
    }

    /// `alias_target` counting the aliases followed, so a cycle of them
    /// resolves to nothing rather than without end.
    fn alias_target_at_depth(&self, s: SymbolId, depth: u32) -> Option<SymbolId> {
        if depth > 32 {
            return None;
        }
        // `getDeclarationOfAliasSymbol`: an alias merged with a variable
        // is resolved by its import. Two imports of one name are one
        // symbol here and two in tsc, whose scope keeps the first.
        let decls = &self.symbols.get(s).declarations;
        let d = decls
            .iter()
            .find(|d| {
                matches!(
                    self.kind(**d),
                    AstKind::ImportSpecifier(_) | AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) | AstKind::TSImportEqualsDeclaration(_)
                )
            })
            .or(decls.first())
            .copied()?;
        self.alias_target_of_declaration(d, depth)
    }

    /// What one alias declaration names. Two `import x = ...` of one name
    /// are one symbol here and two in tsc, so each is asked by its own.
    pub(crate) fn alias_target_of_declaration(&self, d: Decl, depth: u32) -> Option<SymbolId> {
        let sem = self.sem(d.file);
        let nodes = sem.nodes();
        // The specifier's import declaration names the module.
        let mut at = d.node;
        let (spec, imported) = loop {
            match nodes.kind(at) {
                AstKind::ImportSpecifier(sp) => {
                    let decl = nodes.parent_id(at);
                    break (decl, Some(sp.imported.name().to_string()));
                }
                AstKind::ImportDefaultSpecifier(_) => break (nodes.parent_id(at), Some("default".to_string())),
                AstKind::ImportNamespaceSpecifier(_) => break (nodes.parent_id(at), None),
                // `export { a as b } from "m"` and `export * as ns from "m"`.
                // Without a `from` it names what `a` is where it is written,
                // which in a declaration file is often a global the module's
                // `global` block declares: `@types/node`'s `node:buffer`
                // exports its `Buffer` that way.
                AstKind::ExportSpecifier(sp) => {
                    let decl = nodes.parent_id(at);
                    if let AstKind::ExportNamedDeclaration(_) = nodes.kind(decl)
                        && let oxc_ast::ast::ModuleExportName::IdentifierReference(id) = &sp.local
                    {
                        let s = self.resolve_reference(d.file, id)?;
                        if self.symbols.get(s).flags.intersects(SymbolFlags::ALIAS) {
                            return self.alias_target_at_depth(s, depth + 1).or(Some(s));
                        }
                        return Some(s);
                    }
                    break (decl, Some(sp.local.name().to_string()));
                }
                AstKind::ExportAllDeclaration(_) => break (at, None),
                // `export = x` names an entity the module stands for.
                AstKind::TSExportAssignment(e) => {
                    return match &e.expression {
                        Expression::Identifier(id) => self.resolve_entity_without_caching(
                            d.file,
                            id,
                            &[],
                            SymbolFlags::VALUE | SymbolFlags::TYPE | SymbolFlags::NAMESPACE,
                            depth + 1,
                        ),
                        _ => None,
                    };
                }
                // `import x = A.B` names an entity; `import x = require("m")`
                // a module.
                AstKind::TSImportEqualsDeclaration(e) => {
                    return match &e.module_reference {
                        // A lone name must be a namespace
                        // (`getSymbolOfPartOfRightHandSideOfImportEquals`).
                        TSModuleReference::IdentifierReference(id) => self
                            .resolve_entity_without_caching(d.file, id, &[], SymbolFlags::NAMESPACE, depth + 1)
                            .filter(|t| self.symbols.get(*t).flags.intersects(SymbolFlags::NAMESPACE)),
                        TSModuleReference::QualifiedName(q) => {
                            let mut names = Vec::new();
                            let mut left = &q.left;
                            names.push(q.right.name.as_str());
                            loop {
                                match left {
                                    TSTypeName::QualifiedName(inner) => {
                                        names.push(inner.right.name.as_str());
                                        left = &inner.left;
                                    }
                                    TSTypeName::IdentifierReference(id) => {
                                        names.reverse();
                                        break self.resolve_entity_without_caching(
                                            d.file,
                                            id,
                                            &names,
                                            SymbolFlags::NAMESPACE,
                                            depth + 1,
                                        );
                                    }
                                    TSTypeName::ThisExpression(_) => break None,
                                }
                            }
                        }
                        TSModuleReference::ExternalModuleReference(r) => self.module_symbol(d.file, r.expression.value.as_str()),
                    };
                }
                AstKind::Program(_) => return None,
                _ => at = nodes.parent_id(at),
            }
        };
        let source = match nodes.kind(spec) {
            AstKind::ImportDeclaration(import) => import.source.value.as_str(),
            AstKind::ExportFromDeclaration(export) => export.source.value.as_str(),
            AstKind::ExportAllDeclaration(export) => export.source.value.as_str(),
            _ => return None,
        };
        let module = self.module_symbol(d.file, source)?;
        let found = match imported {
            None => return Some(module),
            Some(name) => match self.symbols.get(module).exports.as_ref().and_then(|e| e.get(&name)).copied() {
                Some(found) => found,
                None if name == "default"
                    && self.module_file(d.file, source).is_some_and(|f| self.synthetic_default.contains(&f)) =>
                {
                    return Some(module);
                }
                None => return None,
            },
        };
        // `resolveAlias` follows a re-export to what it re-exports.
        if self.symbols.get(found).flags.intersects(SymbolFlags::ALIAS) && found != d_symbol(self, d) {
            return self.alias_target_at_depth(found, depth + 1).or(Some(found));
        }
        Some(found)
    }

    /// The symbol an import type names: the module, or the export its
    /// qualifier reaches through it.
    pub(crate) fn import_type_symbol(&mut self, f: FileId, i: &'a TSImportType<'a>) -> Option<SymbolId> {
        let module = self.module_symbol(f, i.source.value.as_str())?;
        fn names<'b>(q: &'b TSImportTypeQualifier<'b>, out: &mut Vec<&'b str>) {
            match q {
                TSImportTypeQualifier::Identifier(id) => out.push(id.name.as_str()),
                TSImportTypeQualifier::QualifiedName(n) => {
                    names(&n.left, out);
                    out.push(n.right.name.as_str());
                }
            }
        }
        let mut path = Vec::new();
        if let Some(q) = &i.qualifier {
            names(q, &mut path);
        }
        let mut s = module;
        for name in path {
            let next = self.symbols.get(s).exports.as_ref()?.get(name).copied()?;
            s = self.resolve_alias(next);
        }
        Some(s)
    }

    /// `resolveExternalModuleName`: the module a specifier names from a
    /// file, a file the host resolved or a `declare module` of that name.
    pub(crate) fn module_symbol(&self, from: FileId, spec: &str) -> Option<SymbolId> {
        let module = match self.module_file(from, spec).and_then(|file| self.symbols.file_symbols.get(file as usize).copied().flatten()) {
            Some(m) => m,
            None => *self.symbols.ambient_modules.get(spec)?,
        };
        // `resolveExternalModuleSymbol`: a module with `export =` is what it
        // exports.
        if let Some(target) = self.symbols.get(module).exports.as_ref().and_then(|e| e.get(crate::symbol::internal::EXPORT_EQUALS)).copied() {
            return self.alias_target_at_depth(target, 1).or(Some(module));
        }
        Some(module)
    }

    /// The module resolution the host made, and the exports `export *`
    /// brings in under it (`getExportsOfModule`'s export stars), each name
    /// a module exports itself winning over one a star brings.
    pub fn set_module_resolutions(&mut self, resolutions: rustc_hash::FxHashMap<(FileId, String), FileId>) {
        self.module_resolutions = resolutions;
        self.merge_export_stars();
        self.merge_module_augmentations();
    }

    /// `mergeModuleAugmentation`: an interface a `declare module "x"` block
    /// declares merges into the one module `x` exports under that name,
    /// followed through a re-export to its declaration, and is a new export
    /// of the module where it exports none.
    fn merge_module_augmentations(&mut self) {
        for (file, spec, declared) in self.symbols.augmentations.clone() {
            let Some(module) = self.module_symbol(file, &spec) else { continue };
            for source in declared {
                let name = self.symbols.get(source).name.clone();
                let existing = self.symbols.get(module).exports.as_ref().and_then(|e| e.get(&name)).copied();
                match existing {
                    Some(target) => {
                        let target = self.resolve_alias(target);
                        if target != source {
                            self.symbols.merge_symbol(target, source);
                        }
                    }
                    None => {
                        self.symbols.get_mut(module).exports.get_or_insert_default().insert(name, source);
                    }
                }
            }
        }
    }

    pub(crate) fn merge_export_stars(&mut self) {
        let stars = self.symbols.export_stars.clone();
        for _ in 0..64 {
            let mut changed = false;
            for (module, file, spec) in &stars {
                let Some(target) = self.module_symbol(*file, spec) else { continue };
                let entries: Vec<(String, SymbolId)> = match &self.symbols.get(target).exports {
                    Some(e) => e.iter().filter(|(n, _)| n.as_str() != crate::symbol::internal::DEFAULT).map(|(n, s)| (n.clone(), *s)).collect(),
                    None => continue,
                };
                let exports = self.symbols.get_mut(*module).exports.get_or_insert_default();
                for (n, s) in entries {
                    if let std::collections::hash_map::Entry::Vacant(e) = exports.entry(n) {
                        e.insert(s);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// An entity name's symbol, `A` then each export along `.B.C`, through
    /// aliases on the way without caching them, since this runs where only
    /// a shared borrow is held.
    fn resolve_entity_without_caching(
        &self,
        f: FileId,
        id: &IdentifierReference<'a>,
        rest: &[&str],
        meaning: SymbolFlags,
        depth: u32,
    ) -> Option<SymbolId> {
        if depth > 32 {
            return None;
        }
        let follow = |s: SymbolId| -> Option<SymbolId> {
            if self.symbols.get(s).flags.intersects(SymbolFlags::ALIAS) {
                self.links.get(&s).and_then(|l| l.target).or_else(|| self.alias_target_at_depth(s, depth + 1))
            } else {
                Some(s)
            }
        };
        let mut fallback: Option<SymbolId> = None;
        let mut found: Option<SymbolId> = None;
        let scoping = self.sem(f).scoping();
        let ref_scope = id.reference_id.get().map(|r| scoping.get_reference(r).scope_id());
        let first_local = id.reference_id.get().and_then(|r| scoping.get_reference(r).symbol_id()).map(|s| self.local(f, s));
        if let Some(s) = first_local
            && let Some(resolved) = follow(s)
        {
            if self.symbols.get(resolved).flags.intersects(meaning) {
                found = Some(resolved);
            } else {
                fallback = Some(resolved);
            }
        }
        if found.is_none()
            && let Some(start_scope) = ref_scope
        {
            let name = id.name.as_str();
            for scope in scoping.scope_ancestors(start_scope) {
                if let Some(s) = scoping.get_binding(scope, name.into()) {
                    let local = self.local(f, s);
                    if first_local == Some(local) {
                        continue;
                    }
                    if let Some(resolved) = follow(local) {
                        if self.symbols.get(resolved).flags.intersects(meaning) {
                            found = Some(resolved);
                            break;
                        }
                        if fallback.is_none() {
                            fallback = Some(resolved);
                        }
                    }
                }
            }
        }
        if found.is_none() {
            let nodes = self.sem(f).nodes();
            for a in nodes.ancestor_ids(id.node_id()) {
                if let AstKind::TSNamespaceDeclaration(_) = nodes.kind(a)
                    && let Some(ns) = self.symbols.declared.get(&Decl { file: f, node: a })
                    && let Some(s) = self.symbols.get(*ns).exports.as_ref().and_then(|e| e.get(id.name.as_str()))
                    && self.symbols.get(*s).flags.intersects(SymbolFlags::MODULE_MEMBER)
                    && let Some(resolved) = follow(*s)
                {
                    if self.symbols.get(resolved).flags.intersects(meaning) {
                        found = Some(resolved);
                        break;
                    }
                    if fallback.is_none() {
                        fallback = Some(resolved);
                    }
                }
            }
        }
        if found.is_none()
            && let Some(&g) = self.symbols.globals.get(id.name.as_str())
            && let Some(resolved) = follow(g)
        {
            if self.symbols.get(resolved).flags.intersects(meaning) {
                found = Some(resolved);
            } else if fallback.is_none() {
                fallback = Some(resolved);
            }
        }
        let mut s = found.or(fallback)?;
        for name in rest {
            s = self.symbols.get(s).exports.as_ref()?.get(*name).copied()?;
            s = follow(s)?;
        }
        Some(s)
    }

    /// The file a specifier names among the program's files: the one the
    /// host resolved it to, else a relative path among them.
    fn module_file(&self, from: FileId, spec: &str) -> Option<FileId> {
        if let Some(f) = self.module_resolutions.get(&(from, spec.to_string())) {
            return Some(*f);
        }
        // A package among the bundled declarations, `undici-types`.
        if !spec.starts_with('.') && !spec.starts_with('/') {
            let index = format!("{}/{spec}/index.d.ts", crate::libs::TYPES_ROOT);
            return self.file_by_name.get(&index).copied();
        }
        let base = std::path::Path::new(&self.files[from as usize].name).parent()?.to_path_buf();
        let wanted = base.join(spec);
        let wanted = normalize(&wanted);
        let candidates = [wanted.clone(), format!("{wanted}.ts"), format!("{wanted}.d.ts"), format!("{wanted}/index.ts")];
        candidates.iter().filter_map(|c| self.file_by_path.get(c).copied()).min()
    }

    /// A type name's symbol, in the type meaning: `T`, `NS.T`.
    pub fn resolve_type_name(&mut self, f: FileId, name: &TSTypeName<'a>) -> Option<SymbolId> {
        self.resolve_type_name_with_meaning(f, name, SymbolFlags::TYPE)
    }

    fn resolve_type_name_with_meaning(
        &mut self,
        f: FileId,
        name: &TSTypeName<'a>,
        meaning: SymbolFlags,
    ) -> Option<SymbolId> {
        match name {
            TSTypeName::IdentifierReference(id) => self.resolve_reference_with_meaning(f, id, meaning),
            TSTypeName::QualifiedName(q) => {
                let left = self.resolve_type_name_with_meaning(f, &q.left, SymbolFlags::NAMESPACE)?;
                let s = self.symbols.get(left).exports.as_ref()?.get(q.right.name.as_str()).copied()?;
                // `resolveEntityName`'s last step: a module's export may be
                // an alias of its own import, `import { C } ...; export { C }`.
                Some(self.resolve_alias(s))
            }
            TSTypeName::ThisExpression(_) => None,
        }
    }

    // ------------------------------------------------------- type syntax

    /// The type a type node denotes with each type parameter named in
    /// `bound` replaced by the type beside it: a host that instantiates by
    /// name reads a written type at its own bindings, so a conditional over
    /// one is decided there rather than left deferred.
    pub fn type_of_type_node_under(
        &mut self,
        f: FileId,
        node: &'a TSType<'a>,
        bound: Vec<(String, TypeId)>,
    ) -> TypeId {
        let t = self.get_type_from_type_node(f, node);
        if bound.is_empty() {
            return t;
        }
        let m = self.mapper(crate::mapper::Mapper::Names(bound));
        self.instantiate_type(t, Some(m))
    }

    pub fn get_type_from_type_node(&mut self, f: FileId, node: &'a TSType<'a>) -> TypeId {
        use oxc_span::GetSpan;
        let key = Self::decl(f, ts_type_node_id(node));
        if let Some(t) = self.node_types.get(&key) {
            return *t;
        }
        let t = self.type_from_type_node_worker(f, node);
        if !matches!(node, TSType::TSTypeReference(_)) || !self.node_types.contains_key(&key) {
            self.node_types.insert(key, t);
        }
        let _ = node.span();
        t
    }

    fn type_from_type_node_worker(&mut self, f: FileId, node: &'a TSType<'a>) -> TypeId {
        match node {
            TSType::TSAnyKeyword(_) => self.any,
            TSType::TSUnknownKeyword(_) => self.unknown,
            TSType::TSStringKeyword(_) => self.string,
            TSType::TSNumberKeyword(_) => self.number,
            TSType::TSBigIntKeyword(_) => self.bigint,
            TSType::TSBooleanKeyword(_) => self.boolean,
            TSType::TSSymbolKeyword(_) => self.es_symbol,
            TSType::TSVoidKeyword(_) => self.void,
            TSType::TSUndefinedKeyword(_) => self.undefined,
            TSType::TSNullKeyword(_) => self.null,
            TSType::TSNeverKeyword(_) => self.never,
            TSType::TSObjectKeyword(_) => self.non_primitive,
            TSType::TSIntrinsicKeyword(_) => self.any,
            TSType::TSParenthesizedType(p) => self.get_type_from_type_node(f, &p.type_annotation),
            TSType::TSLiteralType(l) => self.type_from_literal_type(&l.literal),
            TSType::TSUnionType(u) => {
                let types: Vec<TypeId> = u.types.iter().map(|t| self.get_type_from_type_node(f, t)).collect();
                self.get_union_type(&types)
            }
            TSType::TSIntersectionType(i) => {
                let types: Vec<TypeId> = i.types.iter().map(|t| self.get_type_from_type_node(f, t)).collect();
                self.get_intersection_type(&types, None)
            }
            TSType::TSArrayType(_) | TSType::TSTupleType(_) => self.type_from_array_or_tuple_type_node(f, node),
            TSType::TSTypeOperatorType(op) => match op.operator {
                // The array or tuple under it reads the operator off its
                // parent (`isReadonlyTypeOperator`).
                TSTypeOperatorOperator::Readonly => self.get_type_from_type_node(f, &op.type_annotation),
                TSTypeOperatorOperator::Keyof => {
                    let t = self.get_type_from_type_node(f, &op.type_annotation);
                    self.get_index_type(t)
                }
                TSTypeOperatorOperator::Unique => {
                    if !matches!(op.type_annotation, TSType::TSSymbolKeyword(_)) {
                        return self.error;
                    }
                    let nodes = self.sem(f).nodes();
                    let mut parent = nodes.parent_id(op.node_id());
                    while matches!(nodes.kind(parent), AstKind::TSParenthesizedType(_) | AstKind::TSTypeAnnotation(_)) {
                        parent = nodes.parent_id(parent);
                    }
                    self.es_symbol_like_type_for_node(f, parent)
                }
            },
            TSType::TSTypeReference(r) => self.type_from_type_reference(f, r),
            TSType::TSTypeLiteral(l) => {
                let sym = self.symbols.declared.get(&Self::decl(f, l.node_id())).copied();
                self.create_anonymous_type(sym, None)
            }
            TSType::TSFunctionType(ft) => {
                let sig = self.signature_from_parts(
                    f,
                    Some(Self::decl(f, ft.node_id())),
                    ft.type_parameters.as_deref(),
                    &ft.params,
                    Some(&ft.return_type.type_annotation),
                    false,
                );
                self.anonymous_for(Self::decl(f, ft.node_id()), vec![sig], Vec::new())
            }
            TSType::TSConstructorType(ct) => {
                let sig = self.signature_from_parts(
                    f,
                    Some(Self::decl(f, ct.node_id())),
                    ct.type_parameters.as_deref(),
                    &ct.params,
                    Some(&ct.return_type.type_annotation),
                    true,
                );
                self.anonymous_for(Self::decl(f, ct.node_id()), Vec::new(), vec![sig])
            }
            TSType::TSIndexedAccessType(i) => {
                let object = self.get_type_from_type_node(f, &i.object_type);
                let index = self.get_type_from_type_node(f, &i.index_type);
                let alias = self.alias_for_type_node(f, i.node_id());
                self.get_indexed_access_type_for_node(object, index, alias)
            }
            TSType::TSConditionalType(c) => self.type_from_conditional_type_node(f, c),
            TSType::TSMappedType(m) => self.type_from_mapped_type_node(f, m),
            TSType::TSTemplateLiteralType(t) => self.type_from_template_type_node(f, t),
            TSType::TSInferType(i) => match self.binding_symbol(f, &i.type_parameter.name) {
                Some(sym) => self.declared_type_of_type_parameter(sym),
                None => self.error,
            },
            TSType::TSTypePredicate(p) => {
                if p.asserts { self.void } else { self.boolean }
            }
            TSType::TSThisType(t) => self.this_type_at(f, t.node_id()),
            TSType::TSTypeQuery(q) => self.type_from_type_query(f, q),
            // `import("m").T`: a type the module exports.
            TSType::TSImportType(i) => {
                if i.qualifier.is_none() {
                    return self.error;
                }
                let Some(sym) = self.import_type_symbol(f, i) else { return self.error };
                let sym = self.resolve_alias(sym);
                let args: Vec<TypeId> = match &i.type_arguments {
                    Some(a) => a.params.iter().map(|x| self.get_type_from_type_node(f, x)).collect(),
                    None => Vec::new(),
                };
                if args.is_empty() { self.get_declared_type_of_symbol(sym) } else { self.type_reference_to_symbol(sym, args) }
            }
            TSType::TSNamedTupleMember(m) => match m.element_type.as_ts_type() {
                Some(t) => self.get_type_from_type_node(f, t),
                None => self.error,
            },
            _ => self.error,
        }
    }

    fn type_from_literal_type(&mut self, lit: &TSLiteral<'a>) -> TypeId {
        match lit {
            TSLiteral::BooleanLiteral(b) => if b.value { self.true_ } else { self.false_ },
            TSLiteral::NumericLiteral(n) => self.get_literal_type(Literal::num(n.value)),
            TSLiteral::StringLiteral(s) => self.get_literal_type(Literal::Str(s.value.to_string())),
            TSLiteral::BigIntLiteral(b) => self.get_literal_type(Literal::BigInt(b.value.to_string())),
            TSLiteral::TemplateLiteral(t) if t.expressions.is_empty() => {
                let text = t.quasis.iter().map(|q| q.value.cooked.as_ref().map_or_else(|| q.value.raw.to_string(), ToString::to_string)).collect::<String>();
                self.get_literal_type(Literal::Str(text))
            }
            TSLiteral::UnaryExpression(u) => match (&u.operator, &u.argument) {
                (oxc_syntax::operator::UnaryOperator::UnaryNegation, Expression::NumericLiteral(n)) => {
                    self.get_literal_type(Literal::num(-n.value))
                }
                (oxc_syntax::operator::UnaryOperator::UnaryNegation, Expression::BigIntLiteral(b)) => {
                    self.get_literal_type(Literal::BigInt(format!("-{}", b.value)))
                }
                _ => self.error,
            },
            TSLiteral::TemplateLiteral(_) => self.string,
        }
    }

    /// `getTypeFromTypeQueryNode`: the widened type of the name checked as
    /// an expression, instantiated where the query has type arguments.
    pub(crate) fn type_from_type_query(&mut self, f: FileId, q: &'a TSTypeQuery<'a>) -> TypeId {
        let t = match &q.expr_name {
            TSTypeQueryExprName::IdentifierReference(id) => self.check_type_query_name(f, id),
            TSTypeQueryExprName::QualifiedName(name) => self.check_qualified_name(f, name),
            TSTypeQueryExprName::ThisExpression(this) => {
                let t = self.check_this_type(f, this.node_id());
                self.record(f, this.node_id(), t);
                t
            }
            // `typeof import("m")` and `typeof import("m").x`.
            TSTypeQueryExprName::TSImportType(i) => match self.import_type_symbol(f, i) {
                Some(sym) => {
                    let sym = self.resolve_alias(sym);
                    self.get_type_of_symbol(sym)
                }
                None => return self.error,
            },
        };
        let t = match &q.type_arguments {
            Some(a) => {
                let args: Vec<TypeId> = a.params.iter().map(|x| self.get_type_from_type_node(f, x)).collect();
                self.instantiate_type_with_type_arguments(t, &args)
            }
            None => t,
        };
        let widened = self.get_widened_type(t);
        self.get_regular_type(widened)
    }

    fn check_type_query_name(&mut self, f: FileId, id: &'a IdentifierReference<'a>) -> TypeId {
        let t = self.check_identifier(f, id, crate::expr::CheckMode::NORMAL);
        self.record(f, id.node_id(), t);
        t
    }

    /// `checkQualifiedName` in a type query: a property access written
    /// with dots in a type.
    fn check_qualified_name(&mut self, f: FileId, name: &'a TSQualifiedName<'a>) -> TypeId {
        let left = match &name.left {
            TSTypeName::IdentifierReference(id) => self.check_type_query_name(f, id),
            TSTypeName::QualifiedName(inner) => self.check_qualified_name(f, inner),
            TSTypeName::ThisExpression(this) => {
                let t = self.check_this_type(f, this.node_id());
                self.record(f, this.node_id(), t);
                t
            }
        };
        let left = self.check_non_null_type(left);
        let t = self.check_property_access(f, left, name.right.name.as_str(), name.node_id(), crate::expr::CheckMode::NORMAL);
        // `getRegularTypeOfExpression`, as the type writer asks for it.
        let regular = self.get_regular_type_of_literal_type(t);
        self.record(f, name.node_id(), regular);
        self.record(f, name.right.node_id(), regular);
        t
    }

    // --------------------------------------------------------- references

    pub(crate) fn type_from_type_reference(&mut self, f: FileId, r: &'a TSTypeReference<'a>) -> TypeId {
        let resolved = self.resolve_type_name(f, &r.type_name);
        let Some(sym) = resolved else {
            let Some(unresolved) = self.unresolved_symbol_for_entity_name(&r.type_name) else { return self.error };
            let args = self.type_arguments_from_node(f, r);
            return self.unresolved_error_type(unresolved, args);
        };
        let count = r.type_arguments.as_ref().map_or(0, |a| a.params.len());
        if !self.is_intrinsic_alias(sym) && !self.type_arguments_fit(sym, count) {
            return self.error;
        }
        let t = if let Some(deferred) = self.deferred_class_or_interface_reference(f, r, sym, count) {
            deferred
        } else if self.symbols.get(sym).flags.intersects(SymbolFlags::TYPE_ALIAS) && !self.links(sym).type_parameters.is_empty() {
            // `getTypeFromTypeAliasReference`: an instantiation that is the
            // whole of another alias is named by it, unless that alias is
            // local and the instantiated one is not.
            let new_alias = self.alias_for_type_node(f, r.node_id()).filter(|a| self.is_local_type_alias(sym) || !self.is_local_type_alias(a.symbol));
            let args = self.type_arguments_from_node(f, r);
            self.type_reference_to_symbol_ex(sym, args, new_alias)
        } else {
            let args = self.type_arguments_from_node(f, r);
            self.type_reference_to_symbol(sym, args)
        };
        self.conditional_flow_type_of_type(t, f, r.node_id())
    }

    /// `getTypeArgumentsFromNode`.
    fn type_arguments_from_node(&mut self, f: FileId, r: &'a TSTypeReference<'a>) -> Vec<TypeId> {
        match &r.type_arguments {
            Some(a) => a.params.iter().map(|t| self.get_type_from_type_node(f, t)).collect(),
            None => Vec::new(),
        }
    }

    /// `getEffectiveTypeArguments`.
    pub(crate) fn effective_type_arguments(&mut self, f: FileId, r: &'a TSTypeReference<'a>, params: &[TypeId]) -> Vec<TypeId> {
        let args = self.type_arguments_from_node(f, r);
        self.fill_missing_type_arguments(params, args)
    }

    /// The deferred half of `getTypeFromClassOrInterfaceReference`: a
    /// reference to a generic class or interface written where its arguments
    /// may name the alias being resolved.
    fn deferred_class_or_interface_reference(&mut self, f: FileId, r: &'a TSTypeReference<'a>, sym: SymbolId, count: usize) -> Option<TypeId> {
        if !self.symbols.get(sym).flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE) {
            return None;
        }
        let node = Self::decl(f, r.node_id());
        if let Some(t) = self.deferred_references.get(&node) {
            return Some(*t);
        }
        let declared = self.get_declared_type_of_symbol(sym);
        let local = match &self.ty(declared).data {
            TypeData::Object(ObjectKind::Interface { local_type_parameters, .. }) => local_type_parameters.len(),
            _ => 0,
        };
        if local == 0 || !self.is_deferred_type_reference_node(f, r.node_id(), count != local) {
            return None;
        }
        Some(self.create_deferred_type_reference(declared, node, None, None))
    }

    /// `getConditionalFlowTypeOfType`: a type read in the true branch of a
    /// conditional type that checks it is known to be the extends type
    /// there, which a substitution type records.
    fn conditional_flow_type_of_type(&mut self, t: TypeId, f: FileId, node: oxc_syntax::node::NodeId) -> TypeId {
        let mut constraints = Vec::new();
        let mut covariant = true;
        let nodes = self.sem(f).nodes();
        let mut child = node;
        loop {
            let parent = nodes.parent_id(child);
            if parent == child {
                break;
            }
            let kind = nodes.kind(parent);
            if kind.is_statement() || matches!(kind, AstKind::Program(_)) {
                break;
            }
            if matches!(kind, AstKind::FormalParameter(_)) {
                covariant = !covariant;
            }
            if let AstKind::TSConditionalType(c) = kind
                && (covariant || self.flags(t).intersects(TypeFlags::TYPE_VARIABLE))
                && ts_type_node_id(&c.true_type) == child
                && let Some(constraint) = self.implied_constraint(t, f, &c.check_type, &c.extends_type)
            {
                constraints.push(constraint);
            }
            child = parent;
        }
        if constraints.is_empty() {
            return t;
        }
        let i = self.get_intersection_type(&constraints, None);
        self.get_substitution_type(t, i)
    }

    /// `getImpliedConstraint`.
    fn implied_constraint(&mut self, t: TypeId, f: FileId, check: &'a TSType<'a>, extends: &'a TSType<'a>) -> Option<TypeId> {
        if let (TSType::TSTupleType(a), TSType::TSTupleType(b)) = (check, extends)
            && a.element_types.len() == 1
            && b.element_types.len() == 1
            && let (Some(x), Some(y)) = (a.element_types[0].as_ts_type(), b.element_types[0].as_ts_type())
        {
            return self.implied_constraint(t, f, x, y);
        }
        let c = self.get_type_from_type_node(f, check);
        let actual_check = self.actual_type_variable(c);
        let actual_t = self.actual_type_variable(t);
        if actual_check == actual_t { Some(self.get_type_from_type_node(f, extends)) } else { None }
    }

    /// `getTypeReferenceType`: a class or interface instantiated with the
    /// arguments, an alias instantiated, or the declared type.
    pub fn type_reference_to_symbol(&mut self, sym: SymbolId, args: Vec<TypeId>) -> TypeId {
        self.type_reference_to_symbol_ex(sym, args, None)
    }

    /// `getUnresolvedSymbolForEntityName`: a type alias standing for a name
    /// that resolves to nothing, one per dotted path, so the error type a
    /// reference to it gets prints as written.
    fn unresolved_symbol_for_entity_name(&mut self, name: &TSTypeName<'a>) -> Option<SymbolId> {
        let (text, parent) = match name {
            TSTypeName::IdentifierReference(id) => (id.name.to_string(), None),
            TSTypeName::QualifiedName(q) => (q.right.name.to_string(), self.unresolved_symbol_for_entity_name(&q.left)),
            TSTypeName::ThisExpression(_) => return None,
        };
        let path = match parent {
            Some(p) => format!("{}.{text}", self.symbol_path(p)),
            None => text.clone(),
        };
        if let Some(s) = self.unresolved_symbols.get(&path) {
            return Some(*s);
        }
        let mut sym = crate::symbol::Symbol::new(SymbolFlags::TYPE_ALIAS, text);
        sym.check_flags = crate::symbol::CheckFlags::UNRESOLVED;
        sym.parent = parent;
        let id = self.symbols.add(sym);
        self.unresolved_symbols.insert(path, id);
        Some(id)
    }

    /// `getSymbolPath`.
    fn symbol_path(&self, s: SymbolId) -> String {
        let sym = self.symbols.get(s);
        match sym.parent {
            Some(p) => format!("{}.{}", self.symbol_path(p), sym.name),
            None => sym.name.clone(),
        }
    }

    /// `getTypeFromTypeAliasReference` for an unresolved name: an error type
    /// aliased to the name and its arguments.
    fn unresolved_error_type(&mut self, sym: SymbolId, args: Vec<TypeId>) -> TypeId {
        let alias = Alias { symbol: sym, args };
        if let Some(t) = self.error_types.get(&alias) {
            return *t;
        }
        let mut ty = Type::new(TypeFlags::ANY, TypeData::Intrinsic { name: "error" });
        ty.alias = Some(alias.clone());
        let t = self.add(ty);
        self.error_types.insert(alias, t);
        t
    }

    /// Whether a reference written with `count` type arguments fits what
    /// it names: between the required and declared type parameters of a
    /// generic class, interface or alias, and none for anything else
    /// (`getTypeFromClassOrInterfaceReference`, `getTypeFromTypeAliasReference`
    /// and `checkNoTypeArguments`, which answer the error type otherwise).
    pub(crate) fn type_arguments_fit(&mut self, sym: SymbolId, count: usize) -> bool {
        let flags = self.symbols.get(sym).flags;
        let params = if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE) {
            let declared = self.get_declared_type_of_symbol(sym);
            match &self.ty(declared).data {
                TypeData::Object(ObjectKind::Interface { local_type_parameters, .. }) => local_type_parameters.clone(),
                _ => Vec::new(),
            }
        } else if flags.intersects(SymbolFlags::TYPE_ALIAS) {
            self.get_declared_type_of_symbol(sym);
            self.links(sym).type_parameters.clone()
        } else {
            return true;
        };
        if params.is_empty() {
            return count == 0;
        }
        count >= self.min_type_argument_count(&params) && count <= params.len()
    }

    /// `isLocalTypeAlias`: declared inside a function.
    fn is_local_type_alias(&self, sym: SymbolId) -> bool {
        self.symbols.get(sym).declarations.iter().any(|d| {
            matches!(self.kind(*d), AstKind::TSTypeAliasDeclaration(_))
                && self.sem(d.file).nodes().ancestor_kinds(d.node).any(|k| matches!(k, AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)))
        })
    }

    fn type_reference_to_symbol_ex(&mut self, sym: SymbolId, args: Vec<TypeId>, new_alias: Option<Alias>) -> TypeId {
        let flags = self.symbols.get(sym).flags;
        if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE) {
            let declared = self.get_declared_type_of_symbol(sym);
            let params = self.interface_type_parameters(declared);
            if params.is_empty() {
                return declared;
            }
            let args = self.fill_missing_type_arguments(&params, args);
            return self.create_type_reference(declared, args);
        }
        if flags.intersects(SymbolFlags::TYPE_ALIAS) {
            if self.is_intrinsic_alias(sym) {
                let name = self.symbols.get(sym).name.clone();
                if let (Some(kind), Some(&arg)) = (crate::template::intrinsic_kind(&name), args.first()) {
                    return if kind == crate::template::IntrinsicKind::NoInfer { self.get_no_infer_type(arg) } else { self.get_string_mapping_type(sym, arg) };
                }
                return self.error;
            }
            let declared = self.get_declared_type_of_symbol(sym);
            let params = self.links(sym).type_parameters.clone();
            if params.is_empty() {
                return declared;
            }
            let args = self.fill_missing_type_arguments(&params, args);
            return self.type_alias_instantiation(declared, &params, args, new_alias);
        }
        if flags.intersects(SymbolFlags::TYPE_PARAMETER | SymbolFlags::ENUM | SymbolFlags::ENUM_MEMBER) {
            let declared = self.get_declared_type_of_symbol(sym);
            return self.get_regular_type(declared);
        }
        self.error
    }

    /// A lib alias declared `= intrinsic`, which the checker implements.
    fn is_intrinsic_alias(&self, sym: SymbolId) -> bool {
        self.symbols
            .get(sym)
            .declarations
            .iter()
            .any(|d| matches!(self.kind(*d), AstKind::TSTypeAliasDeclaration(a) if matches!(a.type_annotation, TSType::TSIntrinsicKeyword(_))))
    }

    /// `getTypeAliasInstantiation`.
    pub(crate) fn get_type_alias_instantiation(&mut self, sym: SymbolId, args: Vec<TypeId>) -> TypeId {
        let declared = self.get_declared_type_of_symbol(sym);
        let params = self.links(sym).type_parameters.clone();
        if params.is_empty() {
            return declared;
        }
        let args = self.fill_missing_type_arguments(&params, args);
        self.type_alias_instantiation(declared, &params, args, None)
    }

    fn type_alias_instantiation(&mut self, declared: TypeId, params: &[TypeId], args: Vec<TypeId>, alias: Option<Alias>) -> TypeId {
        let m = self.mapper(Mapper::Array { sources: params.to_vec(), targets: args });
        self.instantiate_type_with_alias(declared, m, alias)
    }

    /// A copy of a type under an alias, interned where the type is.
    pub(crate) fn with_alias(&mut self, t: TypeId, alias: Alias) -> TypeId {
        if self.ty(t).alias.as_ref() == Some(&alias) {
            return t;
        }
        match self.ty(t).data.clone() {
            TypeData::Union { types, origin } => {
                let object_flags = self.object_flags(t);
                self.get_union_type_from_sorted_list(types, object_flags, Some(alias), origin)
            }
            TypeData::Intersection { types } => self.get_intersection_type(&types, Some(alias)),
            TypeData::Object(ObjectKind::Anonymous { .. }) => {
                let mut copy = self.ty(t).clone();
                copy.alias = Some(alias);
                let id = self.add(copy);
                if let Some(r) = self.resolved.get(&t).cloned() {
                    self.resolved.insert(id, r);
                }
                id
            }
            _ => t,
        }
    }

    /// `getESSymbolLikeTypeForNode`: a `const` or a `readonly` property
    /// declared `unique symbol`, or initialised by `Symbol()`, has a symbol
    /// type of its own.
    pub(crate) fn es_symbol_like_type_for_node(&mut self, f: FileId, node: oxc_syntax::node::NodeId) -> TypeId {
        let symbol = match self.sem(f).nodes().kind(node) {
            AstKind::VariableDeclarator(v) => {
                let constant = matches!(self.sem(f).nodes().parent_kind(node), AstKind::VariableDeclaration(d) if d.kind == VariableDeclarationKind::Const);
                let in_statement = !matches!(
                    self.sem(f).nodes().parent_kind(self.sem(f).nodes().parent_id(node)),
                    AstKind::ForStatement(_) | AstKind::ForInStatement(_) | AstKind::ForOfStatement(_)
                );
                match &v.id {
                    BindingPattern::BindingIdentifier(id) if constant && in_statement => self.binding_symbol(f, id),
                    _ => None,
                }
            }
            AstKind::PropertyDefinition(p) if p.readonly && p.r#static => self.symbols.declared.get(&Self::decl(f, node)).copied(),
            AstKind::TSPropertySignature(p) if p.readonly => self.symbols.declared.get(&Self::decl(f, node)).copied(),
            _ => None,
        };
        let Some(symbol) = symbol else { return self.es_symbol };
        if let Some(t) = self.unique_symbols.get(&symbol) {
            return *t;
        }
        let name = format!("__@{}@{}", self.symbols.get(symbol).name, symbol.0);
        let mut ty = Type::new(TypeFlags::UNIQUE_ES_SYMBOL, TypeData::UniqueSymbol { name });
        ty.symbol = Some(symbol);
        let t = self.add(ty);
        self.unique_symbols.insert(symbol, t);
        t
    }

    /// `fillMissingTypeArguments`: each argument not written is its
    /// parameter's default, instantiated over the ones before it, or
    /// `unknown` where there is none.
    pub(crate) fn fill_missing_type_arguments(&mut self, params: &[TypeId], mut args: Vec<TypeId>) -> Vec<TypeId> {
        while args.len() < params.len() {
            let i = args.len();
            let d = self.default_of_type_parameter(params[i]);
            let t = match d {
                Some(d) => {
                    let m = self.mapper(Mapper::Array { sources: params[..i].to_vec(), targets: args.clone() });
                    self.instantiate_type(d, Some(m))
                }
                None => self.unknown,
            };
            args.push(t);
        }
        args.truncate(params.len());
        args
    }

    /// `createTypeReference`, interned on its target and arguments.
    pub fn create_type_reference(&mut self, target: TypeId, args: Vec<TypeId>) -> TypeId {
        let key = (target, args.clone());
        if let Some(t) = self.references.get(&key) {
            return *t;
        }
        let symbol = self.ty(target).symbol;
        let mut object_flags = ObjectFlags::REFERENCE;
        for a in &args {
            object_flags |= self.object_flags(*a) & ObjectFlags::PROPAGATING_FLAGS;
        }
        let mut t = Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Reference { target, node: None, mapper: None, resolved_type_arguments: Some(args) }));
        t.object_flags = object_flags;
        t.symbol = symbol;
        let id = self.add(t);
        self.references.insert(key, id);
        id
    }

    /// `createDeferredTypeReference`: a reference whose arguments are read
    /// from `node` when they are first asked for. It is named by the alias
    /// its node is the whole of, instantiated where the reference is.
    pub(crate) fn create_deferred_type_reference(&mut self, target: TypeId, node: Decl, mapper: Option<MapperId>, alias: Option<Alias>) -> TypeId {
        let alias = match alias {
            Some(alias) => Some(alias),
            None => {
                let mut alias = self.alias_for_type_node(node.file, node.node);
                if let (Some(alias), Some(_)) = (&mut alias, mapper) {
                    alias.args = alias.args.iter().map(|a| self.instantiate_type(*a, mapper)).collect();
                }
                alias
            }
        };
        let mut t = Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Reference { target, node: Some(node), mapper, resolved_type_arguments: None }));
        t.object_flags = ObjectFlags::REFERENCE;
        t.symbol = self.ty(target).symbol;
        t.alias = alias;
        let id = self.add(t);
        if mapper.is_none() {
            self.deferred_references.insert(node, id);
        }
        id
    }

    /// `isDeferredTypeReferenceNode`: whether an array, a tuple or a type
    /// reference is written as the whole of an alias, or where resolving its
    /// arguments now could come back to the alias being resolved.
    fn is_deferred_type_reference_node(&mut self, f: FileId, node: oxc_syntax::node::NodeId, has_default_type_arguments: bool) -> bool {
        if self.alias_for_type_node(f, node).is_some() {
            return true;
        }
        if !self.is_resolved_by_type_alias(f, node) {
            return false;
        }
        match self.sem(f).nodes().kind(node) {
            AstKind::TSArrayType(a) => self.may_resolve_type_alias(f, &a.element_type),
            AstKind::TSTupleType(t) => t.element_types.iter().any(|e| self.tuple_element_may_resolve_type_alias(f, e)),
            AstKind::TSTypeReference(r) => {
                has_default_type_arguments || r.type_arguments.as_ref().is_some_and(|a| a.params.iter().any(|t| self.may_resolve_type_alias(f, t)))
            }
            _ => false,
        }
    }

    /// `isResolvedByTypeAlias`: whether every construct between a node and
    /// an alias declaration resolves its constituents as it is resolved.
    fn is_resolved_by_type_alias(&self, f: FileId, node: oxc_syntax::node::NodeId) -> bool {
        let nodes = self.sem(f).nodes();
        let mut child = node;
        loop {
            let parent = nodes.parent_id(child);
            match nodes.kind(parent) {
                AstKind::TSParenthesizedType(_)
                | AstKind::TSNamedTupleMember(_)
                | AstKind::TSTypeReference(_)
                | AstKind::TSUnionType(_)
                | AstKind::TSIntersectionType(_)
                | AstKind::TSIndexedAccessType(_)
                | AstKind::TSConditionalType(_)
                | AstKind::TSTypeOperator(_)
                | AstKind::TSArrayType(_)
                | AstKind::TSTupleType(_) => {}
                // Two nodes `tsc` does not have: the list a reference's
                // arguments are in, and the rest a labelled rest member is
                // under, which there is the member itself.
                AstKind::TSTypeParameterInstantiation(_) if matches!(nodes.parent_kind(parent), AstKind::TSTypeReference(_)) => {}
                AstKind::TSRestType(_) if matches!(nodes.kind(child), AstKind::TSNamedTupleMember(_)) => {}
                AstKind::TSTypeAliasDeclaration(_) => return true,
                _ => return false,
            }
            child = parent;
        }
    }

    /// `mayResolveTypeAlias`: whether resolving a type node could resolve a
    /// type alias.
    fn may_resolve_type_alias(&mut self, f: FileId, node: &'a TSType<'a>) -> bool {
        match node {
            TSType::TSTypeReference(r) => match self.resolve_type_name(f, &r.type_name) {
                Some(s) => self.symbols.get(s).flags.intersects(SymbolFlags::TYPE_ALIAS),
                // A name that resolves to nothing stands for an alias.
                None => !matches!(r.type_name, TSTypeName::ThisExpression(_)),
            },
            TSType::TSTypeQuery(_) => true,
            TSType::TSTypeOperatorType(op) => op.operator != TSTypeOperatorOperator::Unique && self.may_resolve_type_alias(f, &op.type_annotation),
            TSType::TSParenthesizedType(p) => self.may_resolve_type_alias(f, &p.type_annotation),
            TSType::TSNamedTupleMember(m) => self.tuple_element_may_resolve_type_alias(f, &m.element_type),
            TSType::TSUnionType(u) => u.types.iter().any(|t| self.may_resolve_type_alias(f, t)),
            TSType::TSIntersectionType(i) => i.types.iter().any(|t| self.may_resolve_type_alias(f, t)),
            TSType::TSIndexedAccessType(i) => self.may_resolve_type_alias(f, &i.object_type) || self.may_resolve_type_alias(f, &i.index_type),
            TSType::TSConditionalType(c) => {
                self.may_resolve_type_alias(f, &c.check_type)
                    || self.may_resolve_type_alias(f, &c.extends_type)
                    || self.may_resolve_type_alias(f, &c.true_type)
                    || self.may_resolve_type_alias(f, &c.false_type)
            }
            _ => false,
        }
    }

    /// `mayResolveTypeAlias` for the node kinds only a tuple holds.
    fn tuple_element_may_resolve_type_alias(&mut self, f: FileId, element: &'a TSTupleElement<'a>) -> bool {
        match element {
            TSTupleElement::TSOptionalType(o) => self.may_resolve_type_alias(f, &o.type_annotation),
            TSTupleElement::TSRestType(r) => match &r.type_annotation {
                labelled @ TSType::TSNamedTupleMember(_) => self.may_resolve_type_alias(f, labelled),
                TSType::TSArrayType(a) => self.may_resolve_type_alias(f, &a.element_type),
                _ => true,
            },
            other => other.as_ts_type().is_some_and(|t| self.may_resolve_type_alias(f, t)),
        }
    }

    pub fn global_symbol(&self, name: &str) -> Option<SymbolId> {
        self.symbols.globals.get(name).copied()
    }

    /// `Array<T>` or `ReadonlyArray<T>`, from the lib.
    pub fn create_array_type(&mut self, element: TypeId, readonly: bool) -> TypeId {
        let name = if readonly { "ReadonlyArray" } else { "Array" };
        match self.global_symbol(name) {
            Some(s) => {
                let target = self.get_declared_type_of_symbol(s);
                self.create_type_reference(target, vec![element])
            }
            None => self.error,
        }
    }

    // -------------------------------------------------------------- tuples

    /// `getTypeFromArrayOrTupleTypeNode`. One written as the whole of an
    /// alias, or where its elements may resolve the alias being resolved, is
    /// a deferred reference; a tuple with a variadic element is normalized
    /// instead, which reads its elements now.
    fn type_from_array_or_tuple_type_node(&mut self, f: FileId, node: &'a TSType<'a>) -> TypeId {
        let id = ts_type_node_id(node);
        let Some(target) = self.array_or_tuple_target_type(f, node) else { return self.error };
        let elements: &'a [TSTupleElement<'a>] = match node {
            TSType::TSTupleType(t) => &t.element_types,
            _ => &[],
        };
        if !elements.iter().any(is_variadic_tuple_element) && self.is_deferred_type_reference_node(f, id, false) {
            if matches!(node, TSType::TSTupleType(_)) && elements.is_empty() {
                return self.create_type_reference(target, Vec::new());
            }
            return self.create_deferred_type_reference(target, Self::decl(f, id), None, None);
        }
        let element_types = match node {
            TSType::TSArrayType(a) => vec![self.get_type_from_type_node(f, &a.element_type)],
            _ => elements.iter().map(|e| self.type_from_tuple_element(f, e)).collect(),
        };
        self.create_normalized_type_reference(target, element_types)
    }

    /// `getArrayOrTupleTargetType`: the global array type for an array and
    /// for a tuple that is one rest element, and otherwise the tuple target
    /// its elements' kinds name. Nothing where no lib declares `Array`.
    fn array_or_tuple_target_type(&mut self, f: FileId, node: &'a TSType<'a>) -> Option<TypeId> {
        let readonly = matches!(
            self.sem(f).nodes().parent_kind(ts_type_node_id(node)),
            AstKind::TSTypeOperator(op) if op.operator == TSTypeOperatorOperator::Readonly
        );
        if array_element_type_node(node).is_some() {
            let s = self.global_symbol(if readonly { "ReadonlyArray" } else { "Array" })?;
            return Some(self.get_declared_type_of_symbol(s));
        }
        let TSType::TSTupleType(t) = node else { return None };
        let flags: Vec<ElementFlags> = t.element_types.iter().map(tuple_element_flags).collect();
        let labels = t.element_types.iter().map(tuple_element_label).collect();
        Some(self.tuple_target(&flags, readonly, labels))
    }

    /// `getTypeFromTypeNode` for a tuple's element: what an optional or a
    /// labelled element holds, and what a rest element repeats.
    pub(crate) fn type_from_tuple_element(&mut self, f: FileId, element: &'a TSTupleElement<'a>) -> TypeId {
        let node = match element {
            TSTupleElement::TSOptionalType(o) => &o.type_annotation,
            // `getTypeFromRestTypeNode`.
            TSTupleElement::TSRestType(r) => {
                let annotation = match &r.type_annotation {
                    TSType::TSNamedTupleMember(m) => m.element_type.as_ts_type().unwrap_or(&r.type_annotation),
                    other => other,
                };
                array_element_type_node(annotation).unwrap_or(annotation)
            }
            other => match other.as_ts_type() {
                Some(t) => t,
                None => return self.error,
            },
        };
        self.get_type_from_type_node(f, node)
    }

    /// The element type of an array type, where `t` is one.
    pub fn array_element_type(&mut self, t: TypeId) -> Option<TypeId> {
        if !self.is_array_type(t) {
            return None;
        }
        self.type_arguments(t).first().copied()
    }

    /// `createTupleTypeEx`.
    pub fn create_tuple_type(&mut self, types: Vec<TypeId>, flags: Vec<ElementFlags>, readonly: bool, labels: Vec<Option<String>>) -> TypeId {
        // `[...X[]]` is `X[]`.
        if flags.len() == 1 && flags[0].intersects(ElementFlags::REST) {
            return self.create_array_type(types[0], readonly);
        }
        let target = self.tuple_target(&flags, readonly, labels);
        if types.is_empty() {
            return self.create_type_reference(target, types);
        }
        self.create_normalized_tuple_type(target, types)
    }

    /// `createNormalizedTypeReference`.
    pub(crate) fn create_normalized_type_reference(&mut self, target: TypeId, args: Vec<TypeId>) -> TypeId {
        if matches!(self.ty(target).data, TypeData::Object(ObjectKind::TupleTarget { .. })) {
            return self.create_normalized_tuple_type(target, args);
        }
        self.create_type_reference(target, args)
    }

    /// `createNormalizedTupleType`: variadic elements that are tuples are
    /// spread into the tuple and those that are arrays become a rest
    /// element, so a tuple has one of the two layouts `tsc` allows.
    fn create_normalized_tuple_type(&mut self, target: TypeId, element_types: Vec<TypeId>) -> TypeId {
        let TypeData::Object(ObjectKind::TupleTarget { element_flags, readonly, labels, .. }) = self.ty(target).data.clone() else {
            return self.create_type_reference(target, element_types);
        };
        let combined = element_flags.iter().fold(ElementFlags::NONE, |a, f| a | *f);
        if !combined.intersects(ElementFlags::NON_REQUIRED) {
            return self.create_type_reference(target, element_types);
        }
        if combined.intersects(ElementFlags::VARIADIC) {
            for (i, &e) in element_types.iter().enumerate() {
                if i < element_flags.len() && element_flags[i].intersects(ElementFlags::VARIADIC) && self.flags(e).intersects(TypeFlags::NEVER | TypeFlags::UNION) {
                    let check: Vec<TypeId> = element_types
                        .iter()
                        .enumerate()
                        .map(|(j, t)| if j < element_flags.len() && element_flags[j].intersects(ElementFlags::VARIADIC) { *t } else { self.unknown })
                        .collect();
                    if self.check_cross_product_union(&check) {
                        let types = element_types.clone();
                        return self.map_type(e, |c, t| {
                            let mut v = types.clone();
                            v[i] = t;
                            c.create_normalized_tuple_type(target, v)
                        });
                    }
                }
            }
        }
        let mut n = TupleNormalizer::new();
        let arity = element_flags.len().min(element_types.len());
        for i in 0..arity {
            let (t, flags, label) = (element_types[i], element_flags[i], labels.get(i).cloned().flatten());
            if !flags.intersects(ElementFlags::VARIADIC) {
                n.add(t, flags, label);
                continue;
            }
            if self.flags(t).intersects(TypeFlags::ANY) {
                n.add(t, ElementFlags::REST, label);
            } else if self.flags(t).intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE) || self.is_generic_mapped_type(t) {
                n.add(t, flags, label);
            } else if let Some(info) = self.tuple_info(t) {
                let spread = self.element_types(t);
                // A tuple of ten thousand elements or more is too large to
                // represent, which tsc reports and answers as the error type.
                if spread.len() + n.types.len() >= 10_000 {
                    return self.error;
                }
                let spread_labels = match &self.ty(self.reference_target(t).expect("a tuple")).data {
                    TypeData::Object(ObjectKind::TupleTarget { labels, .. }) => labels.clone(),
                    _ => Vec::new(),
                };
                for (j, s) in spread.into_iter().enumerate() {
                    n.add(s, info.element_flags[j], spread_labels.get(j).cloned().flatten());
                }
            } else {
                let s = if self.is_array_like_type(t) { self.get_index_type_of_type_or(t, self.number, self.error) } else { self.error };
                n.add(s, ElementFlags::REST, label);
            }
        }
        for i in 0..n.last_required.max(0) as usize {
            if n.flags[i].intersects(ElementFlags::OPTIONAL) {
                n.flags[i] = ElementFlags::REQUIRED;
            }
        }
        if n.first_rest >= 0 && n.first_rest < n.last_optional_or_rest {
            let (first, last) = (n.first_rest as usize, n.last_optional_or_rest as usize);
            let mut types = Vec::with_capacity(last - first + 1);
            for i in first..=last {
                let t = n.types[i];
                types.push(if n.flags[i].intersects(ElementFlags::VARIADIC) { self.get_indexed_access_type(t, self.number) } else { t });
            }
            n.types[first] = self.get_union_type(&types);
            n.types.drain(first + 1..=last);
            n.flags.drain(first + 1..=last);
            n.labels.drain(first + 1..=last);
        }
        if element_types.len() > element_flags.len() {
            n.types.push(element_types[element_flags.len()]);
        }
        if n.flags.len() == 1 && n.flags[0].intersects(ElementFlags::REST) {
            return self.create_array_type(n.types[0], readonly);
        }
        let normalized = self.tuple_target(&n.flags, readonly, n.labels);
        self.create_type_reference(normalized, n.types)
    }

    fn tuple_target(&mut self, flags: &[ElementFlags], readonly: bool, labels: Vec<Option<String>>) -> TypeId {
        let key = (flags.to_vec(), readonly, labels.clone());
        if let Some(t) = self.tuple_targets.get(&key) {
            return *t;
        }
        let mut params = Vec::with_capacity(flags.len());
        for _ in flags {
            params.push(self.add(Type::new(TypeFlags::TYPE_PARAMETER, TypeData::TypeParameter { constraint: None, is_this: false, target: None, mapper: None })));
        }
        let min_length = flags.iter().filter(|f| f.intersects(ElementFlags::REQUIRED | ElementFlags::VARIADIC)).count();
        let fixed_length = flags.iter().take_while(|f| f.intersects(ElementFlags::FIXED)).count();
        let mut t = Type::new(
            TypeFlags::OBJECT,
            TypeData::Object(ObjectKind::TupleTarget {
                element_flags: flags.to_vec(),
                min_length,
                fixed_length,
                readonly,
                type_parameters: params,
                labels,
            }),
        );
        t.object_flags = ObjectFlags::TUPLE | ObjectFlags::REFERENCE;
        let id = self.add(t);
        self.tuple_targets.insert(key, id);
        id
    }

    // ------------------------------------------------------- declared types

    /// `getDeclaredTypeOfSymbol`.
    pub fn get_declared_type_of_symbol(&mut self, sym: SymbolId) -> TypeId {
        if let Some(t) = self.links.get(&sym).and_then(|l| l.declared) {
            return t;
        }
        let flags = self.symbols.get(sym).flags;
        let t = if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE) {
            self.declared_type_of_class_or_interface(sym)
        } else if flags.intersects(SymbolFlags::TYPE_ALIAS) {
            self.declared_type_of_type_alias(sym)
        } else if flags.intersects(SymbolFlags::TYPE_PARAMETER) {
            self.declared_type_of_type_parameter(sym)
        } else if flags.intersects(SymbolFlags::ENUM_MEMBER) {
            self.declared_type_of_enum_member(sym)
        } else if flags.intersects(SymbolFlags::ENUM) {
            self.declared_type_of_enum(sym)
        } else {
            self.error
        };
        self.links(sym).declared = Some(t);
        t
    }

    fn declared_type_of_class_or_interface(&mut self, sym: SymbolId) -> TypeId {
        let is_class = self.symbols.get(sym).flags.intersects(SymbolFlags::CLASS);
        let mut t = Type::new(
            TypeFlags::OBJECT,
            TypeData::Object(ObjectKind::Interface {
                type_parameters: Vec::new(),
                outer_type_parameters: Vec::new(),
                local_type_parameters: Vec::new(),
                this_type: None,
            }),
        );
        t.object_flags = if is_class { ObjectFlags::CLASS } else { ObjectFlags::INTERFACE };
        t.symbol = Some(sym);
        let id = self.add(t);
        self.links(sym).declared = Some(id);
        // Every declaration's type parameters are one list: an interface
        // merged from eleven lib files has one `T`.
        let mut locals: Vec<TypeId> = Vec::new();
        let decls = self.symbols.get(sym).declarations.clone();
        for d in decls {
            let params = match self.kind(d) {
                AstKind::TSInterfaceDeclaration(i) => i.type_parameters.as_deref(),
                AstKind::Class(c) => c.type_parameters.as_deref(),
                _ => None,
            };
            let Some(params) = params else { continue };
            for (i, p) in params.params.iter().enumerate() {
                let Some(ps) = self.binding_symbol(d.file, &p.name) else { continue };
                match locals.get(i) {
                    Some(existing) => {
                        self.links(ps).declared = Some(*existing);
                    }
                    None => {
                        let tp = self.declared_type_of_type_parameter(ps);
                        locals.push(tp);
                    }
                }
            }
        }
        let this = self.add(Type::new(TypeFlags::TYPE_PARAMETER, TypeData::TypeParameter { constraint: Some(id), is_this: true, target: None, mapper: None }));
        self.types[this.0 as usize].symbol = Some(sym);
        if let TypeData::Object(ObjectKind::Interface { type_parameters, local_type_parameters, this_type, .. }) = &mut self.types[id.0 as usize].data {
            type_parameters.clone_from(&locals);
            *local_type_parameters = locals;
            *this_type = Some(this);
        }
        id
    }

    /// A class's or interface's type parameters, the `this` type excluded.
    pub fn interface_type_parameters(&self, t: TypeId) -> Vec<TypeId> {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Interface { type_parameters, .. }) => type_parameters.clone(),
            TypeData::Object(ObjectKind::TupleTarget { type_parameters, .. }) => type_parameters.clone(),
            _ => Vec::new(),
        }
    }

    fn declared_type_of_type_alias(&mut self, sym: SymbolId) -> TypeId {
        if !self.push_resolution(Resolving::Declared(sym)) {
            return self.error;
        }
        // A namespace of the same name merges with the alias.
        let found = self.symbols.get(sym).declarations.iter().find_map(|d| match self.kind(*d) {
            AstKind::TSTypeAliasDeclaration(decl) => Some((*d, decl)),
            _ => None,
        });
        let Some((d, decl)) = found else {
            self.pop_resolution();
            return self.error;
        };
        let params = self.type_parameters_of(d.file, decl.type_parameters.as_deref());
        self.links(sym).type_parameters = params.clone();
        let t = self.get_type_from_type_node(d.file, &decl.type_annotation);
        self.pop_resolution();
        // A union, an intersection or an anonymous type is named by the alias
        // that declared it; anything else keeps its own name. An array, a
        // tuple or a reference written as the alias's whole type is a
        // deferred reference, which took the alias as it was made.
        // `getAliasSymbolForTypeNode`: only a type the written node itself
        // creates is named, so `type K = keyof any` is the union it was.
        let mut node = &decl.type_annotation;
        loop {
            match node {
                TSType::TSParenthesizedType(p) => node = &p.type_annotation,
                TSType::TSTypeOperatorType(op) if op.operator == TSTypeOperatorOperator::Readonly => node = &op.type_annotation,
                _ => break,
            }
        }
        let creates = match node {
            TSType::TSUnionType(_)
            | TSType::TSIntersectionType(_)
            | TSType::TSTypeLiteral(_)
            | TSType::TSFunctionType(_)
            | TSType::TSConstructorType(_)
            | TSType::TSMappedType(_) => true,
            // A conditional, an indexed access and a generic alias's
            // instantiation take the alias as they are made.
            _ => false,
        };
        let named = creates && matches!(self.ty(t).data, TypeData::Union { .. } | TypeData::Intersection { .. } | TypeData::Object(ObjectKind::Anonymous { .. }));
        if named && self.ty(t).alias.is_none() {
            return self.with_alias(t, Alias { symbol: sym, args: params });
        }
        t
    }

    pub(crate) fn declared_type_of_type_parameter(&mut self, sym: SymbolId) -> TypeId {
        if let Some(t) = self.links.get(&sym).and_then(|l| l.declared) {
            return t;
        }
        let mut t = Type::new(TypeFlags::TYPE_PARAMETER, TypeData::TypeParameter { constraint: None, is_this: false, target: None, mapper: None });
        t.symbol = Some(sym);
        let id = self.add(t);
        self.links(sym).declared = Some(id);
        id
    }

    /// The type parameters a declaration list declares.
    pub(crate) fn type_parameters_of(&mut self, f: FileId, params: Option<&'a TSTypeParameterDeclaration<'a>>) -> Vec<TypeId> {
        let Some(params) = params else { return Vec::new() };
        let symbols: Vec<SymbolId> = params.params.iter().filter_map(|p| self.binding_symbol(f, &p.name)).collect();
        symbols.into_iter().map(|s| self.get_declared_type_of_symbol(s)).collect()
    }

    fn type_parameter_declaration(&self, tp: TypeId) -> Option<(FileId, &'a TSTypeParameter<'a>)> {
        let sym = self.ty(tp).symbol?;
        let d = *self.symbols.get(sym).declarations.first()?;
        match self.kind(d) {
            AstKind::TSTypeParameter(p) => Some((d.file, p)),
            _ => None,
        }
    }

    /// `getConstraintOfTypeParameter`.
    pub fn constraint_of_type_parameter(&mut self, tp: TypeId) -> Option<TypeId> {
        match &self.ty(tp).data {
            TypeData::TypeParameter { constraint: Some(c), .. } => return if *c == self.no_constraint { None } else { Some(*c) },
            TypeData::TypeParameter { target: Some(target), mapper, .. } => {
                let (target, mapper) = (*target, *mapper);
                let c = self.constraint_of_type_parameter(target)?;
                return Some(self.instantiate_type(c, mapper));
            }
            _ => {}
        }
        let c = match self.type_parameter_declaration(tp) {
            Some((f, decl)) => match &decl.constraint {
                Some(node) => {
                    let c = self.get_type_from_type_node(f, node);
                    Some(if self.flags(c).intersects(TypeFlags::ANY) && c != self.error { self.unknown } else { c })
                }
                None => self.inferred_type_parameter_constraint(tp, false),
            },
            None => self.mapped_type_of_key(tp).map(|(f, mapped)| {
                // A mapped type's key, whose constraint is the type it ranges
                // over; `any` there ranges over every key.
                let c = self.get_type_from_type_node(f, &mapped.constraint);
                if self.flags(c).intersects(TypeFlags::ANY) && c != self.error { self.string_number_symbol } else { c }
            }),
        };
        if let TypeData::TypeParameter { constraint, .. } = &mut self.types[tp.0 as usize].data {
            *constraint = Some(c.unwrap_or(self.no_constraint));
        }
        c
    }

    /// `getInferredTypeParameterConstraint`: what an `infer T` with no
    /// constraint of its own must be, from where it is written.
    pub(crate) fn inferred_type_parameter_constraint(&mut self, tp: TypeId, omit_type_references: bool) -> Option<TypeId> {
        let sym = self.ty(tp).symbol?;
        let mut inferences = Vec::new();
        for d in self.symbols.get(sym).declarations.clone() {
            let nodes = self.sem(d.file).nodes();
            let infer = nodes.parent_id(d.node);
            if !matches!(nodes.kind(infer), AstKind::TSInferType(_)) {
                continue;
            }
            let mut child = infer;
            let mut parent = nodes.parent_id(child);
            while matches!(nodes.kind(parent), AstKind::TSParenthesizedType(_)) {
                child = parent;
                parent = nodes.parent_id(child);
            }
            match nodes.kind(parent) {
                AstKind::TSTypeParameterInstantiation(args) if !omit_type_references => {
                    let reference = nodes.parent_id(parent);
                    let AstKind::TSTypeReference(r) = nodes.kind(reference) else { continue };
                    let Some(index) = args.params.iter().position(|a| a.node_id() == child) else { continue };
                    let Some(target) = self.resolve_type_name(d.file, &r.type_name) else { continue };
                    let params = self.local_type_parameters_of_symbol(target);
                    let Some(&param) = params.get(index) else { continue };
                    let Some(declared) = self.constraint_of_type_parameter(param) else { continue };
                    let written: Vec<TypeId> = args.params.iter().map(|a| self.get_type_from_type_node(d.file, a)).collect();
                    let filled = self.fill_missing_type_arguments(&params, written);
                    let m = self.mapper(Mapper::Array { sources: params, targets: filled });
                    let c = self.instantiate_type(declared, Some(m));
                    if c != tp {
                        inferences.push(c);
                    }
                }
                AstKind::TSRestType(_) => inferences.push(self.create_array_type(self.unknown, false)),
                AstKind::TSNamedTupleMember(_) if matches!(nodes.parent_kind(parent), AstKind::TSRestType(_)) => {
                    inferences.push(self.create_array_type(self.unknown, false));
                }
                AstKind::TSTypeAnnotation(_) if matches!(nodes.parent_kind(parent), AstKind::FormalParameterRest(_)) => {
                    inferences.push(self.create_array_type(self.unknown, false));
                }
                AstKind::TSTemplateLiteralType(_) => inferences.push(self.string),
                _ => {}
            }
        }
        if inferences.is_empty() { None } else { Some(self.get_intersection_type(&inferences, None)) }
    }

    /// The type parameters a reference to a class, an interface or an
    /// alias supplies arguments for.
    pub(crate) fn local_type_parameters_of_symbol(&mut self, sym: SymbolId) -> Vec<TypeId> {
        let flags = self.symbols.get(sym).flags;
        if flags.intersects(SymbolFlags::TYPE_ALIAS) {
            self.get_declared_type_of_symbol(sym);
            return self.links(sym).type_parameters.clone();
        }
        if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE) {
            let declared = self.get_declared_type_of_symbol(sym);
            return match &self.ty(declared).data {
                TypeData::Object(ObjectKind::Interface { local_type_parameters, .. }) => local_type_parameters.clone(),
                _ => Vec::new(),
            };
        }
        Vec::new()
    }

    /// The mapped type a type parameter is the key of.
    fn mapped_type_of_key(&self, tp: TypeId) -> Option<(FileId, &'a TSMappedType<'a>)> {
        let sym = self.ty(tp).symbol?;
        let d = *self.symbols.get(sym).declarations.first()?;
        match self.kind(d) {
            AstKind::TSMappedType(m) => Some((d.file, m)),
            _ => match self.sem(d.file).nodes().parent_kind(d.node) {
                AstKind::TSMappedType(m) => Some((d.file, m)),
                _ => None,
            },
        }
    }

    /// `getDefaultFromTypeParameter`: an instantiated type parameter's is
    /// its target's instantiated the same way; a default that needs itself
    /// is none.
    pub fn default_of_type_parameter(&mut self, tp: TypeId) -> Option<TypeId> {
        if !self.flags(tp).intersects(TypeFlags::TYPE_PARAMETER) {
            return None;
        }
        match self.type_parameter_defaults.get(&tp) {
            Some(DefaultState::Resolved(d)) => return *d,
            Some(DefaultState::Resolving) => {
                self.type_parameter_defaults.insert(tp, DefaultState::Resolved(None));
                return None;
            }
            None => {}
        }
        if let TypeData::TypeParameter { target: Some(target), mapper, .. } = self.ty(tp).data {
            let d = self.default_of_type_parameter(target).map(|d| self.instantiate_type(d, mapper));
            self.type_parameter_defaults.insert(tp, DefaultState::Resolved(d));
            return d;
        }
        self.type_parameter_defaults.insert(tp, DefaultState::Resolving);
        let node = self.ty(tp).symbol.and_then(|s| {
            self.symbols.get(s).declarations.clone().into_iter().find_map(|d| match self.kind(d) {
                AstKind::TSTypeParameter(p) => p.default.as_ref().map(|t| (d.file, t)),
                _ => None,
            })
        });
        let d = node.map(|(f, t)| self.get_type_from_type_node(f, t));
        if !matches!(self.type_parameter_defaults.get(&tp), Some(DefaultState::Resolved(_))) {
            self.type_parameter_defaults.insert(tp, DefaultState::Resolved(d));
        }
        match self.type_parameter_defaults.get(&tp) {
            Some(DefaultState::Resolved(d)) => *d,
            _ => None,
        }
    }

    /// The `this` type where `this` is written as a type.
    fn this_type_at(&mut self, f: FileId, node: oxc_syntax::node::NodeId) -> TypeId {
        let nodes = self.sem(f).nodes();
        for ancestor in nodes.ancestor_ids(node) {
            match nodes.kind(ancestor) {
                AstKind::TSInterfaceDeclaration(_) | AstKind::Class(_) => {
                    let Some(sym) = self.symbols.declared.get(&Self::decl(f, ancestor)).copied() else { break };
                    let declared = self.get_declared_type_of_symbol(sym);
                    if let TypeData::Object(ObjectKind::Interface { this_type: Some(t), .. }) = &self.ty(declared).data {
                        return *t;
                    }
                    break;
                }
                _ => {}
            }
        }
        self.error
    }

    // -------------------------------------------------------- object types

    /// An anonymous object type named by the symbol whose members it has.
    pub fn create_anonymous_type(&mut self, symbol: Option<SymbolId>, mapper: Option<crate::mapper::MapperId>) -> TypeId {
        let decl = symbol.and_then(|s| self.symbols.get(s).declarations.first().copied());
        let mut t = Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper, decl, target: None }));
        t.object_flags = ObjectFlags::ANONYMOUS;
        t.symbol = symbol;
        self.add(t)
    }

    /// An anonymous type whose members are known here, a function type's,
    /// made from the syntax at `decl`.
    pub fn anonymous_for(&mut self, decl: Decl, calls: Vec<SignatureId>, constructs: Vec<SignatureId>) -> TypeId {
        let key = (decl, calls.clone(), constructs.clone());
        if let Some(t) = self.anonymous_by_decl.get(&key) {
            return *t;
        }
        let id = self.anonymous_with_signatures(calls, constructs);
        if let TypeData::Object(ObjectKind::Anonymous { decl: d, .. }) = &mut self.types[id.0 as usize].data {
            *d = Some(decl);
        }
        // A function expression given properties by assignments to the
        // `const` it initialises has them as members.
        if let Some(sym) = self.symbols.declared.get(&decl).copied()
            && self.symbols.get(sym).exports.as_ref().is_some_and(|e| !e.is_empty())
        {
            let m = self.members_of_symbol(sym, true);
            if let Some(r) = self.resolved.get_mut(&id) {
                let rm = Rc::make_mut(r);
                rm.properties = m.properties;
                rm.property_map = m.property_map;
            }
        }
        self.anonymous_by_decl.insert(key, id);
        id
    }

    /// An anonymous type whose members are known here, a function type's.
    pub fn anonymous_with_signatures(&mut self, calls: Vec<SignatureId>, constructs: Vec<SignatureId>) -> TypeId {
        let id = self.create_anonymous_type(None, None);
        self.resolved.insert(id, Rc::new(Resolved { call_signatures: calls, construct_signatures: constructs, ..Resolved::default() }));
        id
    }

    /// `getSignatureFromDeclaration` over the parts every signature-shaped
    /// declaration has.
    pub fn signature_from_parts(
        &mut self,
        f: FileId,
        decl: Option<Decl>,
        type_params: Option<&'a TSTypeParameterDeclaration<'a>>,
        params: &'a FormalParameters<'a>,
        ret: Option<&'a TSType<'a>>,
        is_construct: bool,
    ) -> SignatureId {
        if let Some(d) = decl
            && let Some(s) = self.signature_of.get(&d)
        {
            return *s;
        }
        let type_parameters = self.type_parameters_of(f, type_params);
        let mut parameters = Vec::new();
        let mut min = 0;
        for (i, p) in params.items.iter().enumerate() {
            if let Some(s) = self.parameter_symbol(f, p) {
                parameters.push(s);
            }
            let optional = p.optional || p.initializer.is_some();
            if !optional {
                min = i + 1;
            }
        }
        let has_rest = params.rest.is_some();
        if let Some(rest) = &params.rest {
            let s = match rest.rest.argument.get_binding_identifier() {
                Some(id) => self.binding_symbol(f, id),
                None => Some(self.rest_pattern_parameter_symbol(f, rest, params.items.len())),
            };
            parameters.extend(s);
        }
        // A declaration's written return type is read when it is asked for
        // (`getReturnTypeOfSignature`), which is what lets `typeof f<T>`
        // name the function it is the return type of.
        let resolved_return = if decl.is_some() { None } else { ret.map(|r| self.get_type_from_type_node(f, r)) };
        let has_literal_types = params.items.iter().any(|p| matches!(p.type_annotation.as_deref(), Some(a) if matches!(a.type_annotation, TSType::TSLiteralType(_))));
        let this_parameter = decl.and_then(|d| self.this_parameter_of(d));
        let sig = Signature {
            declaration: decl,
            type_parameters,
            parameters,
            min_argument_count: min,
            has_rest,
            resolved_return,
            is_construct,
            has_literal_types,
            this_parameter,
            ..Signature::default()
        };
        let id = self.add_signature(sig);
        if let Some(d) = decl {
            self.signature_of.insert(d, id);
        }
        id
    }

    /// A declared `this` parameter's symbol, typed by its annotation.
    fn this_parameter_of(&mut self, d: Decl) -> Option<SymbolId> {
        let this: &'a TSThisParameter<'a> = match self.kind(d) {
            AstKind::Function(x) => x.this_param.as_deref()?,
            AstKind::MethodDefinition(m) => m.value.this_param.as_deref()?,
            AstKind::TSFunctionType(x) => x.this_param.as_deref()?,
            AstKind::TSMethodSignature(x) => x.this_param.as_deref()?,
            AstKind::TSCallSignatureDeclaration(x) => x.this_param.as_ref()?,
            _ => return None,
        };
        let decl = Self::decl(d.file, this.node_id());
        if let Some(s) = self.symbols.declared.get(&decl) {
            return Some(*s);
        }
        let mut sym = crate::symbol::Symbol::new(SymbolFlags::FUNCTION_SCOPED_VARIABLE, "this");
        sym.add_declaration(decl, SymbolFlags::FUNCTION_SCOPED_VARIABLE);
        let id = self.symbols.add(sym);
        self.symbols.declared.insert(decl, id);
        let t = match &this.type_annotation {
            Some(a) => self.get_type_from_type_node(d.file, &a.type_annotation),
            None => self.any,
        };
        self.links(id).ty = Some(t);
        Some(id)
    }

    /// A parameter's symbol: its binding, or for a destructured one a symbol
    /// of its own named for its position.
    /// A destructured rest parameter's symbol, named by its position as a
    /// destructured parameter is.
    pub(crate) fn rest_pattern_parameter_symbol(&mut self, f: FileId, rest: &'a FormalParameterRest<'a>, index: usize) -> SymbolId {
        let decl = Self::decl(f, rest.node_id());
        if let Some(s) = self.symbols.declared.get(&decl) {
            return *s;
        }
        let mut sym = crate::symbol::Symbol::new(SymbolFlags::FUNCTION_SCOPED_VARIABLE, format!("__{index}"));
        sym.add_declaration(decl, SymbolFlags::FUNCTION_SCOPED_VARIABLE);
        let id = self.symbols.add(sym);
        self.symbols.declared.insert(decl, id);
        id
    }

    pub(crate) fn parameter_symbol(&mut self, f: FileId, p: &'a FormalParameter<'a>) -> Option<SymbolId> {
        if let Some(id) = p.pattern.get_binding_identifier() {
            return self.binding_symbol(f, id);
        }
        let decl = Self::decl(f, p.node_id());
        if let Some(s) = self.symbols.declared.get(&decl) {
            return Some(*s);
        }
        let nodes = self.sem(f).nodes();
        let index = match nodes.parent_kind(p.node_id()) {
            AstKind::FormalParameters(list) => list.items.iter().position(|x| x.node_id() == p.node_id()).unwrap_or(0),
            _ => 0,
        };
        let mut sym = crate::symbol::Symbol::new(SymbolFlags::FUNCTION_SCOPED_VARIABLE, format!("__{index}"));
        sym.add_declaration(decl, SymbolFlags::FUNCTION_SCOPED_VARIABLE);
        let id = self.symbols.add(sym);
        self.symbols.declared.insert(decl, id);
        Some(id)
    }
}

/// The node a type was written at, for the cache.
fn ts_type_node_id(t: &TSType<'_>) -> oxc_syntax::node::NodeId {
    use oxc_ast::ast::TSType as T;
    match t {
        T::TSAnyKeyword(x) => x.node_id(),
        T::TSBigIntKeyword(x) => x.node_id(),
        T::TSBooleanKeyword(x) => x.node_id(),
        T::TSIntrinsicKeyword(x) => x.node_id(),
        T::TSNeverKeyword(x) => x.node_id(),
        T::TSNullKeyword(x) => x.node_id(),
        T::TSNumberKeyword(x) => x.node_id(),
        T::TSObjectKeyword(x) => x.node_id(),
        T::TSStringKeyword(x) => x.node_id(),
        T::TSSymbolKeyword(x) => x.node_id(),
        T::TSUndefinedKeyword(x) => x.node_id(),
        T::TSUnknownKeyword(x) => x.node_id(),
        T::TSVoidKeyword(x) => x.node_id(),
        T::TSArrayType(x) => x.node_id(),
        T::TSConditionalType(x) => x.node_id(),
        T::TSConstructorType(x) => x.node_id(),
        T::TSFunctionType(x) => x.node_id(),
        T::TSImportType(x) => x.node_id(),
        T::TSIndexedAccessType(x) => x.node_id(),
        T::TSInferType(x) => x.node_id(),
        T::TSIntersectionType(x) => x.node_id(),
        T::TSLiteralType(x) => x.node_id(),
        T::TSMappedType(x) => x.node_id(),
        T::TSNamedTupleMember(x) => x.node_id(),
        T::TSTemplateLiteralType(x) => x.node_id(),
        T::TSThisType(x) => x.node_id(),
        T::TSTupleType(x) => x.node_id(),
        T::TSTypeLiteral(x) => x.node_id(),
        T::TSTypeOperatorType(x) => x.node_id(),
        T::TSTypePredicate(x) => x.node_id(),
        T::TSTypeQuery(x) => x.node_id(),
        T::TSTypeReference(x) => x.node_id(),
        T::TSUnionType(x) => x.node_id(),
        T::TSParenthesizedType(x) => x.node_id(),
        T::JSDocNullableType(x) => x.node_id(),
        T::JSDocNonNullableType(x) => x.node_id(),
        T::JSDocUnknownType(x) => x.node_id(),
    }
}

pub(crate) fn normalize(p: &std::path::Path) -> String {
    let mut out: Vec<String> = Vec::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str().to_string_lossy().to_string()),
        }
    }
    out.join("/").replace("//", "/")
}

/// `TupleNormalizer`.
struct TupleNormalizer {
    types: Vec<TypeId>,
    flags: Vec<ElementFlags>,
    labels: Vec<Option<String>>,
    last_required: isize,
    first_rest: isize,
    last_optional_or_rest: isize,
}

impl TupleNormalizer {
    fn new() -> Self {
        TupleNormalizer { types: Vec::new(), flags: Vec::new(), labels: Vec::new(), last_required: -1, first_rest: -1, last_optional_or_rest: -1 }
    }

    fn add(&mut self, t: TypeId, flags: ElementFlags, label: Option<String>) {
        let index = self.types.len() as isize;
        if flags.intersects(ElementFlags::REQUIRED) {
            self.last_required = index;
        }
        if flags.intersects(ElementFlags::REST) && self.first_rest < 0 {
            self.first_rest = index;
        }
        if flags.intersects(ElementFlags::OPTIONAL | ElementFlags::REST) {
            self.last_optional_or_rest = index;
        }
        self.types.push(t);
        self.flags.push(flags);
        self.labels.push(label);
    }
}

/// `resolvedDefaultType`: being resolved, or resolved to a default or none.
#[derive(Clone, Copy)]
pub(crate) enum DefaultState {
    Resolving,
    Resolved(Option<TypeId>),
}

/// `isVariadicTupleElement`: a `...T` whose `T` is not written as an array.
fn is_variadic_tuple_element(e: &TSTupleElement<'_>) -> bool {
    let rest = match e {
        TSTupleElement::TSRestType(r) => &r.type_annotation,
        TSTupleElement::TSNamedTupleMember(m) => match &m.element_type {
            TSTupleElement::TSRestType(r) => &r.type_annotation,
            _ => return false,
        },
        _ => return false,
    };
    let inner = match rest {
        TSType::TSNamedTupleMember(m) => m.element_type.as_ts_type(),
        other => Some(other),
    };
    inner.is_none_or(|t| array_element_type_node(t).is_none())
}

/// `getArrayElementTypeNode`.
fn array_element_type_node<'b>(t: &'b TSType<'b>) -> Option<&'b TSType<'b>> {
    match t {
        TSType::TSParenthesizedType(p) => array_element_type_node(&p.type_annotation),
        TSType::TSTupleType(tuple) if tuple.element_types.len() == 1 => match &tuple.element_types[0] {
            // `...rest: T[]` is a labelled member inside the rest.
            TSTupleElement::TSRestType(r) => match &r.type_annotation {
                TSType::TSNamedTupleMember(m) => m.element_type.as_ts_type().and_then(array_element_type_node),
                other => array_element_type_node(other),
            },
            _ => None,
        },
        TSType::TSArrayType(a) => Some(&a.element_type),
        _ => None,
    }
}

/// `getTupleElementFlags`: an element's kind as it is written, a `...T`
/// being a rest only where `T` is written as an array.
fn tuple_element_flags(e: &TSTupleElement<'_>) -> ElementFlags {
    match e {
        TSTupleElement::TSOptionalType(_) => ElementFlags::OPTIONAL,
        TSTupleElement::TSRestType(_) => {
            if is_variadic_tuple_element(e) {
                ElementFlags::VARIADIC
            } else {
                ElementFlags::REST
            }
        }
        TSTupleElement::TSNamedTupleMember(m) if m.optional => ElementFlags::OPTIONAL,
        _ => ElementFlags::REQUIRED,
    }
}

/// The label a tuple element is written with.
fn tuple_element_label(e: &TSTupleElement<'_>) -> Option<String> {
    let member = match e {
        TSTupleElement::TSNamedTupleMember(m) => m,
        TSTupleElement::TSRestType(r) => match &r.type_annotation {
            TSType::TSNamedTupleMember(m) => m,
            _ => return None,
        },
        _ => return None,
    };
    Some(member.label.name.to_string())
}

/// The symbol an alias declaration declared, which a re-export chain must not
/// come back to.
fn d_symbol(c: &Checker<'_>, d: Decl) -> SymbolId {
    c.symbols.declared.get(&d).copied().unwrap_or(SymbolId(u32::MAX))
}
