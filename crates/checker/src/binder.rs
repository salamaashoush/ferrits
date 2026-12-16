//! The symbols `binder.go` makes, over the scoping oxc already built.
//!
//! oxc's semantic pass is `tsc`'s binder for locals: the same flags, the same
//! exclusions and the same hoisting, and it resolves every reference. What it
//! does not make is everything that is not a binding: the members of a class,
//! an interface, a type or object literal, the exports of a module, the
//! members of an enum, and the one global table every script file declares
//! into. Those are made here, so a symbol is `tsc`'s whatever made it.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_syntax::symbol::SymbolFlags as OxcFlags;
use rustc_hash::FxHashMap;

use crate::symbol::{Decl, FileId, Symbol, SymbolFlags, SymbolId, SymbolTable, internal};

/// One file the checker reads.
pub struct SourceFile<'a> {
    pub name: String,
    pub program: &'a Program<'a>,
    pub semantic: &'a Semantic<'a>,
    /// What the compiler adds to this file's own node numbers to make the
    /// program-wide ids its syntax carries (`Unit::node_base`).
    pub node_base: usize,
    /// `moduleDetection: force`: a module whatever it holds, the way every
    /// file a program runs as ECMAScript is.
    pub force_module: bool,
}

impl<'a> SourceFile<'a> {
    /// The file's `Semantic` under the program's node numbering.
    pub fn sem(&self) -> crate::nodes::FileSemantic<'a> {
        crate::nodes::FileSemantic::new(self.semantic, self.node_base)
    }

    /// A file with an `import` or an `export` is a module, and its top level
    /// is its own; any other declares into the global scope.
    pub fn is_module(&self) -> bool {
        if self.force_module {
            return true;
        }
        self.program.body.iter().any(|s| {
            matches!(
                s,
                Statement::ImportDeclaration(_)
                    | Statement::ExportAllDeclaration(_)
                    | Statement::ExportDefaultDeclaration(_)
                    | Statement::ExportDeclaration(_)
                    | Statement::ExportNamedDeclaration(_)
                    | Statement::ExportFromDeclaration(_)
                    | Statement::TSExportAssignment(_)
                    | Statement::TSNamespaceExportDeclaration(_)
            )
        })
    }
}

/// Every symbol of the program and the tables they live in.
#[derive(Default)]
pub struct Symbols {
    pub symbols: Vec<Symbol>,
    /// Per file, the checker's symbol for each of oxc's, by oxc's index.
    pub locals: Vec<Vec<SymbolId>>,
    /// What every script file declared at its top level, merged by name.
    pub globals: SymbolTable,
    /// Per file, the symbol of a module file, holding its exports.
    pub file_symbols: Vec<Option<SymbolId>>,
    /// The other way: the file a module's symbol is. Asked of every object
    /// a view is made of, where a scan of every file was most of a view.
    pub symbol_files: FxHashMap<SymbolId, FileId>,
    /// The symbol a declaration made where it is not a binding: a member, a
    /// signature, an anonymous type or object literal.
    pub declared: FxHashMap<Decl, SymbolId>,
    /// Members whose name is computed, by owner: what the checker late
    /// binds once the name's type is known. Each carries the flags it
    /// would have been declared with and whether it is static.
    pub late_members: FxHashMap<SymbolId, Vec<(Decl, SymbolFlags, bool)>>,
    /// `declare module "x" { ... }` in a global script, by name, every block
    /// of one name merged into one module symbol.
    pub ambient_modules: FxHashMap<String, SymbolId>,
    /// `export * from "x"`: the module symbol, the file the specifier is
    /// read in, and the specifier, which the checker resolves.
    pub export_stars: Vec<(SymbolId, FileId, String)>,
    /// `declare module "x" { ... }` in a module file, which augments the
    /// module the specifier names: the file, the specifier, and what the
    /// block declares, merged once modules resolve.
    pub augmentations: Vec<(FileId, String, Vec<SymbolId>)>,
}

impl Symbols {
    /// `mergeSymbol`: `source`'s declarations, flags and tables become
    /// `target`'s, and every declaration that named `source` names `target`.
    pub(crate) fn merge_symbol(&mut self, target: SymbolId, source: SymbolId) {
        let src = self.get(source).clone();
        for d in &src.declarations {
            self.declared.insert(*d, target);
        }
        let t = self.get_mut(target);
        t.flags |= src.flags;
        t.declarations.extend(src.declarations.iter().copied());
        if t.value_declaration.is_none() {
            t.value_declaration = src.value_declaration;
        }
        for (table, from) in [(&mut t.members, src.members), (&mut t.exports, src.exports)] {
            if let Some(from) = from {
                let into = table.get_or_insert_with(Default::default);
                for (name, s) in from {
                    into.entry(name).or_insert(s);
                }
            }
        }
    }

