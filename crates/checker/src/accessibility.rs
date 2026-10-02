//! `getAccessibleSymbolChain` and `needsQualification` as far as printing
//! a type needs them: whether a symbol's own name reaches it from where the
//! type is shown, over the symbol tables tsc's binder gives each scope, or
//! how far up its namespaces the name must be qualified.

use oxc_ast::AstKind;
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::symbol::{FileId, SymbolFlags, SymbolId};

impl Checker<'_> {
    /// The scope each node creates, which is the table of locals tsc gives
    /// that node.
    pub(crate) fn ensure_created_scopes(&mut self, f: FileId) {
        if self.created_scopes.contains_key(&f) {
            return;
        }
        let scoping = self.sem(f).scoping();
        let mut map = FxHashMap::default();
        for scope in scoping.scope_descendants_from_root() {
            map.insert(scoping.get_node_id(scope), scope);
        }
        self.created_scopes.insert(f, map);
    }

    /// The symbol a name means in one of the tables `someSymbolTableInScope`
    /// visits at `location`, in its order: the locals the node creates,
    /// then a namespace's exports, which hold its merged declarations.
    fn lookup_in_location(&self, f: FileId, location: NodeId, name: &str) -> Vec<SymbolId> {
        let mut out = Vec::new();
        let sem = self.sem(f);
        if let Some(scope) = self.created_scopes.get(&f).and_then(|m| m.get(&location)).copied()
            && !self.is_global_script(f, location)
            && let Some(s) = sem.scoping().get_binding(scope, name.into())
        {
            out.push(self.local(f, s));
        }
        if let AstKind::TSNamespaceDeclaration(_) = sem.nodes().kind(location)
            && let Some(ns) = self.symbols.declared.get(&crate::symbol::Decl { file: f, node: location }).copied()
            && let Some(s) = self.symbols.get(ns).exports.as_ref().and_then(|e| e.get(name)).copied()
        {
            out.push(s);
        }
        out
    }

    fn is_global_script(&self, f: FileId, location: NodeId) -> bool {
        matches!(self.sem(f).nodes().kind(location), AstKind::Program(_)) && !self.files[f as usize].is_module()
    }

    /// `needsQualification`'s answer turned around: whether the first
    /// symbol named like `s` that has the meaning sought, walking out from
    /// where the type is printed, is `s` itself.
    pub(crate) fn is_accessible_by_name(&self, s: SymbolId, meaning: SymbolFlags) -> bool {
        let Some((f, start)) = self.generic.print_enclosing else { return false };
        let name = self.symbols.get(s).name.clone();
        let nodes = self.sem(f).nodes();
        let mut location = Some(start);
        while let Some(at) = location {
            for found in self.lookup_in_location(f, at, &name) {
                if let Some(answer) = self.resolves_to(found, s, meaning) {
                    return answer;
                }
            }
            location = if matches!(nodes.kind(at), AstKind::Program(_)) { None } else { Some(nodes.parent_id(at)) };
        }
        match self.symbols.globals.get(&name).copied() {
            Some(found) => self.resolves_to(found, s, meaning).unwrap_or(false),
            None => false,
        }
    }

    /// Whether a table's entry is the symbol sought, another with the
    /// meaning (which hides it), or neither, in which case the walk goes on.
    fn resolves_to(&self, found: SymbolId, s: SymbolId, meaning: SymbolFlags) -> Option<bool> {
        if found == s {
            return Some(true);
        }
        let target = self.links.get(&found).and_then(|l| l.target).filter(|_| self.symbols.get(found).flags.intersects(SymbolFlags::ALIAS));
        if target == Some(s) {
            return Some(true);
        }
        let flags = target.map_or(self.symbols.get(found).flags, |t| self.symbols.get(t).flags);
        if flags.intersects(meaning) { Some(false) } else { None }
    }
}
