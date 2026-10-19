//! A file's node table under the compiler's numbering.
//!
//! The loader numbers every node of the program in one id space, so a node id
//! read off the syntax is the file's own index plus its `node_base`. oxc's
//! tables are indexed by the file's own number. These wrappers take and hand
//! back the program's numbering, so a node the checker names is the node
//! infer and the builder name.

use oxc_ast::AstKind;
use oxc_semantic::{AstNode, AstNodes, Scoping, Semantic};
use oxc_syntax::node::NodeId;
use oxc_syntax::scope::ScopeId;
use oxc_syntax::symbol::SymbolId;

#[derive(Clone, Copy)]
pub struct Nodes<'a> {
    inner: &'a AstNodes<'a>,
    base: usize,
}

impl<'a> Nodes<'a> {
    fn local(&self, id: NodeId) -> NodeId {
        NodeId::from_usize(id.index() - self.base)
    }

    fn global(&self, id: NodeId) -> NodeId {
        NodeId::from_usize(id.index() + self.base)
    }

    pub fn kind(&self, id: NodeId) -> AstKind<'a> {
        self.inner.kind(self.local(id))
    }

    pub fn parent_id(&self, id: NodeId) -> NodeId {
        self.global(self.inner.parent_id(self.local(id)))
    }

    pub fn parent_kind(&self, id: NodeId) -> AstKind<'a> {
        self.inner.parent_kind(self.local(id))
    }

    pub fn ancestor_ids(&self, id: NodeId) -> impl Iterator<Item = NodeId> + Clone + 'a {
        let base = self.base;
        self.inner.ancestor_ids(self.local(id)).map(move |a| NodeId::from_usize(a.index() + base))
    }

    pub fn ancestor_kinds(&self, id: NodeId) -> impl Iterator<Item = AstKind<'a>> + Clone + 'a {
        self.inner.ancestor_kinds(self.local(id))
    }

    /// Every node, each carrying its program-wide id.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &'a AstNode<'a>> + 'a {
        self.inner.iter()
    }

    /// `root` and every node under it. oxc numbers nodes as it walks, each
    /// on the way in and under the node it is inside, so these are the ids
    /// from `root` up to the first whose parent comes before it.
    pub fn subtree(&self, root: NodeId) -> impl Iterator<Item = &'a AstNode<'a>> + 'a {
        let nodes = *self;
        self.inner
            .iter()
            .skip(self.local(root).index())
            .take_while(move |n| n.id() == root || nodes.parent_id(n.id()) >= root)
    }
}

/// A file's `Semantic`, its node ids in the program's numbering.
#[derive(Clone, Copy)]
pub struct FileSemantic<'a> {
    semantic: &'a Semantic<'a>,
    base: usize,
}

impl<'a> FileSemantic<'a> {
    pub fn new(semantic: &'a Semantic<'a>, base: usize) -> Self {
        FileSemantic { semantic, base }
    }

    pub fn nodes(&self) -> Nodes<'a> {
        Nodes { inner: self.semantic.nodes(), base: self.base }
    }

    pub fn scoping(&self) -> &'a Scoping {
        self.semantic.scoping()
    }

    /// The node a scope belongs to.
    pub fn scope_node(&self, scope: ScopeId) -> NodeId {
        NodeId::from_usize(self.semantic.scoping().get_node_id(scope).index() + self.base)
    }

    /// The nodes declaring a symbol.
    pub fn symbol_declarations(&self, s: SymbolId) -> impl Iterator<Item = NodeId> + 'a {
        let base = self.base;
        self.semantic.scoping().symbol_declarations(s).map(move |n| NodeId::from_usize(n.index() + base))
    }
}