    pub fn get(&self, id: SymbolId) -> &Symbol {
        &self.symbols[id.0 as usize]
    }

    pub fn get_mut(&mut self, id: SymbolId) -> &mut Symbol {
        &mut self.symbols[id.0 as usize]
    }

    pub fn add(&mut self, symbol: Symbol) -> SymbolId {
        let id = SymbolId(self.symbols.len() as u32);
        self.symbols.push(symbol);
        id
    }

    /// `declareSymbol` into a member or export table: the existing symbol of
    /// that name where the two may merge, a fresh one otherwise.
    fn declare_in(&mut self, owner: SymbolId, exports: bool, name: &str, decl: Decl, flags: SymbolFlags) -> SymbolId {
        let table = {
            let owner = self.get(owner);
            if exports { owner.exports.as_ref() } else { owner.members.as_ref() }
        };
        let existing = table.and_then(|t| t.get(name)).copied();
        let id = match existing {
            Some(id) if !self.get(id).flags.intersects(crate::symbol::excludes(flags)) => id,
            _ => {
                let id = self.add(Symbol::new(SymbolFlags::NONE, name));
                self.get_mut(id).parent = Some(owner);
                let owner = self.get_mut(owner);
                let table = if exports { owner.exports.get_or_insert_default() } else { owner.members.get_or_insert_default() };
                table.insert(name.to_string(), id);
                id
            }
        };
        self.get_mut(id).add_declaration(decl, flags);
        self.declared.insert(decl, id);
        id
    }
}

/// The checker's flags for a binding oxc made.
fn translate(f: OxcFlags) -> SymbolFlags {
    let mut out = SymbolFlags::NONE;
    let pairs = [
        (OxcFlags::FunctionScopedVariable, SymbolFlags::FUNCTION_SCOPED_VARIABLE),
        (OxcFlags::CatchVariable, SymbolFlags::FUNCTION_SCOPED_VARIABLE),
        (OxcFlags::BlockScopedVariable, SymbolFlags::BLOCK_SCOPED_VARIABLE),
        (OxcFlags::Class, SymbolFlags::CLASS),
        (OxcFlags::Function, SymbolFlags::FUNCTION),
        (OxcFlags::Import, SymbolFlags::ALIAS),
        (OxcFlags::TypeImport, SymbolFlags::ALIAS),
        (OxcFlags::TypeAlias, SymbolFlags::TYPE_ALIAS),
        (OxcFlags::Interface, SymbolFlags::INTERFACE),
        (OxcFlags::RegularEnum, SymbolFlags::REGULAR_ENUM),
        (OxcFlags::ConstEnum, SymbolFlags::CONST_ENUM),
        (OxcFlags::EnumMember, SymbolFlags::ENUM_MEMBER),
        (OxcFlags::TypeParameter, SymbolFlags::TYPE_PARAMETER),
        (OxcFlags::NamespaceModule, SymbolFlags::NAMESPACE_MODULE),
        (OxcFlags::ValueModule, SymbolFlags::VALUE_MODULE),
    ];
    for (from, to) in pairs {
        if f.contains(from) {
            out |= to;
        }
    }
    out
}

/// The flags one declaration node gives the symbol it declares.
fn declaration_flags(kind: &AstKind<'_>, binding: SymbolFlags) -> SymbolFlags {
    match kind {
        AstKind::Class(_) => SymbolFlags::CLASS,
        AstKind::Function(_) => SymbolFlags::FUNCTION,
        // An import merged with a variable of its name is only the alias:
        // the variable is the value declaration.
        AstKind::TSImportEqualsDeclaration(_) | AstKind::ImportSpecifier(_) | AstKind::ImportDefaultSpecifier(_) | AstKind::ImportNamespaceSpecifier(_) => {
            SymbolFlags::ALIAS
        }
        AstKind::VariableDeclarator(_) => binding.without(SymbolFlags::ALIAS | SymbolFlags::TYPE_PARAMETER | SymbolFlags::INTERFACE | SymbolFlags::TYPE_ALIAS),
        AstKind::TSInterfaceDeclaration(_) => SymbolFlags::INTERFACE,
        AstKind::TSTypeAliasDeclaration(_) => SymbolFlags::TYPE_ALIAS,
        AstKind::TSEnumDeclaration(e) if e.r#const => SymbolFlags::CONST_ENUM,
        AstKind::TSEnumDeclaration(_) => SymbolFlags::REGULAR_ENUM,
        AstKind::TSNamespaceDeclaration(_) => binding & SymbolFlags::MODULE,
        AstKind::TSTypeParameter(_) => SymbolFlags::TYPE_PARAMETER,
        // A binding oxc merged with a type of its name takes only its own
        // meaning from it, so the type's declaration is never the value's.
        _ => binding.without(SymbolFlags::TYPE_PARAMETER | SymbolFlags::INTERFACE | SymbolFlags::TYPE_ALIAS),
    }
}

