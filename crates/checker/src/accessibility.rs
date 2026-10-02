//! `getAccessibleSymbolChain` and `needsQualification` as far as printing
//! a type needs them: the shortest chain of names, through the scopes
//! around where the type is shown and the aliases in them, that reaches a
//! symbol, or how far up its namespaces its name must be qualified.

use oxc_ast::AstKind;
use oxc_syntax::scope::ScopeId;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::symbol::{Decl, FileId, SymbolFlags, SymbolId};
use crate::types::TypeId;

/// A symbol table `someSymbolTableInScope` visits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Table {
    /// The locals of the node that creates the scope.
    Scope(FileId, ScopeId),
    /// A namespace's or module's exports, which hold its merged
    /// declarations.
    Exports(SymbolId),
    Globals,
}

impl Checker<'_> {
    /// The scope each node creates, which is the table of locals tsc gives
    /// that node.
    pub(crate) fn ensure_created_scopes(&mut self, f: FileId) {
        if !self.global_aliases_known {
            let aliases = self.symbols.globals.values().copied().filter(|s| self.symbols.get(*s).flags.intersects(SymbolFlags::ALIAS)).collect();
            self.global_aliases = aliases;
            self.global_aliases_known = true;
        }
        if self.created_scopes.contains_key(&f) {
            return;
        }
        let scoping = self.sem(f).scoping();
        let mut map = FxHashMap::default();
        for scope in scoping.scope_descendants_from_root() {
            map.insert(self.sem(f).scope_node(scope), scope);
        }
        self.created_scopes.insert(f, map);
    }

    /// The tables in scope where the type is printed, innermost first.
    fn tables_in_scope(&self) -> Vec<Table> {
        let mut out = Vec::new();
        if let Some((f, start)) = self.generic.print_enclosing {
            let nodes = self.sem(f).nodes();
            let mut location = Some(start);
            while let Some(at) = location {
                let is_program = matches!(nodes.kind(at), AstKind::Program(_));
                if let Some(scope) = self.created_scopes.get(&f).and_then(|m| m.get(&at)).copied()
                    && !(is_program && !self.files[f as usize].is_module())
                {
                    out.push(Table::Scope(f, scope));
                }
                if let AstKind::TSNamespaceDeclaration(_) = nodes.kind(at)
                    && let Some(ns) = self.symbols.declared.get(&crate::symbol::Decl { file: f, node: at }).copied()
                {
                    out.push(Table::Exports(ns));
                }
                location = if is_program { None } else { Some(nodes.parent_id(at)) };
            }
        }
        out.push(Table::Globals);
        out
    }

    fn table_get(&self, table: Table, name: &str) -> Option<SymbolId> {
        match table {
            Table::Scope(f, scope) => self.sem(f).scoping().get_binding(scope, name.into()).map(|s| self.local(f, s)),
            Table::Exports(s) => self.symbols.get(s).exports.as_ref().and_then(|e| e.get(name)).copied(),
            Table::Globals => self.symbols.globals.get(name).copied(),
        }
    }

    fn table_aliases(&self, table: Table) -> Vec<SymbolId> {
        let all: Vec<SymbolId> = match table {
            Table::Scope(f, scope) => self.sem(f).scoping().get_bindings(scope).values().map(|s| self.local(f, *s)).collect(),
            Table::Exports(s) => self.symbols.get(s).exports.as_ref().map(|e| e.values().copied().collect()).unwrap_or_default(),
            Table::Globals => return self.global_aliases.clone(),
        };
        all.into_iter().filter(|s| self.symbols.get(*s).flags.intersects(SymbolFlags::ALIAS)).collect()
    }

    /// An alias's target, from the cache where it has been resolved.
    fn alias_target_of(&self, s: SymbolId) -> Option<SymbolId> {
        self.links.get(&s).and_then(|l| l.target).or_else(|| self.alias_target(s))
    }

    /// `needsQualification`: whether the first symbol of `s`'s name with
    /// the meaning sought, walking out from where the type is printed, is
    /// another one.
    fn needs_qualification(&self, s: SymbolId, meaning: SymbolFlags) -> bool {
        let name = &self.symbols.get(s).name;
        for table in self.tables_in_scope() {
            let Some(found) = self.table_get(table, name) else { continue };
            if found == s {
                return false;
            }
            let flags = if self.symbols.get(found).flags.intersects(SymbolFlags::ALIAS) {
                self.alias_target_of(found).map_or(SymbolFlags::NONE, |t| self.symbols.get(t).flags)
            } else {
                self.symbols.get(found).flags
            };
            if flags.intersects(meaning) {
                return true;
            }
        }
        false
    }

    /// `getAccessibleSymbolChain`: the symbol itself where a table in scope
    /// holds it, else the shortest chain through an alias in scope and the
    /// exports of what it names.
    fn accessible_chain(&self, s: SymbolId) -> Option<Vec<SymbolId>> {
        let mut visited = FxHashSet::default();
        self.tables_in_scope().into_iter().find_map(|table| self.try_table(table, s, &mut visited))
    }

    /// `trySymbolTable`.
    fn try_table(&self, table: Table, s: SymbolId, visited: &mut FxHashSet<Table>) -> Option<Vec<SymbolId>> {
        if !visited.insert(table) {
            return None;
        }
        let name = self.symbols.get(s).name.clone();
        let direct = self.table_get(table, &name).is_some_and(|found| found == s || self.alias_target_of(found) == Some(s));
        let result = if direct {
            Some(vec![s])
        } else {
            let mut candidates: Vec<Vec<SymbolId>> = Vec::new();
            for alias in self.table_aliases(table) {
                let Some(target) = self.alias_target_of(alias) else { continue };
                if target == s {
                    candidates.push(vec![alias]);
                } else if self.symbols.get(target).exports.is_some()
                    && let Some(rest) = self.try_table(Table::Exports(target), s, visited)
                {
                    let mut chain = vec![alias];
                    chain.extend(rest);
                    candidates.push(chain);
                }
            }
            // `compareSymbolChains`: shorter first, then by declaration
            // order symbol by symbol.
            candidates.into_iter().min_by(|a, b| {
                a.len().cmp(&b.len()).then_with(|| {
                    a.iter().zip(b).map(|(x, y)| self.compare_symbols(Some(*x), Some(*y))).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)
                })
            })
        };
        visited.remove(&table);
        result
    }

    /// The names a symbol is written with from where the type is printed
    /// (`getSymbolChain`): an accessible chain where its first name is not
    /// hidden by another, else the symbol's namespaces' names before its own.
    pub(crate) fn accessible_name(&self, s: SymbolId, meaning: SymbolFlags) -> Option<String> {
        self.generic.print_enclosing?;
        let chain = self.accessible_chain(s)?;
        let first_meaning = if chain.len() == 1 { meaning } else { qualified_left_meaning(meaning) };
        if self.needs_qualification(chain[0], first_meaning) {
            return None;
        }
        Some(chain.iter().map(|c| self.symbols.get(*c).name.as_str()).collect::<Vec<_>>().join("."))
    }

    /// `typeParameterShadowsOtherTypeParameterInScope`: whether a name,
    /// looked up as a type where the type is printed, is another type
    /// parameter.
    pub(crate) fn type_parameter_shadows_other_in_scope(&self, name: &str, tp: TypeId) -> bool {
        let Some((f, start)) = self.generic.print_enclosing else { return false };
        let own = self.ty(tp).symbol;
        let nodes = self.sem(f).nodes();
        let mut child: Option<oxc_syntax::node::NodeId> = None;
        let mut member: Option<oxc_syntax::node::NodeId> = None;
        let mut computed_in: Option<oxc_syntax::node::NodeId> = None;
        let mut location = Some(start);
        while let Some(at) = location {
            let kind = nodes.kind(at);
            // A method is its function in tsc, whose locals hold its type
            // parameters.
            let own_function = match kind {
                AstKind::MethodDefinition(m) => Some(m.value.node_id()),
                AstKind::ObjectProperty(p) if p.method || p.kind != oxc_ast::ast::PropertyKind::Init => Some(p.value.node_id()),
                _ => None,
            };
            if let Some(func) = own_function
                && child.is_none()
                && let Some(scope) = self.created_scopes.get(&f).and_then(|m| m.get(&func)).copied()
                && let Some(found) = self.sem(f).scoping().get_binding(scope, name.into()).map(|b| self.local(f, b))
                && self.symbols.get(found).flags.intersects(SymbolFlags::TYPE)
            {
                let flags = self.symbols.get(found).flags;
                return flags.intersects(SymbolFlags::TYPE_PARAMETER) && Some(found) != own;
            }
            if matches!(nodes.parent_kind(at), AstKind::ClassBody(_)) {
                member = Some(at);
            }
            // A member's computed name does not see its class's type
            // parameters, nor does a static member or the `extends`
            // expression (`resolveNameHelper`).
            let interface_member_computed = match &kind {
                AstKind::TSPropertySignature(p) => p.computed && child.is_some_and(|c| p.key.as_expression().is_some_and(|e| e.node_id() == c)),
                AstKind::TSMethodSignature(m) => m.computed && child.is_some_and(|c| m.key.as_expression().is_some_and(|e| e.node_id() == c)),
                _ => false,
            };
            if interface_member_computed {
                computed_in = Some(nodes.parent_id(nodes.parent_id(at)));
            }
            if let Some(c) = child
                && crate::this_type::is_computed_key_of(&kind, c)
            {
                computed_in = Some(nodes.parent_id(nodes.parent_id(at)));
            }
            let hides_type_parameters = match kind {
                AstKind::Class(class) => {
                    computed_in == Some(at)
                        || child.is_some_and(|c| class.heritage.as_ref().is_some_and(|h| h.expression.node_id() == c))
                        || member.is_some_and(|m| self.is_static_member(f, m))
                }
                AstKind::TSInterfaceDeclaration(_) => computed_in == Some(at),
                _ => false,
            };
            let is_program = matches!(kind, AstKind::Program(_));
            if let Some(scope) = self.created_scopes.get(&f).and_then(|m| m.get(&at)).copied()
                && let Some(found) = self.sem(f).scoping().get_binding(scope, name.into()).map(|b| self.local(f, b))
            {
                let flags = self.symbols.get(found).flags;
                if flags.intersects(SymbolFlags::TYPE) {
                    if flags.intersects(SymbolFlags::TYPE_PARAMETER) && hides_type_parameters {
                        return false;
                    }
                    return flags.intersects(SymbolFlags::TYPE_PARAMETER) && Some(found) != own && !own.is_some_and(|o| self.same_merged_type_parameter(found, o));
                }
            }
            child = Some(at);
            location = if is_program { None } else { Some(nodes.parent_id(at)) };
        }
        false
    }

    fn is_static_member(&self, f: FileId, node: oxc_syntax::node::NodeId) -> bool {
        match self.sem(f).nodes().kind(node) {
            AstKind::MethodDefinition(m) => m.r#static,
            AstKind::PropertyDefinition(p) => p.r#static,
            AstKind::AccessorProperty(p) => p.r#static,
            AstKind::StaticBlock(_) => true,
            _ => false,
        }
    }

    /// Two type parameters of declarations of one class or interface with
    /// one name, which tsc's binder declares as a single member symbol.
    fn same_merged_type_parameter(&self, a: SymbolId, b: SymbolId) -> bool {
        if self.symbols.get(a).name != self.symbols.get(b).name {
            return false;
        }
        let owner = |s: SymbolId| {
            let d = *self.symbols.get(s).declarations.first()?;
            let nodes = self.sem(d.file).nodes();
            let list = nodes.parent_id(d.node);
            let decl = nodes.parent_id(list);
            match nodes.kind(decl) {
                AstKind::TSInterfaceDeclaration(_) | AstKind::Class(_) => self.symbols.declared.get(&crate::symbol::Decl { file: d.file, node: decl }).copied(),
                _ => None,
            }
        };
        matches!((owner(a), owner(b)), (Some(x), Some(y)) if x == y)
    }

    /// The first symbol a name finds walking out from where the type is
    /// printed.
    pub(crate) fn first_symbol_named_at_site(&self, name: &str) -> Option<SymbolId> {
        for scope in self.generic.print_fake_scopes.iter().rev() {
            if let Some((_, s)) = scope.iter().find(|(n, _)| n == name) {
                return Some(*s);
            }
        }
        self.tables_in_scope().into_iter().find_map(|table| self.table_get(table, name))
    }

    /// `IsSymbolAccessible` from where the type is printed, without the
    /// aliases declaration emit would make visible.
    pub(crate) fn is_symbol_accessible(&self, s: SymbolId, meaning: SymbolFlags) -> bool {
        self.generic.print_enclosing.is_none() || self.is_any_symbol_accessible(&[s], s, meaning, 0) == Some(true)
    }

    /// `IsAnySymbolAccessible`.
    fn is_any_symbol_accessible(&self, symbols: &[SymbolId], initial: SymbolId, meaning: SymbolFlags, depth: u32) -> Option<bool> {
        if symbols.is_empty() || depth > 32 {
            return None;
        }
        let mut had_chain = false;
        for &s in symbols {
            if let Some(chain) = self.accessible_chain(s) {
                had_chain = true;
                if self.has_visible_declarations(chain[0]) {
                    return Some(true);
                }
            }
            let sym = self.symbols.get(s);
            let is_module = sym.declarations.iter().any(|d| match self.kind(*d) {
                AstKind::TSExternalModuleDeclaration(_) => true,
                AstKind::Program(_) => self.files[d.file as usize].is_module(),
                _ => false,
            });
            if is_module {
                return Some(true);
            }
            let next = if s == initial { qualified_left_meaning(meaning) } else { meaning };
            let containers: Vec<SymbolId> = sym.parent.into_iter().collect();
            if let Some(r) = self.is_any_symbol_accessible(&containers, initial, next, depth + 1) {
                return Some(r);
            }
        }
        had_chain.then_some(false)
    }

    /// `hasVisibleDeclarations`, where an unexported statement whose
    /// container is visible counts, as declaration emit would paint it.
    fn has_visible_declarations(&self, s: SymbolId) -> bool {
        self.symbols.get(s).declarations.iter().all(|d| {
            if self.is_declaration_visible(*d) {
                return true;
            }
            let nodes = self.sem(d.file).nodes();
            let parent = nodes.parent_id(d.node);
            let at = |node| Decl { file: d.file, node };
            match self.kind(*d) {
                AstKind::ImportSpecifier(_) | AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
                    let import = nodes.ancestor_ids(d.node).find(|a| matches!(nodes.kind(*a), AstKind::ImportDeclaration(_)));
                    import.is_some_and(|i| self.is_declaration_visible(at(nodes.parent_id(i))))
                }
                AstKind::VariableDeclarator(_) => {
                    let statement = parent;
                    !matches!(nodes.kind(nodes.parent_id(statement)), AstKind::ExportNamedDeclaration(_))
                        && self.is_declaration_visible(at(nodes.parent_id(statement)))
                }
                AstKind::TSImportEqualsDeclaration(_)
                | AstKind::Class(_)
                | AstKind::Function(_)
                | AstKind::TSNamespaceDeclaration(_)
                | AstKind::TSTypeAliasDeclaration(_)
                | AstKind::TSInterfaceDeclaration(_)
                | AstKind::TSEnumDeclaration(_) => !self.has_export_parent(at(d.node)) && self.is_declaration_visible(at(parent)),
                _ => false,
            }
        })
    }

    fn has_export_parent(&self, d: Decl) -> bool {
        let nodes = self.sem(d.file).nodes();
        let mut node = d.node;
        if let AstKind::VariableDeclarator(_) = nodes.kind(node) {
            node = nodes.parent_id(node);
        }
        matches!(nodes.kind(nodes.parent_id(node)), AstKind::ExportNamedDeclaration(_) | AstKind::ExportDefaultDeclaration(_))
    }

    /// `isDeclarationVisible`.
    fn is_declaration_visible(&self, d: Decl) -> bool {
        let nodes = self.sem(d.file).nodes();
        let parent = |node| Decl { file: d.file, node: nodes.parent_id(node) };
        match self.kind(d) {
            AstKind::VariableDeclarator(_)
            | AstKind::TSNamespaceDeclaration(_)
            | AstKind::TSExternalModuleDeclaration(_)
            | AstKind::TSGlobalDeclaration(_)
            | AstKind::Class(_)
            | AstKind::TSInterfaceDeclaration(_)
            | AstKind::TSTypeAliasDeclaration(_)
            | AstKind::Function(_)
            | AstKind::TSEnumDeclaration(_)
            | AstKind::TSImportEqualsDeclaration(_) => {
                if let AstKind::VariableDeclarator(v) = self.kind(d) {
                    let empty = match &v.id {
                        oxc_ast::ast::BindingPattern::ObjectPattern(o) => o.properties.is_empty() && o.rest.is_none(),
                        oxc_ast::ast::BindingPattern::ArrayPattern(a) => a.elements.is_empty() && a.rest.is_none(),
                        _ => false,
                    };
                    if empty {
                        return false;
                    }
                }
                if matches!(self.kind(d), AstKind::TSGlobalDeclaration(_))
                    || matches!(self.kind(d), AstKind::TSExternalModuleDeclaration(_) if self.files[d.file as usize].is_module())
                {
                    return true;
                }
                let container = self.declaration_container(d);
                // `namespace A.B` exports `B` from `A`.
                let dotted = matches!(self.kind(d), AstKind::TSNamespaceDeclaration(_)) && matches!(self.kind(container), AstKind::TSNamespaceDeclaration(_));
                let ambient_member = !matches!(self.kind(d), AstKind::TSImportEqualsDeclaration(_))
                    && !matches!(self.kind(container), AstKind::Program(_))
                    && self.is_ambient_declaration(container);
                if !self.has_export_parent(d) && !dotted && !ambient_member {
                    return matches!(self.kind(container), AstKind::Program(_)) && !self.files[d.file as usize].is_module();
                }
                self.is_declaration_visible(container)
            }
            AstKind::PropertyDefinition(p) => p.accessibility.is_none_or(|a| a == oxc_ast::ast::TSAccessibility::Public) && self.is_declaration_visible(parent(d.node)),
            AstKind::MethodDefinition(m) => m.accessibility.is_none_or(|a| a == oxc_ast::ast::TSAccessibility::Public) && self.is_declaration_visible(parent(d.node)),
            AstKind::AccessorProperty(p) => p.accessibility.is_none_or(|a| a == oxc_ast::ast::TSAccessibility::Public) && self.is_declaration_visible(parent(d.node)),
            AstKind::TSPropertySignature(_)
            | AstKind::TSMethodSignature(_)
            | AstKind::ClassBody(_)
            | AstKind::TSInterfaceBody(_)
            | AstKind::TSConstructSignatureDeclaration(_)
            | AstKind::TSCallSignatureDeclaration(_)
            | AstKind::TSIndexSignature(_)
            | AstKind::FormalParameter(_)
            | AstKind::FormalParameters(_)
            | AstKind::TSModuleBlock(_)
            | AstKind::TSFunctionType(_)
            | AstKind::TSConstructorType(_)
            | AstKind::TSTypeLiteral(_)
            | AstKind::TSTypeReference(_)
            | AstKind::TSArrayType(_)
            | AstKind::TSTupleType(_)
            | AstKind::TSUnionType(_)
            | AstKind::TSIntersectionType(_)
            | AstKind::TSParenthesizedType(_)
            | AstKind::TSNamedTupleMember(_)
            | AstKind::TSTypeAnnotation(_)
            | AstKind::ExportNamedDeclaration(_)
            | AstKind::ExportDefaultDeclaration(_) => self.is_declaration_visible(parent(d.node)),
            AstKind::TSTypeParameter(_) | AstKind::Program(_) => true,
            _ => false,
        }
    }

    /// `getDeclarationContainer`: what holds the statement declaring `d`,
    /// an `export` around it being part of the statement.
    fn declaration_container(&self, d: Decl) -> Decl {
        let nodes = self.sem(d.file).nodes();
        let mut node = d.node;
        while matches!(
            nodes.kind(node),
            AstKind::VariableDeclarator(_) | AstKind::ImportSpecifier(_) | AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_)
        ) {
            node = nodes.parent_id(node);
        }
        let mut container = nodes.parent_id(node);
        if matches!(nodes.kind(container), AstKind::ExportNamedDeclaration(_) | AstKind::ExportDefaultDeclaration(_)) {
            container = nodes.parent_id(container);
        }
        Decl { file: d.file, node: container }
    }
}

/// `getQualifiedLeftMeaning`.
pub(crate) fn qualified_left_meaning(meaning: SymbolFlags) -> SymbolFlags {
    if meaning == SymbolFlags::VALUE { SymbolFlags::VALUE } else { SymbolFlags::NAMESPACE }
}