pub fn bind(files: &[SourceFile<'_>]) -> Symbols {
    let mut s = Symbols::default();
    for (i, file) in files.iter().enumerate() {
        bind_locals(&mut s, i as FileId, file);
    }
    for (i, file) in files.iter().enumerate() {
        let mut members = Members { s: &mut s, file: i as FileId, ambient_file: file.name.ends_with(".d.ts"), expandos: Vec::new() };
        oxc_ast_visit::Visit::visit_program(&mut members, file.program);
        let expandos = std::mem::take(&mut members.expandos);
        bind_expandos(&mut s, i as FileId, file, expandos);
        bind_exports(&mut s, i as FileId, file);
    }
    s
}

/// One checker symbol per oxc binding. A script file's top-level ones merge
/// into the globals by name, which is how `interface Array<T>` in eleven lib
/// files is one interface.
fn bind_locals(s: &mut Symbols, file: FileId, f: &SourceFile<'_>) {
    let scoping = f.sem().scoping();
    let nodes = f.sem().nodes();
    let root = scoping.root_scope_id();
    let global = !f.is_module();
    let mut map = Vec::with_capacity(scoping.symbols_len());
    for id in scoping.symbol_ids() {
        let name = scoping.symbol_name(id);
        let binding = translate(scoping.symbol_flags(id));
        // A `declare global { }` block declares into the globals as a
        // script's top level does.
        let scope = scoping.symbol_scope_id(id);
        let at_top = scope == root || matches!(nodes.kind(f.sem().scope_node(scope)), AstKind::TSGlobalDeclaration(_));
        let into_globals = at_top && (global || scope != root);
        let existing = if into_globals { s.globals.get(name).copied() } else { None };
        let sid = match existing {
            Some(g) => g,
            None => {
                let sid = s.add(Symbol::new(SymbolFlags::NONE, name));
                if into_globals {
                    s.globals.insert(name.to_string(), sid);
                }
                sid
            }
        };
        for node in f.sem().symbol_declarations(id) {
            let kind = nodes.kind(node);
            let flags = declaration_flags(&kind, binding);
            let decl = Decl { file, node };
            s.get_mut(sid).add_declaration(decl, if flags.is_empty() { binding } else { flags });
            // A destructured parameter, rest or not, declares each name in
            // its pattern, and is itself the declaration of the parameter, not
            // of any of them.
            let destructured = match &kind {
                AstKind::FormalParameter(p) => p.pattern.get_binding_identifier().is_none(),
                AstKind::FormalParameterRest(r) => r.rest.argument.get_binding_identifier().is_none(),
                _ => false,
            };
            if !destructured {
                s.declared.insert(decl, sid);
            }
        }
        map.push(sid);
    }
    if s.locals.len() <= file as usize {
        s.locals.resize_with(file as usize + 1, Vec::new);
    }
    s.locals[file as usize] = map;
}

/// `bindDeferredExpandoAssignment`: `f.x = ...` where `f` is a function
/// declaration declares `x` on it, unless a declaration that is not such an
/// assignment already has the name.
fn bind_expandos(s: &mut Symbols, file: FileId, f: &SourceFile<'_>, expandos: Vec<(oxc_syntax::node::NodeId, oxc_syntax::reference::ReferenceId, String)>) {
    let scoping = f.sem().scoping();
    let nodes = f.sem().nodes();
    for (node, reference, name) in expandos {
        let Some(oxc_symbol) = scoping.get_reference(reference).symbol_id() else { continue };
        let target = s.locals[file as usize][oxc_symbol.index()];
        let Some(d) = s.get(target).value_declaration else { continue };
        if d.file != file {
            continue;
        }
        // `getInitializerSymbol`: a function declaration, or a `const`
        // initialised with a function expression, whose symbol takes it.
        let target = match nodes.kind(d.node) {
            AstKind::Function(func) if func.is_declaration() => target,
            AstKind::VariableDeclarator(v) if matches!(nodes.parent_kind(d.node), AstKind::VariableDeclaration(list) if list.kind == VariableDeclarationKind::Const) => {
                let init = match v.init.as_ref().map(|e| e.without_parentheses()) {
                    Some(Expression::FunctionExpression(func)) => func.node_id(),
                    Some(Expression::ArrowFunctionExpression(a)) => a.node_id(),
                    _ => continue,
                };
                let decl = Decl { file, node: init };
                match s.declared.get(&decl) {
                    Some(id) => *id,
                    None => {
                        let id = s.add(Symbol::new(SymbolFlags::NONE, internal::FUNCTION));
                        s.get_mut(id).add_declaration(decl, SymbolFlags::FUNCTION);
                        s.declared.insert(decl, id);
                        id
                    }
                }
            }
            _ => continue,
        };
        let existing = s.get(target).exports.as_ref().and_then(|e| e.get(&name)).copied();
        if existing.is_some_and(|e| !s.get(e).flags.intersects(SymbolFlags::ASSIGNMENT)) {
            continue;
        }
        s.declare_in(target, true, &name, Decl { file, node }, SymbolFlags::PROPERTY | SymbolFlags::ASSIGNMENT);
    }
}

/// A module file's exports, each the local it names: `export const x` is the
/// local `x`, `export { a as b }` is `a` under `b`, and a re-export is an
/// alias of what the other module exports. A global script's
/// `declare module "x" { }` is a module of that name, every block of it one
/// symbol.
fn bind_exports(s: &mut Symbols, file: FileId, f: &SourceFile<'_>) {
    if s.file_symbols.len() <= file as usize {
        s.file_symbols.resize(file as usize + 1, None);
    }
    if !f.is_module() {
        for stmt in &f.program.body {
            let Statement::TSExternalModuleDeclaration(m) = stmt else { continue };
            let Some(body) = &m.body else { continue };
            let name = m.id.value.to_string();
            let module = match s.ambient_modules.get(&name) {
                Some(id) => *id,
                None => {
                    let id = s.add(Symbol::new(SymbolFlags::VALUE_MODULE | SymbolFlags::NAMESPACE_MODULE, format!("\"{name}\"")));
                    s.get_mut(id).exports = Some(SymbolTable::default());
                    s.ambient_modules.insert(name, id);
                    id
                }
            };
            s.get_mut(module).add_declaration(Decl { file, node: m.node_id() }, SymbolFlags::VALUE_MODULE);
            // `setExportContextFlag`: a block with no export declaration of
            // its own exports everything it declares.
            let implicit = !body.body.iter().any(|st| {
                matches!(
                    st,
                    Statement::ExportNamedDeclaration(_)
                        | Statement::ExportAllDeclaration(_)
                        | Statement::ExportFromDeclaration(_)
                        | Statement::ExportDefaultDeclaration(_)
                        | Statement::TSExportAssignment(_)
                )
            });
            bind_module_statements(s, file, f, module, &body.body, implicit);
        }
        return;
    }
    for stmt in &f.program.body {
        let Statement::TSExternalModuleDeclaration(m) = stmt else { continue };
        let Some(body) = &m.body else { continue };
        let declared = body.body.iter().filter_map(|st| {
            let d = match st {
                Statement::TSInterfaceDeclaration(d) => d,
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::TSInterfaceDeclaration(d) => d,
                    _ => return None,
                },
                _ => return None,
            };
            Some(s.locals[file as usize][d.id.symbol_id.get()?.index()])
        });
        let declared: Vec<SymbolId> = declared.collect();
        s.augmentations.push((file, m.id.value.to_string(), declared));
    }
    let module = s.add(Symbol::new(SymbolFlags::VALUE_MODULE, format!("\"{}\"", f.name)));
    s.get_mut(module).exports = Some(SymbolTable::default());
    s.file_symbols[file as usize] = Some(module);
    s.symbol_files.insert(module, file);
    bind_module_statements(s, file, f, module, &f.program.body, false);
}

/// What one module body exports into `module`, the declarations it writes
/// unmarked too where `implicit` says the body is an ambient module's.
fn bind_module_statements(s: &mut Symbols, file: FileId, f: &SourceFile<'_>, module: SymbolId, body: &[Statement<'_>], implicit: bool) {
    let scoping = f.sem().scoping();
    let local_of = |s: &Symbols, id: &BindingIdentifier<'_>| -> Option<SymbolId> {
        Some(s.locals[file as usize][id.symbol_id.get()?.index()])
    };
    let referenced = |s: &Symbols, r: &IdentifierReference<'_>| -> Option<SymbolId> {
        let sym = scoping.get_reference(r.reference_id.get()?).symbol_id()?;
        Some(s.locals[file as usize][sym.index()])
    };
    let put = |s: &mut Symbols, name: &str, id: SymbolId| {
        if let Some(table) = s.get_mut(module).exports.as_mut() {
            table.insert(name.to_string(), id);
        }
    };
    // A re-export is an alias whose declaration says what it re-exports.
    let alias = |s: &mut Symbols, name: &str, node: oxc_syntax::node::NodeId| -> SymbolId {
        let id = s.add(Symbol::new(SymbolFlags::NONE, name));
        let decl = Decl { file, node };
        s.get_mut(id).add_declaration(decl, SymbolFlags::ALIAS);
        s.get_mut(id).parent = Some(module);
        s.declared.insert(decl, id);
        id
    };
    for stmt in body {
        match stmt {
            Statement::ExportDeclaration(e) => {
                for id in declared_bindings(&e.declaration) {
                    if let Some(sym) = local_of(s, id) {
                        put(s, id.name.as_str(), sym);
                    }
                }
            }
            Statement::ExportNamedDeclaration(e) => {
                for spec in &e.specifiers {
                    let ModuleExportName::IdentifierReference(r) = &spec.local else { continue };
                    let name = spec.exported.name().to_string();
                    match referenced(s, r) {
                        Some(sym) if s.get(sym).name == name => put(s, &name, sym),
                        // Either a renamed local export (`export { A as B }`),
                        // whose exported symbol must carry the exported name
                        // `B`, or a name the module's own scope does not bind
                        // (such as a global declared in a declaration file's
                        // `global` block, e.g. `node:buffer`'s `Buffer`).
                        _ => {
                            let id = alias(s, &name, spec.node_id());
                            put(s, &name, id);
                        }
                    }
                }
            }
            Statement::ExportFromDeclaration(e) => {
                for spec in &e.specifiers {
                    let name = spec.exported.name().to_string();
                    let id = alias(s, &name, spec.node_id());
                    put(s, &name, id);
                }
            }
            Statement::ExportAllDeclaration(e) => match &e.exported {
                Some(exported) => {
                    let name = exported.name().to_string();
                    let id = alias(s, &name, e.node_id());
                    put(s, &name, id);
                }
                None => s.export_stars.push((module, file, e.source.value.to_string())),
            },
            Statement::ExportDefaultDeclaration(e) => {
                let named = match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.id.as_ref().and_then(|i| local_of(s, i)),
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => c.id.as_ref().and_then(|i| local_of(s, i)),
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(i) => local_of(s, &i.id),
                    ExportDefaultDeclarationKind::Identifier(i) => referenced(s, i),
                    _ => None,
                };
                if let Some(id) = named {
                    put(s, internal::DEFAULT, id);
                }
            }
            // `export = x`: the module is what `x` is.
            Statement::TSExportAssignment(e) => {
                let id = alias(s, internal::EXPORT_EQUALS, e.node_id());
                put(s, internal::EXPORT_EQUALS, id);
            }
            other if implicit => {
                if let Some(d) = other.as_declaration() {
                    for id in declared_bindings(d) {
                        if let Some(sym) = local_of(s, id) {
                            put(s, id.name.as_str(), sym);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The bindings a declaration makes, which an `export` exports.
fn declared_bindings<'x>(d: &'x Declaration<'x>) -> Vec<&'x BindingIdentifier<'x>> {
    match d {
        Declaration::VariableDeclaration(v) => v.declarations.iter().flat_map(|d| d.id.get_binding_identifiers()).collect(),
        Declaration::FunctionDeclaration(f) => f.id.iter().collect(),
        Declaration::ClassDeclaration(c) => c.id.iter().collect(),
        Declaration::TSTypeAliasDeclaration(t) => vec![&t.id],
        Declaration::TSInterfaceDeclaration(i) => vec![&i.id],
        Declaration::TSEnumDeclaration(e) => vec![&e.id],
        Declaration::TSNamespaceDeclaration(m) => vec![&m.id],
        Declaration::TSImportEqualsDeclaration(i) => vec![&i.id],
        _ => Vec::new(),
    }
}

/// The name a member declares, or the internal one a signature is filed
/// under (`getDeclarationName`).
pub fn property_key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(i) => Some(i.name.to_string()),
        PropertyKey::StringLiteral(s) => Some(s.value.to_string()),
        PropertyKey::NumericLiteral(n) => Some(number_name(n.value)),
        PropertyKey::PrivateIdentifier(p) => Some(format!("#{}", p.name)),
        _ => None,
    }
}

/// A numeric property name as JavaScript spells it.
pub fn number_name(v: f64) -> String {
    crate::jsnum::number_to_string(v)
}

/// The walk that files members under their owners.
struct Members<'s> {
    s: &'s mut Symbols,
    file: FileId,
    /// A declaration file, where every namespace is ambient.
    ambient_file: bool,
    /// `fn.prop = value` statements, bound once the file's other
    /// declarations are (`bindDeferredExpandoAssignments`): the assignment,
    /// the reference to what it assigns a property of, and the name.
    expandos: Vec<(oxc_syntax::node::NodeId, oxc_syntax::reference::ReferenceId, String)>,
}

impl<'a> Members<'_> {
    fn decl(&self, node: oxc_syntax::node::NodeId) -> Decl {
        Decl { file: self.file, node }
    }

    /// The symbol a class, interface, enum or namespace declared, which oxc
    /// made as a binding.
    fn owner_of(&self, node: oxc_syntax::node::NodeId) -> Option<SymbolId> {
        self.s.declared.get(&self.decl(node)).copied()
    }

    /// An anonymous symbol for a type or object literal, keyed by its node.
    fn anonymous(&mut self, node: oxc_syntax::node::NodeId, name: &str, flags: SymbolFlags) -> SymbolId {
        let decl = self.decl(node);
        if let Some(id) = self.s.declared.get(&decl) {
            return *id;
        }
        let id = self.s.add(Symbol::new(SymbolFlags::NONE, name));
        self.s.get_mut(id).add_declaration(decl, flags);
        self.s.declared.insert(decl, id);
        id
    }

    fn late(&mut self, owner: SymbolId, node: oxc_syntax::node::NodeId, flags: SymbolFlags, is_static: bool) {
        let decl = self.decl(node);
        self.s.late_members.entry(owner).or_default().push((decl, flags, is_static));
    }

    fn signature_member(&mut self, owner: SymbolId, sig: &TSSignature<'a>) {
        match sig {
            TSSignature::TSPropertySignature(p) => {
                let flags = if p.optional { SymbolFlags::PROPERTY | SymbolFlags::OPTIONAL } else { SymbolFlags::PROPERTY };
                match property_key_name(&p.key) {
                    Some(name) => {
                        self.s.declare_in(owner, false, &name, self.decl(p.node_id()), flags);
                    }
                    None => self.late(owner, p.node_id(), flags, false),
                }
            }
            TSSignature::TSMethodSignature(m) => {
                if let Some(name) = property_key_name(&m.key) {
                    let flags = match m.kind {
                        TSMethodSignatureKind::Get => SymbolFlags::GET_ACCESSOR,
                        TSMethodSignatureKind::Set => SymbolFlags::SET_ACCESSOR,
                        TSMethodSignatureKind::Method => SymbolFlags::METHOD,
                    };
                    let flags = if m.optional { flags | SymbolFlags::OPTIONAL } else { flags };
                    self.s.declare_in(owner, false, &name, self.decl(m.node_id()), flags);
                } else {
                    let flags = match m.kind {
                        TSMethodSignatureKind::Get => SymbolFlags::GET_ACCESSOR,
                        TSMethodSignatureKind::Set => SymbolFlags::SET_ACCESSOR,
                        TSMethodSignatureKind::Method => SymbolFlags::METHOD,
                    };
                    let flags = if m.optional { flags | SymbolFlags::OPTIONAL } else { flags };
                    self.late(owner, m.node_id(), flags, false);
                }
            }
            TSSignature::TSCallSignatureDeclaration(c) => {
                self.s.declare_in(owner, false, internal::CALL, self.decl(c.node_id()), SymbolFlags::SIGNATURE);
            }
            TSSignature::TSConstructSignatureDeclaration(c) => {
                self.s.declare_in(owner, false, internal::NEW, self.decl(c.node_id()), SymbolFlags::SIGNATURE);
            }
            TSSignature::TSIndexSignature(i) => {
                self.s.declare_in(owner, false, internal::INDEX, self.decl(i.node_id()), SymbolFlags::SIGNATURE);
            }
        }
    }
}

impl<'a> oxc_ast_visit::Visit<'a> for Members<'_> {
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        // `getAssignmentDeclarationKind`'s property assignment: a name or a
        // literal element of a plain name.
        if it.operator == oxc_syntax::operator::AssignmentOperator::Assign {
            let target = match &it.left {
                AssignmentTarget::StaticMemberExpression(m) => match &m.object {
                    Expression::Identifier(id) => Some((id, m.property.name.to_string())),
                    _ => None,
                },
                AssignmentTarget::ComputedMemberExpression(m) => match (&m.object, &m.expression) {
                    (Expression::Identifier(id), Expression::StringLiteral(l)) => Some((id, l.value.to_string())),
                    (Expression::Identifier(id), Expression::NumericLiteral(n)) => Some((id, number_name(n.value))),
                    _ => None,
                },
                _ => None,
            };
            if let Some((id, name)) = target
                && let Some(r) = id.reference_id.get()
            {
                self.expandos.push((it.node_id(), r, name));
            }
        }
        oxc_ast_visit::walk::walk_assignment_expression(self, it);
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        if let Some(owner) = self.owner_of(it.node_id()) {
            for sig in &it.body.body {
                self.signature_member(owner, sig);
            }
        }
        oxc_ast_visit::walk::walk_ts_interface_declaration(self, it);
    }

    fn visit_ts_type_literal(&mut self, it: &TSTypeLiteral<'a>) {
        let owner = self.anonymous(it.node_id(), internal::TYPE, SymbolFlags::TYPE_LITERAL);
        for sig in &it.members {
            self.signature_member(owner, sig);
        }
        oxc_ast_visit::walk::walk_ts_type_literal(self, it);
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        let owner = self.anonymous(it.node_id(), internal::OBJECT, SymbolFlags::OBJECT_LITERAL);
        for p in &it.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = p
                && let Some(name) = property_key_name(&p.key)
            {
                let flags = match p.kind {
                    PropertyKind::Get => SymbolFlags::GET_ACCESSOR,
                    PropertyKind::Set => SymbolFlags::SET_ACCESSOR,
                    PropertyKind::Init if p.method => SymbolFlags::METHOD,
                    PropertyKind::Init => SymbolFlags::PROPERTY,
                };
                self.s.declare_in(owner, false, &name, self.decl(p.node_id()), flags);
            }
        }
        oxc_ast_visit::walk::walk_object_expression(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let owner = match self.owner_of(it.node_id()) {
            Some(o) => o,
            None => self.anonymous(it.node_id(), internal::CLASS, SymbolFlags::CLASS),
        };
        // `bindClassLikeDeclaration`: every class has a `prototype`.
        let has_prototype = self.s.get(owner).exports.as_ref().is_some_and(|e| e.contains_key("prototype"));
        if !has_prototype {
            let id = self.s.add(Symbol::new(SymbolFlags::PROPERTY | SymbolFlags::PROTOTYPE, "prototype"));
            self.s.get_mut(id).parent = Some(owner);
            self.s.get_mut(owner).exports.get_or_insert_default().insert("prototype".to_string(), id);
        }
        for el in &it.body.body {
            let (name, node, flags, is_static) = match el {
                ClassElement::PropertyDefinition(p) => {
                    let flags = if p.optional { SymbolFlags::PROPERTY | SymbolFlags::OPTIONAL } else { SymbolFlags::PROPERTY };
                    (property_key_name(&p.key), p.node_id(), flags, p.r#static)
                }
                ClassElement::AccessorProperty(p) => (property_key_name(&p.key), p.node_id(), SymbolFlags::PROPERTY, p.r#static),
                ClassElement::MethodDefinition(m) => {
                    let flags = match m.kind {
                        MethodDefinitionKind::Constructor => SymbolFlags::CONSTRUCTOR,
                        MethodDefinitionKind::Get => SymbolFlags::GET_ACCESSOR,
                        MethodDefinitionKind::Set => SymbolFlags::SET_ACCESSOR,
                        MethodDefinitionKind::Method => SymbolFlags::METHOD,
                    };
                    let flags = if m.optional { flags | SymbolFlags::OPTIONAL } else { flags };
                    let name = if m.kind == MethodDefinitionKind::Constructor { Some(internal::CONSTRUCTOR.to_string()) } else { property_key_name(&m.key) };
                    (name, m.node_id(), flags, m.r#static)
                }
                ClassElement::TSIndexSignature(i) => (Some(internal::INDEX.to_string()), i.node_id(), SymbolFlags::SIGNATURE, i.r#static),
                ClassElement::StaticBlock(_) => continue,
            };
            let Some(name) = name else {
                self.late(owner, node, flags, is_static);
                continue;
            };
            self.s.declare_in(owner, is_static || flags == SymbolFlags::CONSTRUCTOR, &name, self.decl(node), flags);
            // A parameter property is a member too.
            if let ClassElement::MethodDefinition(m) = el
                && m.kind == MethodDefinitionKind::Constructor
            {
                for p in &m.value.params.items {
                    if p.has_modifier()
                        && let BindingPattern::BindingIdentifier(id) = &p.pattern
                    {
                        self.s.declare_in(owner, false, id.name.as_str(), self.decl(p.node_id()), SymbolFlags::PROPERTY);
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_class(self, it);
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        if let Some(owner) = self.owner_of(it.node_id()) {
            for m in &it.body.members {
                let name = match &m.id {
                    TSEnumMemberName::Identifier(i) => i.name.to_string(),
                    TSEnumMemberName::String(s) | TSEnumMemberName::ComputedString(s) => s.value.to_string(),
                    TSEnumMemberName::ComputedTemplateString(_) => continue,
                };
                self.s.declare_in(owner, true, &name, self.decl(m.node_id()), SymbolFlags::ENUM_MEMBER);
            }
        }
        oxc_ast_visit::walk::walk_ts_enum_declaration(self, it);
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        // A namespace's exported declarations are its exports; oxc made each
        // as a binding of the namespace's scope.
        if let Some(owner) = self.owner_of(it.node_id())
            && let TSNamespaceDeclarationBody::TSModuleBlock(block) = &it.body
        {
            // In an ambient namespace every declaration is exported.
            let ambient = it.declare || self.ambient_file;
            for stmt in &block.body {
                let declaration = match stmt {
                    Statement::ExportDeclaration(e) => &e.declaration,
                    other if ambient => match other.as_declaration() {
                        Some(d) => d,
                        None => continue,
                    },
                    _ => continue,
                };
                for id in declared_bindings(declaration) {
                    let Some(local) = id.symbol_id.get() else { continue };
                    let sym = self.s.locals[self.file as usize][local.index()];
                    let existing = self.s.get(owner).exports.as_ref().and_then(|t| t.get(id.name.as_str())).copied();
                    match existing {
                        // Another declaration of the namespace exported the
                        // name already: the two are one symbol (`mergeSymbol`).
                        Some(target) if target != sym => {
                            // Declarations that cannot merge, two classes, stay
                            // apart, the first keeping the name.
                            if !self.s.get(target).flags.intersects(excluded_symbol_flags(self.s.get(sym).flags)) {
                                self.s.merge_symbol(target, sym);
                                self.s.locals[self.file as usize][local.index()] = target;
                            }
                        }
                        _ => {
                            if let Some(t) = self.s.get_mut(owner).exports.as_mut() {
                                t.insert(id.name.to_string(), sym);
                            }
                            self.s.get_mut(sym).parent = Some(owner);
                        }
                    }
                }
            }
        }
        oxc_ast_visit::walk::walk_ts_namespace_declaration(self, it);
    }
}

/// `getExcludedSymbolFlags`: what a declaration of these flags cannot merge
/// with.
fn excluded_symbol_flags(flags: SymbolFlags) -> SymbolFlags {
    use SymbolFlags as F;
    let mut out = F::NONE;
    if flags.intersects(F::BLOCK_SCOPED_VARIABLE) {
        out |= F::VALUE;
    }
    if flags.intersects(F::FUNCTION_SCOPED_VARIABLE) {
        out |= F::VALUE.without(F::FUNCTION_SCOPED_VARIABLE);
    }
    if flags.intersects(F::FUNCTION) {
        out |= F::VALUE.without(F::FUNCTION | F::VALUE_MODULE | F::CLASS);
    }
    if flags.intersects(F::CLASS) {
        out |= (F::VALUE | F::TYPE).without(F::VALUE_MODULE | F::INTERFACE | F::FUNCTION);
    }
    if flags.intersects(F::INTERFACE) {
        out |= F::TYPE.without(F::INTERFACE | F::CLASS);
    }
    if flags.intersects(F::REGULAR_ENUM) {
        out |= (F::VALUE | F::TYPE).without(F::REGULAR_ENUM | F::VALUE_MODULE);
    }
    if flags.intersects(F::CONST_ENUM) {
        out |= (F::VALUE | F::TYPE).without(F::CONST_ENUM);
    }
    if flags.intersects(F::VALUE_MODULE) {
        out |= F::VALUE.without(F::FUNCTION | F::CLASS | F::REGULAR_ENUM | F::VALUE_MODULE);
    }
    if flags.intersects(F::TYPE_ALIAS) {
        out |= F::TYPE;
    }
    if flags.intersects(F::ALIAS) {
        out |= F::ALIAS;
    }
    out
}
